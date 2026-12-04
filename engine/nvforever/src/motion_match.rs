//! Motion matching for the third-person player (experimental; the settings page's Debug
//! switch `motion-matching`, off by default, or `--motion-matching`).
//!
//! The matcher is `nvf_motion_match`, a port of O3DE's MotionMatching gem; its motion
//! capture is O3DE's sample set, which the player supplies (never shipped): a folder
//! holding the gem's `Animations/` (or an O3DE checkout), at `NVF_MOTION_MATCH_DATA`, else
//! `motion-matching` in NVForever's home. The database is built for the player's own
//! skeleton on a thread the first time the body is posed with the switch on.
//!
//! While it drives (third person, on the ground, the weapon away, nothing else holding
//! the player), it moves the player as O3DE's controllable character does: the keys set
//! a target ahead of the player as the camera sees it, the search picks the clip, and the
//! clip's root moves and turns the player (`nvf_play::player::RootMotion`); the body's
//! pose is the matched clip's, retargeted onto `Bip01` ([`MotionMatching::pose_onto`]).
//! Anything else (the weapon drawn, a jump, swimming, first person) hands the player back
//! to the clips the game picks.
//!
//! Its debug drawing (the settings row `motion-matching-gizmos`, on by default, as the
//! gem's own debug draw of its features): the path behind the player (the trajectory
//! history), the query's past and wanted future control points with their facing, the
//! playing frame's own trajectory from the database, the target, and the playing frame's
//! foot positions with the feet's and the pelvis's velocities ([`draw`]).

use bevy::prelude::*;
use nvf_motion_match::{Database, Goal, Instance, TargetSkeleton};
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, MoveSpeeds, Player, RootMotion};
use nvf_play::PlayState;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

/// The O3DE controllable character's dead zone: within 0.2 m of the target it stands
/// (`TrajectoryQuery::m_deadZone`).
const DEAD_ZONE_METRES: f32 = 0.2;
/// How far ahead the target is, in seconds of travel at the speed asked for: the gem's
/// predicted path covers the distance to the target over 1.2 s split in 5 steps of
/// `distance / 1.2 / 5` (`PredictFutureTrajectory`), so a target `speed × 1.2 × 1.2`
/// away asks for a path at about `speed` [engineering choice].
const TARGET_SECONDS: f32 = 1.2 * 1.2;

enum Load {
    Idle,
    Building(Mutex<Receiver<Result<Database, String>>>, usize),
    Ready(Arc<Database>, usize),
    Failed,
}

/// The switch, the database and the player's matcher.
#[derive(Resource)]
pub struct MotionMatching {
    pub on: bool,
    load: Load,
    instance: Instance,
    /// Driving the player this frame.
    pub active: bool,
    /// This frame's pose: local transforms of the database's bones.
    pose: Vec<(Vec3, Quat)>,
    /// The body's scale (race height and SetScale): world units per skeleton unit.
    pub body_scale: f32,
    log_in: f32,
    moved: f32,
    /// Draw the debug gizmos while it drives.
    pub gizmos: bool,
    /// Where the keys asked to go this frame (skeleton units on the ground).
    target: Vec2,
}

impl Default for MotionMatching {
    fn default() -> Self {
        MotionMatching { on: false, load: Load::Idle, instance: Instance::new(), active: false, pose: Vec::new(), body_scale: 1.0, log_in: 0.0, moved: 0.0, gizmos: true, target: Vec2::ZERO }
    }
}

fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("NVF_MOTION_MATCH_DATA").map(Into::into).or_else(|| fnv_install::EngineHome::default_root().map(|r| r.join("motion-matching")))
}

