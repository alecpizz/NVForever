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
    /// The simulated character the capsule follows (game units), when `simulated`.
    sim: Sim,
    /// Drive the capsule by the simulated character (responsive, as Daniel Holden's
    /// "spring character"), not by the clips' root (the gem's way).
    pub simulated: bool,
    /// How much of the matched pose is on the body (blended in and out over `FADE`).
    weight: f32,
    /// The weapon is out: the legs are matched under the game's upper body, the player
    /// faces where the mouse turns it (strafing).
    strafing: bool,
    /// Seconds off the ground (a bump leaves it for a frame or two).
    air: f32,
    stance: nvf_motion_match::Stance,
    /// The hips lowered below the clip's (target units), springing to the crouch's depth
    /// or to none, and its rate.
    drop: f32,
    drop_v: f32,
    /// A landing's give: seconds since the feet came down, and how deep it goes.
    land: Option<(f32, f32)>,
    /// With the weapon out the legs turn after the aim: how far they lag behind it.
    leg_yaw: f32,
    /// A jump winding up: seconds since the key, the physics jump held back until
    /// `JUMP_WINDUP` while the hips dip.
    windup: Option<f32>,
    /// A jump played by clips, where the clips are loaded.
    jump: Option<JumpPhase>,
    /// The stride's warp (1: as captured) and the sprint's share, this frame.
    stride: f32,
    sprint: f32,
}

/// A jump's wind-up: the hips dip this long before the feet leave the ground, seconds,
/// and this deep, as a share of the hips' height [design: an anticipation short enough
/// not to make the jump feel late].
const JUMP_WINDUP: f32 = 0.1;
const JUMP_DIP: f32 = 0.15;
/// A sprint is faster than any run captured (O3DE's and 100STYLE's top out near the
/// game's run): of its speed over the run, this power comes from playing the clips faster
/// (cadence) and the rest from longer strides (stride warping), as people sprint mostly
/// by lengthening the stride [design].
const SPRINT_CADENCE_POWER: f32 = 0.4;
/// A full sprint lowers the hips this share of their height, for the longer strides'
/// reach [design].
const SPRINT_DROP: f32 = 0.05;
/// The jump with Quaternius's clips [design, from the clips' frames]: Jump_Start opens in
/// the crouch and is held there this long (the wind-up), then plays; the physics jump goes
/// when it reaches `JUMP_TAKEOFF` (the legs straight, its third frame). Jump_Land is
/// played from `LAND_FROM` (the feet down) and held this long before matching resumes,
/// shorter when moving (it is in place). Seconds.
const JUMP_HOLD: f32 = 0.12;
const JUMP_TAKEOFF: f32 = 0.067;
const LAND_FROM: f32 = 0.067;
const LAND_HOLD_STILL: f32 = 0.5;
const LAND_HOLD_MOVING: f32 = 0.18;
/// A take-off that never left the ground is given up after this long, seconds [design].
const JUMP_GIVE_UP: f32 = 0.5;

/// A jump on the move plays one of EMM's captured running jumps [design]: from this long
/// before its take-off (the last strides and the push-off), where the speed is over this
/// share of the run; the landing plays this long before matching resumes. Seconds.
const RUN_JUMP_LEAD: f32 = 0.3;
const RUN_JUMP_SHARE: f32 = 0.3;
const RUN_LAND_HOLD: f32 = 0.3;

/// Where a jump played by clips is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum JumpPhase {
    /// Held in the crouch, seconds so far.
    Windup(f32),
    /// Jump_Start playing; whether the physics jump went, seconds since.
    Rise { fired: bool, t: f32 },
    /// Jump_Loop, in the air (after a jump's take-off or a fall).
    Air,
    /// Jump_Land, seconds so far.
    Land(f32),
    /// One of EMM's running jumps ([`nvf_motion_match::database::JumpEvent`] by index)
    /// playing up to its landing; whether the physics jump went, seconds since.
    Run { event: usize, fired: bool, t: f32 },
    /// Its landing playing, seconds so far.
    RunLand(f32),
}

/// Past this share of a sprint's speed the sprint loop is matched, alone [design].
const SPRINT_STANCE_SHARE: f32 = 0.5;

