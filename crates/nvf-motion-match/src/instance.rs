//! One character's motion matching (the gem's `MotionMatchingInstance`): the clip playing
//! and the one fading out, the trajectory, the search five times a second, the pose and
//! the root's move each frame.

use crate::database::{Database, COLUMNS, KD_FROM};
use crate::trajectory::{self, ControlPoint, History, Query};
use crate::{forward, to_world, SEARCH_FREQUENCY};
use glam::{Quat, Vec2, Vec3};

/// Where a clip is playing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playing {
    pub clip: usize,
    pub time: f32,
}

/// What a frame did to the character's root.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Step {
    /// The move on the ground, world space (target units).
    pub moved: Vec2,
    /// The turn, compass radians (clockwise from above).
    pub turn: f32,
    /// A search jumped to another frame.
    pub switched: bool,
}

/// What the character is asked to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Goal {
    /// Where to go (world, on the ground).
    pub target: Vec2,
    /// Face this way all along (strafing), or `None` to face the way it goes.
    pub face: Option<Vec2>,
    /// Within this distance of the target it stands (target units).
    pub dead_zone: f32,
    /// The wanted future trajectory, given whole (a simulated character's prediction), in
    /// place of the gem's prediction from the target.
    pub future: Option<[ControlPoint; trajectory::FUTURE_SAMPLES]>,
    /// Search this frame whatever the interval (the input changed sharply).
    pub force_search: bool,
    /// The clips to pick from.
    pub stance: crate::Stance,
}

pub struct Instance {
    pub cur: Playing,
    pub prev: Playing,
    /// The row the last search chose.
    chosen: Option<usize>,
    blending: bool,
    pub blend_weight: f32,
    blend_time: f32,
    since_search: f32,
    history: History,
    pub query: Query,
    query_vec: Vec<f32>,
    pose_a: Vec<(Vec3, Quat)>,
    pose_b: Vec<(Vec3, Quat)>,
    /// The cost of the last search's choice, and how many frames it weighed.
    pub last_cost: f32,
    pub last_weighed: usize,
    pub switches: u64,
    /// Weigh every frame instead of the KD-tree's (the gem's `mm_useKdTree` off).
    pub brute_force: bool,
    /// Seconds between searches (the gem's 1 / 5 Hz).
    pub search_interval: f32,
    /// How fast the clips play (1: as captured; more for a sprint faster than any take).
    pub time_scale: f32,
    /// No searches: the clip set by [`Instance::play`] plays on.
    pub hold: bool,
    /// Inertialization in place of the crossfade: on a jump the old pose's difference
    /// from the new one is kept as an offset that decays with this half-life (seconds);
    /// `None`: the gem's crossfade over a search interval.
    pub inertial_halflife: Option<f32>,
    /// The inertial offsets (translation, rotation) per bone, and the last pose given.
    offsets: Vec<(Vec3, Quat)>,
    last_out: Vec<(Vec3, Quat)>,
    /// Seconds the offsets have not decayed for yet.
    decay_dt: f32,
}

impl Instance {
    pub fn new() -> Instance {
        Instance {
            cur: Playing { clip: 0, time: 0.0 },
            prev: Playing { clip: 0, time: 0.0 },
            chosen: None,
            blending: false,
            blend_weight: 1.0,
            blend_time: 0.0,
            since_search: f32::INFINITY,
            history: History::default(),
            query: Query::default(),
            query_vec: vec![0.0; COLUMNS],
            pose_a: Vec::new(),
            pose_b: Vec::new(),
            last_cost: 0.0,
            last_weighed: 0,
            switches: 0,
            brute_force: false,
            search_interval: 1.0 / SEARCH_FREQUENCY,
            time_scale: 1.0,
            hold: false,
            inertial_halflife: None,
            offsets: Vec::new(),
            last_out: Vec::new(),
            decay_dt: 0.0,
        }
    }

