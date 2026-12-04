//! Motion matching for the player's locomotion (experimental).
//!
//! A port of O3DE's MotionMatching gem (`Gems/MotionMatching` in o3de/o3de, development
//! branch, read 2026-12-04; Apache-2.0 OR MIT, "Copyright (c) Contributors to the Open
//! 3D Engine Project", taken under MIT: `O3DE-LICENSE-MIT.txt`; the blog post "Motion Matching in O3DE, a Data-Driven Animation
//! Technique", 2022). Its data is O3DE's own sample motion capture
//! (`Gems/MotionMatching/Assets/Animations/*.fbx`, the actor Rin): loaded at run time from
//! a folder the player points at, never shipped or committed, and retargeted onto the
//! game's skeleton ([`retarget`]).
//!
//! What is the gem's, and kept as it is:
//! - the default feature schema (`FeatureSchemaDefault.cpp`): the root trajectory (4 past
//!   samples over 0.7 s, 6 future samples over 1.2 s, cost factors 0.5 and 0.75), the
//!   left and right foot positions, their velocities (cost factor 0.75) and the pelvis
//!   velocity, all relative to the root joint;
//! - the costs (`Feature.cpp`, `FeatureTrajectory.cpp`): absolute residuals for the
//!   trajectory (position, position delta, facing ×2), squared for the others (the
//!   controllable-character anim graph's `residualType`);
//! - the database at 30 frames a second, frames in a clip's discard ranges left out, a
//!   KD-tree over the non-trajectory features as the broad phase (depth 15, 1000 frames
//!   a leaf) and every feature's cost as the narrow phase, frames in a clip's last second
//!   never chosen (`MotionMatchingData.cpp`, `KdTree.cpp`, `MotionMatchingInstance.cpp`);
//! - the search 5 times a second, a jump to the best frame unless it is within 0.1 s of
//!   where the clip already is, and a linear crossfade over one search interval;
//! - the trajectory history (5 s kept) and the target-driven future trajectory
//!   (`TrajectoryQuery.cpp`: position bias 2, rotation bias 3, dead zone 0.2 m);
//! - the 17 clips the gem's controllable-character anim graph matches against.
//!
//! What differs [engineering choice]:
//! - joint velocities are central differences over one database frame either side
//!   (the gem's are over ±0.025 s), from the 30 Hz samples;
//! - the root motion's crossfade goes from the old clip to the new one, as the pose's
//!   does (the gem's `PostUpdate` weights the two the other way round);
//! - features are measured on the source actor in the game's frame and scaled to the
//!   game's skeleton, rather than on a retargeted actor (the same numbers when the
//!   retarget keeps the feet where the source has them, which it does for the root and
//!   pelvis and nearly does for the legs).

pub mod bvh;
pub mod database;
pub mod instance;
pub mod kdtree;
pub mod retarget;
pub mod source;
pub mod trajectory;
pub mod ual;

pub use database::{BuildSettings, Database, Stance};
pub use instance::{Goal, Instance, Playing, Step};
pub use retarget::TargetSkeleton;

/// Database frames a second (the gem's `m_sampleRate`).
pub const SAMPLE_RATE: f32 = 30.0;
/// Searches a second (`m_lowestCostSearchFrequency`).
pub const SEARCH_FREQUENCY: f32 = 5.0;

/// The clips the gem's controllable character matches against (its anim graph's
/// `motionIds`): the motion set's clips but crouching, jumps, pushes and out-of-range.
pub const CONTROLLABLE_CLIPS: [&str; 17] = [
    "Acceleration1",
    "Circles1",
    "FreeRoaming1",
    "Jog1",
    "MixedLocomotion1",
    "Run1",
    "FreeRoaming2",
    "WalkStopTurnPivot1",
    "Snake1",
    "TurnOnSpot1",
    "Walk1",
    "WalkTurns1",
    "JogPivotTurn1",
    "RunPivotTurn1",
    "WalkStopTurn1",
    "Walk2",
    "WalkPivotTurn1",
];

/// A compass heading's forward direction (0 north = +y, π/2 east = +x), the game's.
pub fn forward(heading: f32) -> glam::Vec2 {
    glam::Vec2::new(heading.sin(), heading.cos())
}

/// The compass heading of a direction on the ground.
pub fn heading_of(dir: glam::Vec2) -> f32 {
    dir.x.atan2(dir.y)
}

/// An angle in (−π, π].
pub fn wrap(a: f32) -> f32 {
    std::f32::consts::PI - (std::f32::consts::PI - a).rem_euclid(std::f32::consts::TAU)
}

/// A point on the ground in a frame at `pos` facing `heading`: world to local (x right,
/// y forward).
pub fn to_local(pos: glam::Vec2, heading: f32, p: glam::Vec2) -> glam::Vec2 {
    let d = p - pos;
    let (s, c) = heading.sin_cos();
    // Right is (cos h, −sin h), forward (sin h, cos h).
    glam::Vec2::new(d.x * c - d.y * s, d.x * s + d.y * c)
}

/// A direction on the ground into a frame facing `heading`.
pub fn dir_to_local(heading: f32, d: glam::Vec2) -> glam::Vec2 {
    to_local(glam::Vec2::ZERO, heading, d)
}

/// Local (x right, y forward) to world, in a frame at `pos` facing `heading`.
pub fn to_world(pos: glam::Vec2, heading: f32, l: glam::Vec2) -> glam::Vec2 {
    let (s, c) = heading.sin_cos();
    pos + glam::Vec2::new(c, -s) * l.x + glam::Vec2::new(s, c) * l.y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_frames_round_trip() {
        let (pos, h) = (glam::Vec2::new(10.0, -4.0), 1.1);
        let p = glam::Vec2::new(3.0, 7.0);
        let l = to_local(pos, h, p);
        assert!((to_world(pos, h, l) - p).length() < 1e-4);
        // Straight ahead is +y locally.
        let ahead = pos + forward(h) * 5.0;
        assert!((to_local(pos, h, ahead) - glam::Vec2::new(0.0, 5.0)).length() < 1e-4);
        assert!((heading_of(forward(h)) - h).abs() < 1e-5);
    }
}