/// The crouch's hips, this share of the standing height: the crouched clips' lowered by
/// leg IK to it where they are higher (100STYLE's crouches keep the hips at 91-94 % of
/// standing; EMM's go to about this) [design].
const CROUCH_HIPS: f32 = 0.7;
/// How fast the hips go down and up, seconds [design].
const DROP_HALFLIFE: f32 = 0.12;
/// A landing: the give peaks this long after the feet come down, seconds [design] ...
const LAND_PEAK: f32 = 0.09;
/// ... and goes this deep for each second of the fall, as a share of the hips' height,
/// within these bounds [design].
const LAND_PER_SECOND: f32 = 0.25;
const LAND_DEPTH: (f32, f32) = (0.05, 0.3);

/// A critically damped spring on a value towards a goal, `t` seconds on.
fn spring_f(x: f32, v: f32, goal: f32, halflife: f32, t: f32) -> (f32, f32) {
    let y = damping(halflife);
    let j0 = x - goal;
    let j1 = v + j0 * y;
    let e = (-y * t).exp();
    (goal + e * (j0 + j1 * t), e * (v - j1 * y * t))
}

/// Seconds off the ground before the game's clips take over (a jump or a fall, not a
/// bump) [design].
const AIR_GRACE: f32 = 0.2;

/// The simulated character: position, velocity and acceleration on the ground (game
/// units), and its heading and turn rate.
#[derive(Default, Clone, Copy)]
struct Sim {
    x: Vec2,
    v: Vec2,
    a: Vec2,
    h: f32,
    w: f32,
    /// The last velocity and facing asked for, to search at once when they change.
    goal_v: Vec2,
    goal_h: f32,
    /// The facing it turns to (kept when the keys let go).
    want_h: f32,
}

/// The half-lives of the simulated character's velocity and turn, seconds [design].
const VELOCITY_HALFLIFE: f32 = 0.2;
const TURN_HALFLIFE: f32 = 0.12;
/// Seconds to blend the matched pose in and out (a jump, sneaking, first person) [design].
const FADE: f32 = 0.2;
/// The running speed asked for, a share of the game's: the capture's runs are slower
/// than the game's 344 units a second, and feet slide when asked for more [design].
const RUN_SHARE: f32 = 0.8;
/// Sneaking's speed, a share of the walk's or the run's [design: about the game's sneak].
const CROUCH_SHARE: f32 = 0.6;
/// Search at once when the velocity asked for changes by this share of the running
/// speed, or the facing by this many radians [design].
const FORCE_SPEED_SHARE: f32 = 0.25;
const FORCE_TURN: f32 = 0.5;

fn damping(halflife: f32) -> f32 {
    4.0 * std::f32::consts::LN_2 / halflife.max(1e-4) / 2.0
}

/// A critically damped spring towards a velocity, `t` seconds on (Daniel Holden's
/// "spring-it-on" character): the new position, velocity and acceleration.
fn spring_v(x: Vec2, v: Vec2, a: Vec2, goal: Vec2, halflife: f32, t: f32) -> (Vec2, Vec2, Vec2) {
    let y = damping(halflife);
    let j0 = v - goal;
    let j1 = a + j0 * y;
    let e = (-y * t).exp();
    let x = e * ((-j1) / (y * y) + (-j0 - j1 * t) / y) + j1 / (y * y) + j0 / y + goal * t + x;
    let v = e * (j0 + j1 * t) + goal;
    let a = e * (a - j1 * y * t);
    (x, v, a)
}

/// A critically damped spring towards an angle, `t` seconds on: the angle and its rate.
fn spring_h(h: f32, w: f32, goal: f32, halflife: f32, t: f32) -> (f32, f32) {
    let y = damping(halflife);
    let j0 = nvf_play::control::wrap_angle(h - goal);
    let j1 = w + j0 * y;
    let e = (-y * t).exp();
    (goal + e * (j0 + j1 * t), e * (w - j1 * y * t))
}

impl Default for MotionMatching {
    fn default() -> Self {
        MotionMatching { on: false, load: Load::Idle, instance: Instance::new(), active: false, pose: Vec::new(), body_scale: 1.0, log_in: 0.0, moved: 0.0, gizmos: true, target: Vec2::ZERO, sim: Sim::default(), simulated: true, weight: 0.0, strafing: false, air: 0.0, stance: nvf_motion_match::Stance::Stand, drop: 0.0, drop_v: 0.0, land: None, leg_yaw: 0.0, windup: None, jump: None, stride: 1.0, sprint: 0.0 }
    }
}