    /// Start over with the character standing at `pos` facing `heading`: the history is
    /// filled with it, and the next update searches at once.
    pub fn reset(&mut self, pos: Vec2, heading: f32) {
        self.history.reset(ControlPoint { pos, facing: forward(heading) });
        self.since_search = f32::INFINITY;
        self.blending = false;
        self.blend_weight = 1.0;
        self.chosen = None;
        self.offsets.clear();
        self.last_out.clear();
    }

    /// One frame of `dt` seconds for the character at `pos` facing `heading`.
    pub fn update(&mut self, db: &Database, dt: f32, pos: Vec2, heading: f32, goal: Goal) -> Step {
        if db.frames.is_empty() {
            return Step::default();
        }
        self.history.add(ControlPoint { pos, facing: forward(heading) });
        self.history.advance(dt);
        self.query.past = trajectory::past(&self.history);
        self.query.future = goal.future.unwrap_or_else(|| trajectory::predict(pos, forward(heading), goal.target, goal.face, goal.dead_zone));
        let dur = |p: &Playing| db.clips[p.clip].duration;
        // The clips play on, holding at their last frame.
        let cur_from = self.cur.time;
        let clip_dt = dt * self.time_scale.max(0.0);
        let mut cur_to = (self.cur.time + clip_dt).min(dur(&self.cur));
        let prev_from = self.prev.time;
        let prev_to = (self.prev.time + clip_dt).min(dur(&self.prev));
        self.prev.time = prev_to;
        self.since_search += dt;
        let interval = self.search_interval;
        self.decay_dt += dt;
        if self.blending {
            self.blend_time += dt;
            if self.blend_time > interval {
                (self.blend_weight, self.blend_time, self.blending) = (1.0, interval, false);
            } else {
                self.blend_weight = (self.blend_time / interval).clamp(0.0, 1.0);
            }
        }
        let mut switched = false;
        let mut cur_from = cur_from;
        let mut prev_delta_from = (prev_from, prev_to);
        if !self.hold && (self.since_search >= interval || goal.force_search) {
            let best = self.search(db, cur_to, pos, heading, goal.stance);
            if let Some(best) = best {
                let clip = db.row_clip[best] as usize;
                let t = (best - db.clips[clip].start) as f32 / crate::SAMPLE_RATE;
                let same_place = clip == self.cur.clip && (cur_to - t).abs() < 0.1;
                if Some(best) != self.chosen && !same_place {
                    // The playing clip fades out from where it got to; the chosen one
                    // plays from its frame.
                    self.prev = Playing { clip: self.cur.clip, time: cur_to };
                    prev_delta_from = (cur_from, cur_to);
                    self.chosen = Some(best);
                    self.cur = Playing { clip, time: t };
                    cur_from = (t - dt).max(0.0);
                    cur_to = t;
                    if self.inertial_halflife.is_some() {
                        self.inertialize(db);
                    } else {
                        (self.blending, self.blend_weight, self.blend_time) = (true, 0.0, 0.0);
                    }
                    self.switches += 1;
                    switched = true;
                }
            }
            self.since_search = 0.0;
        }
        self.cur.time = cur_to;
        // The root's move: the playing clip's, faded from the old clip's while blending.
        let (mut local, mut turn) = db.clips[self.cur.clip].root_delta(cur_from, cur_to);
        if self.blend_weight < 1.0 {
            let pc = if switched { db.clips[self.prev.clip].root_delta(prev_delta_from.0, prev_delta_from.1) } else { db.clips[self.prev.clip].root_delta(prev_from, prev_to) };
            let w = self.blend_weight;
            local = pc.0.lerp(local, w);
            turn = pc.1 + (turn - pc.1) * w;
        }
        Step { moved: to_world(Vec2::ZERO, heading, local), turn, switched }
    }