impl MotionMatching {
    /// Build the database for the player's third-person skeleton, once (again when the
    /// skeleton changes), with the switch on.
    pub fn want_for(&mut self, skel: &nvf_assets::actor::PreparedSkeleton) {
        if !self.on {
            return;
        }
        let nodes = skel.names.len();
        match &self.load {
            Load::Building(_, n) | Load::Ready(_, n) if *n == nodes => return,
            Load::Failed => return,
            _ => {}
        }
        let Some(dir) = data_dir() else {
            warn!("motion matching: no folder for O3DE's motion capture (set NVF_MOTION_MATCH_DATA)");
            self.load = Load::Failed;
            return;
        };
        let Some(assets) = nvf_motion_match::source::assets_dir(&dir) else {
            warn!("motion matching: no O3DE MotionMatching assets under {} (a folder with Animations/*.fbx, or an O3DE checkout); set NVF_MOTION_MATCH_DATA", dir.display());
            self.load = Load::Failed;
            return;
        };
        let target = TargetSkeleton {
            names: skel.names.iter().map(|n| n.clone().unwrap_or_default()).collect(),
            parents: skel.parents.clone(),
            // `Bip01` is the accumulation root the animator holds at the identity.
            rest: skel.names.iter().zip(&skel.locals).map(|(n, t)| if n.as_deref() == Some("Bip01") { (Vec3::ZERO, Quat::IDENTITY) } else { (t.translation, t.rotation) }).collect(),
            bind: Some(skel.bind_world.iter().map(|m| {
                let (_, r, t) = m.to_scale_rotation_translation();
                (t, r)
            }).collect()),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        info!("motion matching: building the database from {} for a skeleton of {nodes} nodes", assets.display());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let db = Database::load(&assets, &target, Default::default());
            if let Ok(db) = &db {
                let (leaves, avg) = db.kd.stats();
                info!(
                    "motion matching: database of {} clips, {} frames ({:.1} min) in {:.2} s; {} bones written, scale {:.3}, KD-tree {leaves} leaves of {avg} frames; bones missing: {:?}",
                    db.clips.len(),
                    db.frames.len(),
                    db.seconds() / 60.0,
                    started.elapsed().as_secs_f32(),
                    db.bones.len(),
                    db.scale,
                    db.missing
                );
            }
            let _ = tx.send(db);
        });
        self.load = Load::Building(Mutex::new(rx), nodes);
    }

    fn db(&mut self) -> Option<Arc<Database>> {
        if let Load::Building(rx, n) = &self.load {
            let got = rx.lock().map(|r| r.try_recv()).unwrap_or(Err(std::sync::mpsc::TryRecvError::Disconnected));
            match got {
                Ok(Ok(db)) => self.load = Load::Ready(Arc::new(db), *n),
                Ok(Err(e)) => {
                    warn!("motion matching: the database could not be built: {e}");
                    self.load = Load::Failed;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.load = Load::Failed,
            }
        }
        match &self.load {
            Load::Ready(db, _) => Some(db.clone()),
            _ => None,
        }
    }

    /// Put this frame's matched pose on the animator's pose (after its clips' pose).
    pub fn pose_onto(&self, a: &mut nvf_assets::anim_blend::Animator) {
        let Load::Ready(db, _) = &self.load else { return };
        if !self.active || self.pose.len() != db.bones.len() {
            return;
        }
        for (&i, &(t, r)) in db.bones.iter().zip(&self.pose) {
            if let Some(l) = a.locals.get_mut(i) {
                l.translation = t;
                l.rotation = r;
            }
        }
    }
}

