//! Quaternius's Universal Animation Library (CC0 1.0, quaternius.com): keyframed loops on
//! a UE-mannequin rig, in place. Read from its Unreal Engine FBX (`AL_Standard.fbx`),
//! each loop repeated and given the root motion its planted feet imply.

use crate::source::{self, Joint, SourceClip, SourceRest};
use glam::{Vec2, Vec3};
use std::path::Path;

/// The rig's joint for each of Rin's ([`source::JOINTS`]): the mannequin has three spine
/// joints and one neck, so Rin's fourth spine and second neck take the nearest.
pub const NAMES: [&str; 25] = [
    "root", "pelvis", "spine_01", "spine_02", "spine_03", "spine_03", "neck_01", "neck_01", "Head",
    "clavicle_l", "upperarm_l", "lowerarm_l", "hand_l",
    "clavicle_r", "upperarm_r", "lowerarm_r", "hand_r",
    "thigh_l", "calf_l", "foot_l", "ball_l",
    "thigh_r", "calf_r", "foot_r", "ball_r",
];

/// The loops read [design]: the sprint, which no motion capture we can use has.
pub const LOOPS: [&str; 1] = ["Sprint_Loop"];

/// The jump's clips, played in turn rather than matched [design]: the take-off (it opens
/// in the crouch before the spring), the air (a loop) and the landing.
pub const JUMPS: [&str; 3] = ["Jump_Start", "Jump_Loop", "Jump_Land"];

/// The stack holding the rest pose.
const REST: &str = "A_TPose";

fn chains(scene: &ufbx::Scene) -> Result<Vec<Vec<usize>>, String> {
    NAMES
        .iter()
        .map(|name| {
            let node = source::find(scene, name).ok_or_else(|| format!("joint {name} missing"))?;
            let mut chain = vec![node.element.typed_id as usize];
            let mut p = node.parent.as_ref();
            while let Some(q) = p {
                chain.push(q.element.typed_id as usize);
                p = q.parent.as_ref();
            }
            chain.reverse();
            Ok(chain)
        })
        .collect()
}

fn stack<'a>(scene: &'a ufbx::Scene, name: &str) -> Option<&'a ufbx::AnimStack> {
    scene.anim_stacks.iter().find(|s| s.element.name.as_ref().rsplit('|').next() == Some(name)).map(|s| &**s)
}

fn pose_at(scene: &ufbx::Scene, anim: &ufbx::Anim, chains: &[Vec<usize>], t: f64) -> Vec<Joint> {
    chains
        .iter()
        .map(|c| source::joint_of(c.iter().fold(glam::Affine3A::IDENTITY, |m, &k| m * source::affine(&ufbx::evaluate_transform(anim, &scene.nodes[k], t)))))
        .collect()
}

/// The loops `names` from the FBX at `fbx`, on Rin's scale (`rin_hips`: Rin's hips'
/// height), each repeated `repeats` times, with the rest pose. Each loop's speed: the
/// planted feet's backward slide, taken as the body's forward speed.
pub fn load(fbx: &Path, names: &[&str], rin_hips: f32, repeats: usize, moving: bool) -> Result<(Vec<(SourceClip, f32)>, SourceRest), String> {
    let scene = ufbx::load_file(&fbx.to_string_lossy(), ufbx::LoadOpts::default()).map_err(|e| format!("{}: {:?}", fbx.display(), e.description))?;
    let chains = chains(&scene)?;
    let rest_stack = stack(&scene, REST).ok_or_else(|| format!("{}: no {REST}", fbx.display()))?;
    let mut rest = pose_at(&scene, &rest_stack.anim, &chains, rest_stack.time_begin);
    let feet = rest[source::L_FOOT].pos.z.min(rest[source::R_FOOT].pos.z);
    let hips = rest[source::PELVIS].pos.z - feet;
    if hips <= 0.0 {
        return Err(format!("{}: hips below the feet at rest", fbx.display()));
    }
    let scale = rin_hips / hips;
    for j in rest.iter_mut() {
        j.pos = (j.pos - Vec3::Z * feet) * scale;
    }
    rest[0] = Joint { pos: Vec3::new(rest[1].pos.x, rest[1].pos.y, 0.0), rot: glam::Quat::IDENTITY };
    let mut out = Vec::new();
    for name in names {
        let s = stack(&scene, name).ok_or_else(|| format!("{}: no {name}", fbx.display()))?;
        let dt = 1.0 / crate::SAMPLE_RATE as f64;
        // One cycle, without the frame that repeats the first.
        let n = (((s.time_end - s.time_begin) / dt).round() as usize).max(2);
        let cycle: Vec<Vec<Joint>> = (0..n)
            .map(|i| {
                let mut p = pose_at(&scene, &s.anim, &chains, s.time_begin + i as f64 * dt * (s.time_end - s.time_begin) / (n as f64 * dt));
                for j in p.iter_mut() {
                    j.pos = (j.pos - Vec3::Z * feet) * scale;
                }
                p
            })
            .collect();
        let period = (s.time_end - s.time_begin) as f32;
        // The planted foot's slide: each foot's backward travel while it is down (within
        // 10 cm of its lowest), over the time it is down.
        let (mut travel, mut down) = (0.0f32, 0usize);
        for f in [source::L_FOOT, source::R_FOOT] {
            let low = cycle.iter().map(|p| p[f].pos.z).fold(f32::INFINITY, f32::min);
            for i in 0..n {
                let (a, b) = (&cycle[i], &cycle[(i + 1) % n]);
                if a[f].pos.z < low + 10.0 && b[f].pos.z < low + 10.0 {
                    travel += a[f].pos.y - b[f].pos.y;
                    down += 1;
                }
            }
        }
        let speed = if moving && down > 0 { (travel / (down as f32 * period / n as f32)).max(0.0) } else { 0.0 };
        let mut samples = Vec::with_capacity(n * repeats);
        for k in 0..n * repeats {
            let t = k as f32 * period / n as f32;
            let mut p = cycle[k % n].clone();
            for j in p.iter_mut() {
                j.pos.y += speed * t;
            }
            p[0] = Joint { pos: Vec3::new(p[1].pos.x, p[1].pos.y, 0.0), rot: crate::retarget::heading_rot(crate::heading_of(Vec2::Y)) };
            samples.push(p);
        }
        out.push((SourceClip { name: name.to_string(), samples, discard: Vec::new() }, speed));
    }
    Ok((out, SourceRest { joints: rest }))
}