/// 100STYLE's BVH files (CC BY 4.0, "The 100STYLE Dataset - Ian Mason"): at
/// `NVF_MOTION_MATCH_STYLES`, else a `100STYLE` folder beside O3DE's capture.
fn styles_dir(data: &std::path::Path) -> Option<std::path::PathBuf> {
    std::env::var_os("NVF_MOTION_MATCH_STYLES").map(Into::into).or_else(|| Some(data.join("100STYLE"))).filter(|d| d.is_dir())
}

/// The Environment-aware Motion Matching capture's BVH takes (CC BY 4.0, UPC ViRVIG,
/// Zenodo 17220516): at `NVF_MOTION_MATCH_EMM`, else an `emm` folder beside O3DE's.
fn emm_dir(data: &std::path::Path) -> Option<std::path::PathBuf> {
    std::env::var_os("NVF_MOTION_MATCH_EMM").map(Into::into).or_else(|| Some(data.join("emm"))).filter(|d| d.is_dir())
}

/// Quaternius's Universal Animation Library (CC0; its `AL_Standard.fbx`, the sprint):
/// at `NVF_MOTION_MATCH_UAL`, else a `ual` folder beside O3DE's.
fn ual_dir(data: &std::path::Path) -> Option<std::path::PathBuf> {
    std::env::var_os("NVF_MOTION_MATCH_UAL").map(Into::into).or_else(|| Some(data.join("ual"))).filter(|d: &std::path::PathBuf| d.exists())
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
        let styles = styles_dir(&dir);
        match &styles {
            Some(d) => info!("motion matching: 100STYLE from {}", d.display()),
            None => info!("motion matching: no 100STYLE folder (set NVF_MOTION_MATCH_STYLES): O3DE's clips only, no crouch"),
        }
        let emm = emm_dir(&dir);
        let ual = ual_dir(&dir);
        if let Some(d) = &ual {
            info!("motion matching: Quaternius's loops from {}", d.display());
        }
        if let Some(d) = &emm {
            info!("motion matching: EMM's capture from {}", d.display());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        info!("motion matching: building the database from {} for a skeleton of {nodes} nodes", assets.display());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let db = Database::load_all(&assets, styles.as_deref(), emm.as_deref(), ual.as_deref(), &target, Default::default());
            if let Ok(db) = &db {
                let (leaves, avg) = db.kd.stats();
                info!(
                    "motion matching: database of {} clips, {} frames standing, {} crouched (hips at {:.0} %), {} aiming, sprint {:?} units a second ({:.1} min) in {:.2} s; {} bones written, scale {:.3}, KD-tree {leaves} leaves of {avg} frames; bones missing: {:?}",
                    db.clips.len(),
                    db.frames.len(),
                    db.crouch_frames.len(),
                    db.crouch_hips * 100.0,
                    db.aim_frames.len(),
                    db.sprint_speed.map(|v| v.round()),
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

    /// Put this frame's matched pose on the animator's pose (after its clips' pose),
    /// faded in and out; with the weapon out only the hips and legs (the game's clips keep
    /// the upper body, aiming and all).
    pub fn pose_onto(&self, a: &mut nvf_assets::anim_blend::Animator) {
        let Load::Ready(db, _) = &self.load else { return };
        if self.weight <= 0.0 || self.pose.len() != db.bones.len() {
            return;
        }
        let w = self.weight.min(1.0);
        let names = &a.skel.names;
        let name = |i: usize| names.get(i).and_then(|n| n.as_deref()).unwrap_or("");
        let legs = |n: &str| ["Pelvis", "Thigh", "Calf", "Foot", "Toe"].iter().any(|k| n.contains(k));
        // The hips' matched rotation, to keep the legs where the match puts them under the
        // game's own `NonAccum` turn.
        let non_accum = db.bones.iter().position(|&i| name(i) == "Bip01 NonAccum");
        let game_hips = non_accum.and_then(|k| a.locals.get(db.bones[k])).map(|l| l.rotation);
        for (k, (&i, &(t, r))) in db.bones.iter().zip(&self.pose).enumerate() {
            let n = name(i);
            let Some(l) = a.locals.get(i).copied() else { continue };
            let (t, r) = if !self.strafing {
                (t, r)
            } else if Some(k) == non_accum {
                // The game's hip turn (the spine hangs on it), the match's bob.
                (Quat::from_rotation_z(-self.leg_yaw) * t, l.rotation)
            } else if n == "Bip01 Pelvis" {
                match (non_accum.map(|k| self.pose[k].1), game_hips) {
                    (Some(mm), Some(game)) => {
                        // The legs lag behind the aim by `leg_yaw`.
                        let d = game.inverse() * Quat::from_rotation_z(-self.leg_yaw) * mm;
                        (d * t, (d * r).normalize())
                    }
                    _ => (t, r),
                }
            } else if legs(n) {
                (t, r)
            } else {
                continue;
            };
            let out = &mut a.locals[i];
            out.translation = l.translation.lerp(t, w);
            out.rotation = l.rotation.slerp(r, w);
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
    mut intent: ResMut<MoveIntent>,
    speeds: Res<MoveSpeeds>,
    phys: Res<PhysState>,
    seat: Res<nvf_play::furniture::PlayerSeat>,
    sprinting: (Option<Res<nvf_play::stance::StanceMotion>>, Option<Res<nvf_play::sprint::SprintTuning>>),
) {
    let dt = time.delta_secs();
    let db = if mm.on { mm.db() } else { None };
    let c = &*control;
    let grounded = phys.player.as_ref().is_some_and(|p| p.grounded);
    let swimming = phys.player.as_ref().is_some_and(|p| p.swimming);
    let fell = mm.air;
    mm.air = if grounded { 0.0 } else { mm.air + dt };
    if grounded && fell >= AIR_GRACE {
        // The feet came down after a jump or a fall: the hips give.
        mm.land = Some((0.0, (fell * LAND_PER_SECOND).clamp(LAND_DEPTH.0, LAND_DEPTH.1)));
    }
    let landed = grounded && fell >= AIR_GRACE;
    // Quaternius's jump clips, where loaded: the jump is played by them, in the air too.
    let jump_clips = db.as_ref().and_then(|d| Some((d.clip_named("Jump_Start")?, d.clip_named("Jump_Loop")?, d.clip_named("Jump_Land")?)));
    let ground = !swimming && phys.player.is_some() && (mm.air < AIR_GRACE || jump_clips.is_some());
    let sneaking = c.sneak || intent.sneak;
    let crouch_ok = db.as_ref().is_some_and(|d| !d.crouch_frames.is_empty());
    let can = *state.get() == PlayState::Playing && c.pov == Pov::Third && (!sneaking || crouch_ok) && !c.cinematic && c.portrait.is_none() && seat.hold.is_none() && ground;
    let Some(db) = db.filter(|_| can) else {
        if mm.active {
            info!("motion matching: hands the player back to the game's clips");
        }
        mm.active = false;
        mm.windup = None;
        mm.jump = None;
        mm.instance.hold = false;
        // The last matched pose fades out (held where it was).
        mm.weight = (mm.weight - dt / FADE).max(0.0);
        *root = RootMotion::default();
        return;
    };
    let k = mm.body_scale.max(0.01);
    let feet = Vec2::new(player.feet[0], player.feet[1]);
    // Skeleton units on the ground.
    let pos = feet / k;
    let strafing = c.weapon_out;
    if !mm.active {
        mm.instance.reset(pos, player.heading);
        mm.instance.search_interval = 0.1;
        mm.instance.inertial_halflife = Some(0.1);
        mm.sim = Sim { x: feet, h: player.heading, goal_h: player.heading, want_h: player.heading, ..Sim::default() };
        mm.active = true;
        mm.log_in = 0.0;
        info!("motion matching: drives the player{}", if mm.simulated { " (simulated character)" } else { "" });
    }
    if strafing != mm.strafing {
        info!("motion matching: {}", if strafing { "the weapon is out: the legs are matched, the player faces the aim" } else { "the weapon is away: the whole body is matched" });
        mm.strafing = strafing;
    }
    mm.weight = (mm.weight + dt / FADE).min(1.0);
    // The way pushed, as the camera sees it (the camera is detached while the weapon is away).
    let camera = player.heading + if c.orbit.free { c.orbit.yaw } else { 0.0 };
    let push = Vec2::new(intent.right, intent.forward);
    let run = speeds.run * if mm.simulated { RUN_SHARE } else { 1.0 };
    let crouch = if sneaking { CROUCH_SHARE } else { 1.0 };
    // Sprint (`nvf_play::sprint`): from the gait's speed to a multiple of the run's, by its
    // eased share; the clips play faster with it.
    let (sprint_share, sprint_speed) = sprinting.0.as_deref().zip(sprinting.1.as_deref()).map_or((0.0, 1.0), |(s, t)| (s.sprint_share.clamp(0.0, 1.0), t.speed));
    let gait = (if intent.walk { speeds.walk } else { run }) * crouch;
    let gait = gait + sprint_share * (run * sprint_speed - gait);
    let speed = gait * push.length().min(1.0);
    // Over the run by `ratio`: `cadence × stride = ratio`.
    // With a sprint clip the matcher finds it by speed: no warp.
    let ratio = if db.sprint_speed.is_some() { 1.0 } else { 1.0 + sprint_share * (sprint_speed - 1.0).max(0.0) };
    let cadence = ratio.powf(SPRINT_CADENCE_POWER);
    mm.instance.time_scale = cadence;
    mm.stride = ratio / cadence;
    mm.sprint = if db.sprint_speed.is_some() { 0.0 } else { sprint_share };
    let mut release = false;
    if let Some((start, looped, land)) = jump_clips {
        mm.windup = None;
        mm.land = None;
        let air = mm.air;
        let was = mm.jump;
        let sim_speed = mm.sim.v.length();
        let run_speed = speeds.run;
        let mut freeze = false;
        let i = &mut mm.instance;
        let next = match was {
            None if intent.jump && grounded => {
                intent.jump = false;
                let v = sim_speed;
                let pick = (v > RUN_JUMP_SHARE * run_speed)
                    .then(|| db.jumps.iter().enumerate().min_by(|a, b| (a.1.speed - v).abs().total_cmp(&(b.1.speed - v).abs())).map(|(k, _)| k))
                    .flatten();
                match pick {
                    Some(event) => {
                        let e = &db.jumps[event];
                        i.play(&db, e.clip, (e.takeoff - RUN_JUMP_LEAD).max(0.0));
                        Some(JumpPhase::Run { event, fired: false, t: 0.0 })
                    }
                    None => {
                        i.play(&db, start, 0.0);
                        Some(JumpPhase::Windup(0.0))
                    }
                }
            }
            Some(JumpPhase::Run { event, fired, t }) => {
                let e = &db.jumps[event];
                if fired && landed {
                    if i.cur.time < e.land {
                        i.play(&db, e.clip, e.land);
                    }
                    Some(JumpPhase::RunLand(0.0))
                } else if !fired {
                    let go = i.cur.time + dt >= e.takeoff;
                    intent.jump = go;
                    Some(JumpPhase::Run { event, fired: go, t: 0.0 })
                } else if air < AIR_GRACE && t > JUMP_GIVE_UP {
                    release = true;
                    None
                } else {
                    // In the air longer than the capture: held on its last frame up.
                    freeze = i.cur.time >= e.land - 1.0 / nvf_motion_match::SAMPLE_RATE;
                    Some(JumpPhase::Run { event, fired, t: t + dt })
                }
            }
            Some(JumpPhase::RunLand(t)) => {
                if t >= RUN_LAND_HOLD {
                    release = true;
                    None
                } else {
                    Some(JumpPhase::RunLand(t + dt))
                }
            }
            None if air >= AIR_GRACE => {
                i.play(&db, looped, 0.0);
                Some(JumpPhase::Air)
            }
            None => None,
            Some(JumpPhase::Windup(t)) => {
                intent.jump = false;
                i.cur.time = 0.0;
                Some(if t + dt >= JUMP_HOLD { JumpPhase::Rise { fired: false, t: 0.0 } } else { JumpPhase::Windup(t + dt) })
            }
            Some(JumpPhase::Rise { fired, t }) => {
                if landed {
                    i.play(&db, land, LAND_FROM);
                    Some(JumpPhase::Land(0.0))
                } else if !fired {
                    let go = i.cur.time + dt >= JUMP_TAKEOFF;
                    intent.jump = go;
                    Some(JumpPhase::Rise { fired: go, t: 0.0 })
                } else if air < AIR_GRACE && t > JUMP_GIVE_UP {
                    release = true;
                    None
                } else if i.cur.time >= db.clips[start].duration - 0.04 {
                    i.play(&db, looped, 0.0);
                    Some(JumpPhase::Air)
                } else {
                    Some(JumpPhase::Rise { fired, t: t + dt })
                }
            }
            Some(JumpPhase::Air) => {
                if landed || grounded {
                    i.play(&db, land, LAND_FROM);
                    Some(JumpPhase::Land(0.0))
                } else {
                    if i.cur.time >= db.clips[looped].duration - 0.04 {
                        i.cur.time = 0.0;
                    }
                    Some(JumpPhase::Air)
                }
            }
            Some(JumpPhase::Land(t)) => {
                let moving = push.length() > 0.1;
                if t >= if moving { LAND_HOLD_MOVING } else { LAND_HOLD_STILL } {
                    release = true;
                    None
                } else {
                    Some(JumpPhase::Land(t + dt))
                }
            }
        };
        mm.jump = next;
        if mm.jump.as_ref().map(std::mem::discriminant) != was.as_ref().map(std::mem::discriminant) {
            info!("motion matching: jump {:?}", mm.jump);
        }
        mm.instance.hold = mm.jump.is_some();
        if freeze || matches!(mm.jump, Some(JumpPhase::Windup(_))) {
            mm.instance.time_scale = 0.0;
        } else if mm.jump.is_some() {
            mm.instance.time_scale = 1.0;
        }
    }
    // A jump winds up: the key held back while the hips dip, then let through.
    if jump_clips.is_none() {
    match mm.windup {
        None if intent.jump && grounded => {
            intent.jump = false;
            mm.windup = Some(0.0);
        }
        Some(t) if t + dt >= JUMP_WINDUP => {
            intent.jump = true;
            mm.windup = None;
        }
        Some(t) => {
            intent.jump = false;
            mm.windup = Some(t + dt);
        }
        None => {}
    }
    }
    let stance = if sneaking {
        nvf_motion_match::Stance::Crouch
    } else if strafing && !db.aim_frames.is_empty() {
        nvf_motion_match::Stance::Aim
    } else if sprint_share > SPRINT_STANCE_SHARE && !db.sprint_frames.is_empty() {
        nvf_motion_match::Stance::Sprint
    } else {
        nvf_motion_match::Stance::Stand
    };
    let stance_changed = stance != mm.stance;
    if stance_changed {
        info!("motion matching: {:?} clips", stance);
        mm.stance = stance;
    }
    let way = camera + intent.right.atan2(intent.forward);
    let goal_v = if speed > 0.0 { nvf_motion_match::forward(way) * speed } else { Vec2::ZERO };
    let target = if speed > 0.0 { pos + nvf_motion_match::forward(way) * speed / k * TARGET_SECONDS } else { pos };
    mm.target = target;
    let face_dir = strafing.then(|| nvf_motion_match::forward(player.heading));
    let step;
    if mm.simulated {
        // The simulated character: from where the capsule is now (walls stop it), its
        // velocity and turn springing towards what the keys ask for.
        let mut s = mm.sim;
        s.x = feet;
        let goal_h = if strafing { player.heading } else if speed > 0.0 { way } else { s.want_h };
        s.want_h = goal_h;
        let force = release || stance_changed || (goal_v - s.goal_v).length() > FORCE_SPEED_SHARE * run || nvf_play::control::wrap_angle(goal_h - s.goal_h).abs() > FORCE_TURN;
        // The wanted future, from the same springs (the gem's future sample times).
        let n = nvf_motion_match::trajectory::FUTURE_SAMPLES;
        let future = std::array::from_fn(|i| {
            let t = i as f32 * nvf_motion_match::trajectory::FUTURE_TIME / (n - 1) as f32;
            let (x, _, _) = spring_v(s.x, s.v, s.a, goal_v, VELOCITY_HALFLIFE, t);
            let (h, _) = spring_h(s.h, s.w, goal_h, TURN_HALFLIFE, t);
            nvf_motion_match::trajectory::ControlPoint { pos: x / k, facing: nvf_motion_match::forward(h) }
        });
        let (x, v, a) = spring_v(s.x, s.v, s.a, goal_v, VELOCITY_HALFLIFE, dt);
        let (h, w) = spring_h(s.h, s.w, goal_h, TURN_HALFLIFE, dt);
        let goal = Goal { target, face: face_dir, dead_zone: DEAD_ZONE_METRES / db.metres, future: Some(future), force_search: force, stance };
        // Strafing, the legs' heading is the matcher's (they turn after the aim).
        step = mm.instance.update(&db, dt, pos, if strafing { s.h } else { player.heading }, goal);
        (s.v, s.a, s.w) = (v, a, w);
        if force {
            (s.goal_v, s.goal_h) = (goal_v, goal_h);
        }
        let moved = x - s.x;
        s.x = x;
        root.active = true;
        root.velocity = if dt > 0.0 { [moved.x / dt, moved.y / dt] } else { [0.0; 2] };
        if !strafing {
            let turn = nvf_play::control::wrap_angle(h - player.heading);
            s.h = h.rem_euclid(std::f32::consts::TAU);
            player.heading = s.h;
            if control.orbit.free {
                control.orbit.yaw = nvf_play::control::wrap_angle(control.orbit.yaw - turn);
            }
            mm.leg_yaw = 0.0;
        } else {
            s.h = h.rem_euclid(std::f32::consts::TAU);
            mm.leg_yaw = nvf_play::control::wrap_angle(s.h - player.heading);
        }
        mm.sim = s;
        mm.moved += moved.length();
    } else {
        let goal = Goal { target, face: face_dir, dead_zone: DEAD_ZONE_METRES / db.metres, future: None, force_search: stance_changed, stance };
        step = mm.instance.update(&db, dt, pos, player.heading, goal);
        let moved = step.moved * k;
        root.active = true;
        root.velocity = if dt > 0.0 { [moved.x / dt, moved.y / dt] } else { [0.0; 2] };
        if !strafing {
            player.heading = (player.heading + step.turn).rem_euclid(std::f32::consts::TAU);
            if control.orbit.free {
                control.orbit.yaw = nvf_play::control::wrap_angle(control.orbit.yaw - step.turn);
            }
        }
        mm.moved += moved.length();
    }
    let _ = step;
    let MotionMatching { instance, pose, .. } = &mut *mm;
    instance.pose(&db, pose);
    if let Some(legs) = &db.legs {
        let h = legs.hips_height;
        let want = if sneaking { (db.crouch_hips - CROUCH_HIPS).max(0.0) * h } else { 0.0 };
        (mm.drop, mm.drop_v) = spring_f(mm.drop, mm.drop_v, want, DROP_HALFLIFE, dt);
        // The wind-up's dip, eased in over it.
        let windup = mm.windup.map_or(0.0, |t| {
            let x = (t / JUMP_WINDUP).clamp(0.0, 1.0);
            JUMP_DIP * h * x * x * (3.0 - 2.0 * x)
        });
        let dip = match mm.land {
            Some((t, depth)) => {
                let x = t / LAND_PEAK;
                mm.land = (x < 8.0).then_some((t + dt, depth));
                depth * h * x * (1.0 - x).exp()
            }
            None => 0.0,
        };
        let sprint_drop = SPRINT_DROP * h * mm.sprint;
        // A captured jump's own rise taken out (the physics lifts the body).
        let lift = match mm.jump {
            Some(JumpPhase::Run { event, .. }) => {
                let e = &db.jumps[event];
                let k = ((mm.instance.cur.time - e.takeoff) * nvf_motion_match::SAMPLE_RATE).round();
                if k >= 0.0 { e.lift.get(k as usize).or(e.lift.last()).copied().unwrap_or(0.0) * h } else { 0.0 }
            }
            _ => 0.0,
        };
        let MotionMatching { pose, drop, stride, .. } = &mut *mm;
        // Longer strides first, then the hips lowered over the feet where they are.
        legs.warp_stride(pose, Vec3::Y, *stride);
        legs.lower_hips(pose, *drop + dip + windup + sprint_drop);
        if lift > 0.0 {
            legs.shift_hips(pose, lift);
        }
    }
    mm.log_in -= dt;
    if mm.log_in <= 0.0 {
        mm.log_in = 1.0;
        let i = &mm.instance;
        let v = Vec2::from(root.velocity).length();
        info!(
            "motion matching: clip {} at {:.1} s ×{:.2} stride ×{:.2}, {:.0} units a second, heading {:.0}°, cost {:.2} over {} frames, {} jumps, {:.0} units moved{}",
            i.clip_name(&db),
            i.cur.time,
            i.time_scale,
            mm.stride,
            v,
            player.heading.to_degrees(),
            i.last_cost,
            i.last_weighed,
            i.switches,
            mm.moved,
            if mm.strafing { ", strafing" } else { "" }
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
