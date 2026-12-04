//! Retargeting the source clips onto the game's skeleton [engineering choice: O3DE's
//! gem plays the clips on the actor they were captured on; this is ours].
//!
//! Every mapped bone takes the source joint's turn away from its rest pose, in the
//! model's frame: `target(t) = source(t) · source_rest⁻¹ · align · target_rest`, where
//! `align` turns the target bone, in its rest pose, to point along the source's (the
//! source stands in a T-pose, the game's skeleton may not). The pelvis also takes the
//! source's position, scaled by the two pelvis heights; every other bone keeps its rest
//! offset from its parent. Bones not mapped (twists, fingers) keep their rest pose.

use crate::source::{self, Joint, SourceClip, SourceRest};
use glam::{Quat, Vec2, Vec3};

/// The game's skeleton: names, parents (a parent before its children), the local
/// transforms a pose starts from (a held node at the identity) and the bind pose.
#[derive(Debug, Clone)]
pub struct TargetSkeleton {
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    /// Local rest transforms (translation, rotation), the game's frame: what a bone the
    /// retarget does not drive keeps.
    pub rest: Vec<(Vec3, Quat)>,
    /// The bind pose in the model's frame (relative to node 0), if it differs from the
    /// rest's: the posture the source's rest pose is lined up with, and the pelvis height
    /// the scale comes from. The game's `Bip01` holds the hips' height and a quarter turn
    /// in its bind, and the animator holds it at the identity.
    pub bind: Option<Vec<(Vec3, Quat)>>,
}

impl TargetSkeleton {
    pub fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Model-space rest transforms (relative to node 0).
    pub fn rest_world(&self) -> Vec<(Vec3, Quat)> {
        let mut w: Vec<(Vec3, Quat)> = Vec::with_capacity(self.rest.len());
        for (i, &(t, r)) in self.rest.iter().enumerate() {
            w.push(match self.parents[i] {
                Some(p) => {
                    let (pt, pr) = w[p];
                    (pt + pr * t, (pr * r).normalize())
                }
                None => (t, r),
            });
        }
        w
    }
}

/// A source joint driving a target bone, the joints whose direction from it lines the
/// two rest poses up (none: the rest poses taken as they are), and whether the bone
/// takes the joint's position too (the hips).
pub struct BoneMap {
    pub source: &'static str,
    pub target: &'static str,
    pub align: Option<(&'static str, &'static str)>,
    pub moves: bool,
}

const fn map(source: &'static str, target: &'static str, align: Option<(&'static str, &'static str)>) -> BoneMap {
    BoneMap { source, target, align, moves: false }
}

const fn hips(target: &'static str) -> BoneMap {
    BoneMap { source: "C_pelvis_JNT", target, align: None, moves: true }
}

/// O3DE's Rin onto the game's `Bip01` skeleton. `Bip01 NonAccum` (the hips' node the
/// spine hangs from) and `Bip01 Pelvis` (the legs') both follow Rin's pelvis.
pub const RIN_TO_BIP01: [BoneMap; 24] = [
    hips("Bip01 NonAccum"),
    hips("Bip01 Pelvis"),
    map("C_spine_01_JNT", "Bip01 Spine", None),
    map("C_spine_02_JNT", "Bip01 Spine1", None),
    map("C_spine_04_JNT", "Bip01 Spine2", None),
    map("C_neck_01_JNT", "Bip01 Neck", Some(("C_head_JNT", "Bip01 Head"))),
    map("C_neck_02_JNT", "Bip01 Neck1", None),
    map("C_head_JNT", "Bip01 Head", None),
    map("L_clavicle_JNT", "Bip01 L Clavicle", Some(("L_arm_JNT", "Bip01 L UpperArm"))),
    map("L_arm_JNT", "Bip01 L UpperArm", Some(("L_elbow_JNT", "Bip01 L Forearm"))),
    map("L_elbow_JNT", "Bip01 L Forearm", Some(("L_wrist_JNT", "Bip01 L Hand"))),
    map("L_wrist_JNT", "Bip01 L Hand", None),
    map("R_clavicle_JNT", "Bip01 R Clavicle", Some(("R_arm_JNT", "Bip01 R UpperArm"))),
    map("R_arm_JNT", "Bip01 R UpperArm", Some(("R_elbow_JNT", "Bip01 R Forearm"))),
    map("R_elbow_JNT", "Bip01 R Forearm", Some(("R_wrist_JNT", "Bip01 R Hand"))),
    map("R_wrist_JNT", "Bip01 R Hand", None),
    map("L_leg_JNT", "Bip01 L Thigh", Some(("L_knee_JNT", "Bip01 L Calf"))),
    map("L_knee_JNT", "Bip01 L Calf", Some(("L_foot_JNT", "Bip01 L Foot"))),
    map("L_foot_JNT", "Bip01 L Foot", Some(("L_toe_JNT", "Bip01 L Toe0"))),
    map("L_toe_JNT", "Bip01 L Toe0", None),
    map("R_leg_JNT", "Bip01 R Thigh", Some(("R_knee_JNT", "Bip01 R Calf"))),
    map("R_knee_JNT", "Bip01 R Calf", Some(("R_foot_JNT", "Bip01 R Foot"))),
    map("R_foot_JNT", "Bip01 R Foot", Some(("R_toe_JNT", "Bip01 R Toe0"))),
    map("R_toe_JNT", "Bip01 R Toe0", None),
];