/// Each frame before the physics: whether the matcher drives the player, and if so its
/// search, its move and turn, and its pose.
#[allow(clippy::too_many_arguments)]
pub fn drive(
    time: Res<Time>,
    state: Res<State<PlayState>>,
    mut mm: ResMut<MotionMatching>,
    mut root: ResMut<RootMotion>,
    mut player: ResMut<Player>,
    mut control: ResMut<PlayerControl>,
    intent: Res<MoveIntent>,
    speeds: Res<MoveSpeeds>,
    phys: Res<PhysState>,
    seat: Res<nvf_play::furniture::PlayerSeat>,
) {
    let db = if mm.on { mm.db() } else { None };
    let c = &*control;
    let ground = phys.player.as_ref().is_some_and(|p| p.grounded && !p.swimming);
    let can = *state.get() == PlayState::Playing && c.pov == Pov::Third && !c.weapon_out && !c.cinematic && c.portrait.is_none() && seat.hold.is_none() && ground;
    let Some(db) = db.filter(|_| can) else {
        if mm.active {
            info!("motion matching: hands the player back to the game's clips");
        }
        mm.active = false;
        *root = RootMotion::default();
        return;
    };
    let dt = time.delta_secs();
    let k = mm.body_scale.max(0.01);
    // Skeleton units on the ground.
    let pos = Vec2::new(player.feet[0], player.feet[1]) / k;
    if !mm.active {
        mm.instance.reset(pos, player.heading);
        mm.active = true;
        mm.log_in = 0.0;
        info!("motion matching: drives the player");
    }
    // The way pushed, as the camera sees it (the camera is detached while this drives).
    let camera = player.heading + if c.orbit.free { c.orbit.yaw } else { 0.0 };
    let push = Vec2::new(intent.right, intent.forward);
    let speed = (if intent.walk { speeds.walk } else { speeds.run }) * push.length().min(1.0) / k;
    let target = if speed > 0.0 { pos + nvf_motion_match::forward(camera + intent.right.atan2(intent.forward)) * speed * TARGET_SECONDS } else { pos };
    mm.target = target;
    let goal = Goal { target, face: None, dead_zone: DEAD_ZONE_METRES / db.metres };
    let step = mm.instance.update(&db, dt, pos, player.heading, goal);
    let moved = step.moved * k;
    root.active = true;
    root.velocity = if dt > 0.0 { [moved.x / dt, moved.y / dt] } else { [0.0; 2] };
    player.heading = (player.heading + step.turn).rem_euclid(std::f32::consts::TAU);
    if control.orbit.free {
        // The camera stays where it looked.
        control.orbit.yaw = nvf_play::control::wrap_angle(control.orbit.yaw - step.turn);
    }
    let MotionMatching { instance, pose, .. } = &mut *mm;
    instance.pose(&db, pose);
    mm.moved += moved.length();
    mm.log_in -= dt;
    if mm.log_in <= 0.0 {
        mm.log_in = 1.0;
        let i = &mm.instance;
        info!(
            "motion matching: clip {} at {:.1} s, {:.0} units a second, heading {:.0}°, cost {:.2} over {} frames, {} jumps, {:.0} units moved",
            i.clip_name(&db),
            i.cur.time,
            moved.length() / dt.max(1e-6),
            player.heading.to_degrees(),
            i.last_cost,
            i.last_weighed,
            i.switches,
            mm.moved
        );
    }
}

/// The debug lines, drawn over everything (a slope ahead or the grass would hide paths
/// drawn at the feet's height).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct MotionMatchingGizmos;

/// How far the lines are lifted off the ground, game units [design].
const LIFT: f32 = 3.0;
/// The control points' ball, and the facing arrows' length, in metres as the gem's
/// sample scene draws them at about this size [design].
const BALL_METRES: f32 = 0.04;
const FACING_METRES: f32 = 0.25;
/// A velocity arrow is how far it carries in this many seconds [design].
const VELOCITY_SECONDS: f32 = 0.15;
/// The pelvis's height on the source actor, metres [observed: Rin's rest pose, about 1 m].
const HIPS_METRES: f32 = 1.0;

/// Colours [design]: the history grey, the query's past blue and wanted future green, the
/// playing frame's trajectory orange, the target yellow, the left foot red and the right
/// foot cyan, the pelvis white.
const HISTORY: Color = Color::srgba(0.7, 0.7, 0.7, 0.8);
const PAST: Color = Color::srgb(0.3, 0.55, 1.0);
const FUTURE: Color = Color::srgb(0.2, 1.0, 0.35);
const PLAYING: Color = Color::srgb(1.0, 0.55, 0.1);
const TARGET: Color = Color::srgb(1.0, 0.9, 0.1);
const LEFT: Color = Color::srgb(1.0, 0.25, 0.25);
const RIGHT: Color = Color::srgb(0.2, 0.9, 1.0);
const PELVIS: Color = Color::WHITE;