    /// The lowest-cost row for the query (`FindLowestCostFrameIndex`): the KD-tree's
    /// frames near the pose, each weighed in full; none in a clip's last second.
    fn search(&mut self, db: &Database, now: f32, pos: Vec2, heading: f32, stance: crate::Stance) -> Option<usize> {
        let (frames, kd) = db.set(stance);
        // The pose part is the playing clip's at the new time (the gem samples it there).
        let row = db.row_at(self.cur.clip, now);
        self.query_vec.copy_from_slice(db.row(row));
        db.fill_trajectory(&mut self.query_vec, &self.query, pos, heading);
        let near = if self.brute_force { &[][..] } else { kd.nearest(&self.query_vec[KD_FROM..]) };
        let candidates: &[u32] = if near.is_empty() { frames } else { near };
        let mut best = None;
        let mut min = f32::INFINITY;
        for &r in candidates {
            let r = r as usize;
            let c = &db.clips[db.row_clip[r] as usize];
            let t = (r - c.start) as f32 / crate::SAMPLE_RATE;
            if t >= c.duration - 1.0 {
                continue;
            }
            let cost = db.cost(r, &self.query_vec);
            if cost < min {
                (min, best) = (cost, Some(r));
            }
        }
        self.last_cost = min;
        self.last_weighed = candidates.len();
        best
    }

    /// A jump with inertialization: the offset from the new pose to the last one given.
    fn inertialize(&mut self, db: &Database) {
        db.clips[self.cur.clip].pose_at(self.cur.time, &mut self.pose_b);
        if self.last_out.len() != self.pose_b.len() {
            self.offsets.clear();
            return;
        }
        self.offsets = self.last_out.iter().zip(&self.pose_b).map(|(o, n)| (o.0 - n.0, (o.1 * n.1.inverse()).normalize())).collect();
        self.decay_dt = 0.0;
    }

    /// The pose now: local transforms of [`Database::bones`].
    pub fn pose(&mut self, db: &Database, out: &mut Vec<(Vec3, Quat)>) {
        db.clips[self.cur.clip].pose_at(self.cur.time, &mut self.pose_b);
        if let Some(h) = self.inertial_halflife {
            let k = (-std::f32::consts::LN_2 * self.decay_dt / h.max(1e-3)).exp();
            self.decay_dt = 0.0;
            for o in &mut self.offsets {
                o.0 *= k;
                o.1 = Quat::IDENTITY.slerp(o.1, k);
            }
            out.clear();
            if self.offsets.len() == self.pose_b.len() {
                out.extend(self.pose_b.iter().zip(&self.offsets).map(|(n, o)| (n.0 + o.0, (o.1 * n.1).normalize())));
            } else {
                out.clone_from(&self.pose_b);
            }
            self.last_out.clone_from(out);
            return;
        }
        if self.blend_weight >= 1.0 {
            out.clone_from(&self.pose_b);
            return;
        }
        db.clips[self.prev.clip].pose_at(self.prev.time, &mut self.pose_a);
        let w = self.blend_weight;
        out.clear();
        out.extend(self.pose_a.iter().zip(&self.pose_b).map(|(a, b)| (a.0.lerp(b.0, w), a.1.slerp(b.1, w))));
    }

    /// Play `clip` from `time`, from the pose given last (inertialized).
    pub fn play(&mut self, db: &Database, clip: usize, time: f32) {
        self.prev = self.cur;
        self.cur = Playing { clip, time };
        self.chosen = None;
        if self.inertial_halflife.is_some() {
            self.inertialize(db);
        } else {
            (self.blending, self.blend_weight, self.blend_time) = (true, 0.0, 0.0);
        }
        self.switches += 1;
    }

    /// The trajectory history (the gem draws it as the path behind the character).
    pub fn history(&self) -> &History {
        &self.history
    }

    /// The row of the frame playing now.
    pub fn playing_row(&self, db: &Database) -> usize {
        db.row_at(self.cur.clip, self.cur.time)
    }

    /// The clip playing, for the log.
    pub fn clip_name<'a>(&self, db: &'a Database) -> &'a str {
        &db.clips[self.cur.clip].name
    }
}

impl Default for Instance {
    fn default() -> Self {
        Instance::new()
    }
}