fn src(name: &str) -> usize {
    source::JOINTS.iter().position(|j| *j == name).expect("a source joint")
}

/// The source root's place on the ground: position (x, y) and compass heading.
pub fn root_frame(j: &Joint) -> (Vec2, f32) {
    let f = j.rot * Vec3::Y;
    (j.pos.truncate(), crate::heading_of(Vec2::new(f.x, f.y)))
}

/// A heading's turn about +z, as a rotation (the game's compass turns clockwise).
pub fn heading_rot(h: f32) -> Quat {
    Quat::from_rotation_z(-h)
}

/// The retarget, built once for a skeleton.
pub struct Retarget {
    /// Target bones written (mapped bones and every ancestor below node 0), parents first.
    pub out: Vec<usize>,
    /// For each `out` bone: its mapping (source joint, rest offset `source_rest⁻¹ · align ·
    /// target_bind`, and for a bone that moves with the joint, its bind position less the
    /// joint's rest position scaled), none for an unmapped ancestor.
    mapped: Vec<Option<(usize, Quat, Option<Vec3>)>>,
    /// Target length per source centimetre (pelvis heights).
    pub scale: f32,
    skel: TargetSkeleton,
    missing: Vec<&'static str>,
}

impl Retarget {
    pub fn new(skel: &TargetSkeleton, rest: &SourceRest, maps: &[BoneMap]) -> Result<Retarget, String> {
        let tw = skel.bind.clone().unwrap_or_else(|| skel.rest_world());
        let pelvis = skel.index("Bip01 Pelvis").ok_or("the skeleton has no Bip01 Pelvis")?;
        let src_pelvis = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
        let scale = if src_pelvis > 1.0 && tw[pelvis].0.z > 1.0 { tw[pelvis].0.z / src_pelvis } else { return Err(format!("pelvis heights {src_pelvis} (source) and {} (target): no scale", tw[pelvis].0.z)) };
        let mut missing = Vec::new();
        let mut mapped_of = vec![None; skel.names.len()];
        for m in maps {
            let Some(t) = skel.index(m.target) else {
                missing.push(m.target);
                continue;
            };
            let s = src(m.source);
            let align = m.align.and_then(|(sc, tc)| {
                let tc = skel.index(tc)?;
                let ds = (rest.joints[src(sc)].pos - rest.joints[s].pos).normalize_or_zero();
                let dt = (tw[tc].0 - tw[t].0).normalize_or_zero();
                (ds != Vec3::ZERO && dt != Vec3::ZERO).then(|| Quat::from_rotation_arc(dt, ds))
            });
            let offset = rest.joints[s].rot.inverse() * align.unwrap_or(Quat::IDENTITY) * tw[t].1;
            let src_at = rest.joints[s].pos - rest.joints[source::ROOT].pos;
            let moves = m.moves.then(|| tw[t].0 - src_at * scale);
            mapped_of[t] = Some((s, offset.normalize(), moves));
        }
        // The written bones: mapped ones and their ancestors, below node 0.
        let mut write = vec![false; skel.names.len()];
        for (t, m) in mapped_of.iter().enumerate() {
            if m.is_some() {
                let mut k = Some(t);
                while let Some(i) = k.filter(|&i| i != 0) {
                    write[i] = true;
                    k = skel.parents[i];
                }
            }
        }
        let out: Vec<usize> = (0..skel.names.len()).filter(|&i| write[i]).collect();
        let mapped = out.iter().map(|&i| mapped_of[i]).collect();
        Ok(Retarget { out, mapped, scale, skel: skel.clone(), missing })
    }