/// The gem's debug draw: the trajectories and the playing frame's features, at the player.
pub fn draw(mm: Res<MotionMatching>, player: Res<Player>, mut gizmos: Gizmos<MotionMatchingGizmos>) {
    use nvf_motion_match::database::{future_column, past_column, COL_L_FOOT_POS, COL_L_FOOT_VEL, COL_PELVIS_VEL, COL_R_FOOT_POS, COL_R_FOOT_VEL};
    use nvf_motion_match::trajectory::{ControlPoint, FUTURE_SAMPLES, PAST_SAMPLES};
    if !mm.active || !mm.gizmos {
        return;
    }
    let Load::Ready(db, _) = &mm.load else { return };
    let k = mm.body_scale.max(0.01);
    let m = db.metres;
    let ground = player.feet[2] + LIFT;
    // Skeleton units on the ground to Bevy space.
    let at = |p: Vec2| nvf_play::space::to_bevy([p.x * k, p.y * k, ground]);
    let ball = BALL_METRES / m * k;
    let pos = Vec2::new(player.feet[0], player.feet[1]) / k;
    let heading = player.heading;
    let mark = |g: &mut Gizmos<MotionMatchingGizmos>, p: &ControlPoint, col: Color| {
        let a = at(p.pos);
        g.sphere(Isometry3d::from_translation(a), ball, col);
        g.arrow(a, at(p.pos + p.facing.normalize_or_zero() * FACING_METRES / m), col);
    };
    // The path behind.
    gizmos.linestrip(mm.instance.history().points().map(|p| at(p.pos)), HISTORY);
    // The query: where it was and where it is asked to go.
    let q = &mm.instance.query;
    gizmos.linestrip(q.past.iter().rev().map(|p| at(p.pos)).chain([at(pos)]), PAST);
    q.past.iter().for_each(|p| mark(&mut gizmos, p, PAST));
    gizmos.linestrip([at(pos)].into_iter().chain(q.future.iter().map(|p| at(p.pos))), FUTURE);
    q.future.iter().for_each(|p| mark(&mut gizmos, p, FUTURE));
    let t = at(mm.target);
    gizmos.line(t - Vec3::X * ball * 3.0, t + Vec3::X * ball * 3.0, TARGET);
    gizmos.line(t - Vec3::Z * ball * 3.0, t + Vec3::Z * ball * 3.0, TARGET);
    // The playing frame's own features, in the player's frame.
    let row = db.row(mm.instance.playing_row(db));
    let local = |col: usize| {
        let l = Vec2::new(row[col], row[col + 1]) / m;
        let f = Vec2::new(row[col + 2], row[col + 3]);
        ControlPoint { pos: nvf_motion_match::to_world(pos, heading, l), facing: nvf_motion_match::to_world(Vec2::ZERO, heading, f) }
    };
    let playing: Vec<ControlPoint> = (0..PAST_SAMPLES).rev().map(|i| local(past_column(i))).chain((0..FUTURE_SAMPLES).map(|i| local(future_column(i)))).collect();
    gizmos.linestrip(playing.iter().map(|p| at(p.pos)), PLAYING);
    playing.iter().for_each(|p| mark(&mut gizmos, p, PLAYING));
    // Joints: positions relative to the root on the ground, velocities in its frame.
    let world3 = |v: [f32; 3]| {
        let g = nvf_motion_match::to_world(Vec2::ZERO, heading, Vec2::new(v[0], v[1]) / m) * k;
        [g.x, g.y, v[2] / m * k]
    };
    let joint = |col: usize| {
        let p = world3([row[col], row[col + 1], row[col + 2]]);
        nvf_play::space::to_bevy([player.feet[0] + p[0], player.feet[1] + p[1], player.feet[2] + p[2]])
    };
    let velocity = |col: usize| {
        let v = world3([row[col], row[col + 1], row[col + 2]]);
        nvf_play::space::to_bevy(v) * VELOCITY_SECONDS
    };
    for (p, v, col) in [(COL_L_FOOT_POS, COL_L_FOOT_VEL, LEFT), (COL_R_FOOT_POS, COL_R_FOOT_VEL, RIGHT)] {
        let a = joint(p);
        gizmos.sphere(Isometry3d::from_translation(a), ball * 1.5, col);
        gizmos.arrow(a, a + velocity(v), col);
    }
    // The pelvis's velocity, drawn from about the hips' height (the source's pelvis stands
    // about a metre up, scaled onto the body).
    let hips = nvf_play::space::to_bevy([player.feet[0], player.feet[1], player.feet[2] + HIPS_METRES / m * k]);
    gizmos.arrow(hips, hips + velocity(COL_PELVIS_VEL), PELVIS);
}

fn configure(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<MotionMatchingGizmos>();
    config.depth_bias = -1.0;
    config.line.width = 2.0;
}

pub struct MotionMatchingPlugin;

impl Plugin for MotionMatchingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MotionMatching>()
            .init_gizmo_group::<MotionMatchingGizmos>()
            .add_systems(Startup, configure)
            .add_systems(Update, drive.after(nvf_play::control::detach_camera).before(nvf_play::PlaySet::Physics))
            .add_systems(PostUpdate, draw.after(bevy::transform::TransformSystems::Propagate));
    }
}
