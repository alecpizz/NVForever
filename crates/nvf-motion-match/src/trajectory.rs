//! The root trajectory: where the character has been (the gem's `TrajectoryHistory`) and
//! where it is asked to go (`TrajectoryQuery`), on the ground in world space.

use glam::Vec2;

/// The trajectory feature's sampling (`FeatureTrajectory.h` defaults).
pub const PAST_SAMPLES: usize = 4;
pub const PAST_TIME: f32 = 0.7;
pub const FUTURE_SAMPLES: usize = 6;
pub const FUTURE_TIME: f32 = 1.2;
pub const PAST_COST: f32 = 0.5;
pub const FUTURE_COST: f32 = 0.75;
/// Seconds of history kept (`m_trajectorySecsToTrack`).
pub const HISTORY_SECONDS: f32 = 5.0;
/// How fast the predicted path bends towards the target, and the facing turns to it
/// (`TrajectoryQuery.h`).
pub const POSITION_BIAS: f32 = 2.0;
pub const ROTATION_BIAS: f32 = 3.0;

/// A point on the trajectory: position and unit facing direction.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ControlPoint {
    pub pos: Vec2,
    pub facing: Vec2,
}

impl ControlPoint {
    fn lerp(a: ControlPoint, b: ControlPoint, t: f32) -> ControlPoint {
        ControlPoint { pos: a.pos.lerp(b.pos, t), facing: a.facing.lerp(b.facing, t) }
    }
}

/// The character's recent root positions and facings, keyed by time.
#[derive(Debug, Clone, Default)]
pub struct History {
    keys: Vec<(f32, ControlPoint)>,
    now: f32,
}

impl History {
    /// Start over, filled with `at` as if the character had stood there for the whole
    /// span (the gem prefills at 60 Hz).
    pub fn reset(&mut self, at: ControlPoint) {
        self.keys.clear();
        self.now = 0.0;
        let dt = 1.0 / 60.0;
        for _ in 0..(HISTORY_SECONDS / dt) as usize {
            self.add(at);
            self.advance(dt);
        }
    }

    pub fn add(&mut self, at: ControlPoint) {
        self.keys.push((self.now, at));
        while self.keys.len() > 2 && self.keys[self.keys.len() - 2].0 - self.keys[0].0 > HISTORY_SECONDS {
            self.keys.remove(0);
        }
    }

    pub fn advance(&mut self, dt: f32) {
        self.now += dt;
    }

    /// The kept control points, oldest first (for drawing).
    pub fn points(&self) -> impl Iterator<Item = &ControlPoint> {
        self.keys.iter().map(|k| &k.1)
    }

    /// Where the character was `ago` seconds before the latest sample.
    pub fn at(&self, ago: f32) -> ControlPoint {
        let Some(&(last, p)) = self.keys.last() else { return ControlPoint::default() };
        let t = last - ago;
        let i = self.keys.partition_point(|k| k.0 <= t);
        if i == 0 {
            return self.keys[0].1;
        }
        if i >= self.keys.len() {
            return p;
        }
        let (a, b) = (self.keys[i - 1], self.keys[i]);
        let span = (b.0 - a.0).max(1e-6);
        ControlPoint::lerp(a.1, b.1, (t - a.0) / span)
    }
}

/// The query's control points, world space.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub past: [ControlPoint; PAST_SAMPLES],
    pub future: [ControlPoint; FUTURE_SAMPLES],
}

/// The past control points: the history at 0, 0.23, 0.47 and 0.7 s ago.
pub fn past(history: &History) -> [ControlPoint; PAST_SAMPLES] {
    std::array::from_fn(|i| history.at(i as f32 / (PAST_SAMPLES - 1) as f32 * PAST_TIME))
}

/// The gem's `PredictFutureTrajectory`: from the character at `pos` facing `facing`
/// towards `target`. Within `dead_zone` of the target (or `face` given) the path is a
/// straight line to the target with the given facing throughout; otherwise it starts
/// along the facing and bends towards the target, the facing turning to the target.
pub fn predict(pos: Vec2, facing: Vec2, target: Vec2, face: Option<Vec2>, dead_zone: f32) -> [ControlPoint; FUTURE_SAMPLES] {
    let to_target = target - pos;
    let sections = (FUTURE_SAMPLES - 1) as f32;
    let still = to_target.length() <= dead_zone;
    // The gem's per-sample step: the distance over the time range, over the sections.
    let step = if still { 0.0 } else { to_target.length() / FUTURE_TIME / sections };
    let face = if still { Some(face.unwrap_or(facing)) } else { face };
    let mut pts = [ControlPoint::default(); FUTURE_SAMPLES];
    if let Some(f) = face {
        for (i, p) in pts.iter_mut().enumerate() {
            let t = i as f32 / sections;
            *p = ControlPoint { pos: pos.lerp(target, t), facing: f.normalize_or(facing) };
        }
        return pts;
    }
    let dir = to_target.normalize_or_zero();
    let (h0, h1) = (crate::heading_of(facing), crate::heading_of(dir));
    pts[0] = ControlPoint { pos, facing };
    for i in 1..FUTURE_SAMPLES {
        let t = i as f32 / sections;
        let w = 1.0 - (1.0 - t).powf(POSITION_BIAS);
        let delta = pts[i - 1].facing.lerp(dir, w) * step;
        let wr = 1.0 - (1.0 - t).powf(ROTATION_BIAS);
        let h = h0 + crate::wrap(h1 - h0) * wr;
        pts[i] = ControlPoint { pos: pts[i - 1].pos + delta, facing: crate::forward(h) };
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reads_back_by_age() {
        let mut h = History::default();
        h.reset(ControlPoint { pos: Vec2::ZERO, facing: Vec2::Y });
        for i in 1..=60 {
            h.add(ControlPoint { pos: Vec2::new(i as f32, 0.0), facing: Vec2::Y });
            h.advance(1.0 / 60.0);
        }
        // The last sample was added before the last advance: it is the latest.
        assert!((h.at(0.0).pos.x - 60.0).abs() < 1e-3);
        assert!((h.at(0.5).pos.x - 30.0).abs() < 0.6);
        assert!(h.at(10.0).pos.x.abs() < 1e-3);
    }

    #[test]
    fn prediction_bends_towards_the_target() {
        // Facing north, the target due east: the path starts north and ends heading east.
        let pts = predict(Vec2::ZERO, Vec2::Y, Vec2::new(300.0, 0.0), None, 14.0);
        assert_eq!(pts[0].pos, Vec2::ZERO);
        assert!(pts[1].pos.y > 0.0);
        assert!(pts[5].pos.x > pts[1].pos.x);
        assert!((pts[5].facing - Vec2::X).length() < 1e-3);
        // Standing: all at the start, facing as given.
        let still = predict(Vec2::ZERO, Vec2::Y, Vec2::new(1.0, 0.0), None, 14.0);
        assert!(still.iter().all(|p| p.pos.length() < 1.01 && p.facing == Vec2::Y));
    }
}