    /// Target bones the map names that the skeleton lacks.
    pub fn missing(&self) -> &[&'static str] {
        &self.missing
    }

    /// The pose of one source sample: local (translation, rotation) of each `out` bone.
    pub fn pose(&self, sample: &[Joint]) -> Vec<(Vec3, Quat)> {
        // The source in its root's frame: the model's frame of the target.
        let (rp, rh) = root_frame(&sample[source::ROOT]);
        let inv = heading_rot(rh).inverse();
        let model_rot = |j: &Joint| inv * j.rot;
        let model_pos = |j: &Joint| inv * (j.pos - rp.extend(sample[source::ROOT].pos.z));
        let mut world: Vec<(Vec3, Quat)> = vec![(Vec3::ZERO, Quat::IDENTITY); self.skel.names.len()];
        let mut out = Vec::with_capacity(self.out.len());
        let mut k = 0;
        for i in 1..self.skel.names.len() {
            let (pt, pr) = self.skel.parents[i].map_or((Vec3::ZERO, Quat::IDENTITY), |p| world[p]);
            let (rt, rr) = self.skel.rest[i];
            let written = self.out.get(k) == Some(&i);
            let (lt, lr) = match written.then(|| self.mapped[k]).flatten() {
                Some((s, offset, moves)) => {
                    let wr = (model_rot(&sample[s]) * offset).normalize();
                    let lr = (pr.inverse() * wr).normalize();
                    let lt = match moves {
                        Some(off) => pr.inverse() * (model_pos(&sample[s]) * self.scale + off - pt),
                        None => rt,
                    };
                    (lt, lr)
                }
                None => (rt, rr),
            };
            world[i] = (pt + pr * lt, (pr * lr).normalize());
            if written {
                out.push((lt, lr));
                k += 1;
            }
        }
        out
    }

    /// Every sample of a clip.
    pub fn clip(&self, clip: &SourceClip) -> Vec<Vec<(Vec3, Quat)>> {
        clip.samples.iter().map(|s| self.pose(s)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source rest pose and a target skeleton whose mapped bones line up: the rest
    /// sample comes out as the target's rest pose.
    #[test]
    fn rest_maps_to_rest() {
        let n = source::JOINTS.len();
        let mut joints = vec![Joint { pos: Vec3::ZERO, rot: Quat::IDENTITY }; n];
        joints[source::PELVIS].pos = Vec3::new(0.0, 0.0, 100.0);
        let rest = SourceRest { joints: joints.clone() };
        let skel = TargetSkeleton {
            names: vec!["Scene Root".into(), "Bip01".into(), "Bip01 Pelvis".into(), "Bip01 Spine".into()],
            parents: vec![None, Some(0), Some(1), Some(2)],
            bind: None,
            rest: vec![
                (Vec3::ZERO, Quat::IDENTITY),
                (Vec3::ZERO, Quat::IDENTITY),
                (Vec3::new(0.0, 0.0, 70.0), Quat::from_rotation_x(0.3)),
                (Vec3::new(0.0, 0.0, 5.0), Quat::from_rotation_y(0.2)),
            ],
        };
        let r = Retarget::new(&skel, &rest, &RIN_TO_BIP01).unwrap();
        assert!((r.scale - 0.7).abs() < 1e-5);
        assert_eq!(r.out, vec![1, 2, 3]);
        let pose = r.pose(&joints);
        for (k, &i) in r.out.iter().enumerate() {
            assert!((pose[k].0 - skel.rest[i].0).length() < 1e-3, "bone {i} translation");
            assert!(pose[k].1.angle_between(skel.rest[i].1) < 1e-3, "bone {i} rotation");
        }
        // The source pelvis turned 0.5 rad about z: the target's turns the same way.
        let mut turned = joints.clone();
        turned[source::PELVIS].rot = Quat::from_rotation_z(0.5);
        let p = r.pose(&turned);
        let want = Quat::from_rotation_z(0.5) * skel.rest[2].1;
        assert!(p[1].1.angle_between(want) < 1e-3);
    }
}
