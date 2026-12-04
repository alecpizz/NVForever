//! Build the database from O3DE's assets and drive a character through a scripted run:
//! `cargo run --release -p nvf-motion-match --example simulate -- <o3de checkout or assets>`.
use glam::{Quat, Vec3};
use nvf_motion_match::retarget::{TargetSkeleton, RIN_TO_BIP01};
use nvf_motion_match::{source, Database};
use std::path::PathBuf;

/// A Bip01-named skeleton in the source's own rest pose (centimetres): the retarget is
/// then the identity on the mapped joints.
fn stand_in(rest: &source::SourceRest) -> TargetSkeleton {
    let mut names = vec!["Scene Root".to_string(), "Bip01".to_string()];
    let mut parents = vec![None, Some(0)];
    let mut world = vec![(Vec3::ZERO, Quat::IDENTITY), (Vec3::ZERO, Quat::IDENTITY)];
    let src_parent = |j: &str| -> Option<&'static str> {
        Some(match j {
            "C_pelvis_JNT" => return None,
            "C_spine_01_JNT" | "L_leg_JNT" | "R_leg_JNT" => "C_pelvis_JNT",
            "C_spine_02_JNT" => "C_spine_01_JNT",
            "C_spine_04_JNT" => "C_spine_02_JNT",
            "C_neck_01_JNT" | "L_clavicle_JNT" | "R_clavicle_JNT" => "C_spine_04_JNT",
            "C_neck_02_JNT" => "C_neck_01_JNT",
            "C_head_JNT" => "C_neck_02_JNT",
            "L_arm_JNT" => "L_clavicle_JNT", "L_elbow_JNT" => "L_arm_JNT", "L_wrist_JNT" => "L_elbow_JNT",
            "R_arm_JNT" => "R_clavicle_JNT", "R_elbow_JNT" => "R_arm_JNT", "R_wrist_JNT" => "R_elbow_JNT",
            "L_knee_JNT" => "L_leg_JNT", "L_foot_JNT" => "L_knee_JNT", "L_toe_JNT" => "L_foot_JNT",
            "R_knee_JNT" => "R_leg_JNT", "R_foot_JNT" => "R_knee_JNT", "R_toe_JNT" => "R_foot_JNT",
            _ => return None,
        })
    };
    for m in RIN_TO_BIP01.iter() {
        let j = &rest.joints[source::JOINTS.iter().position(|n| *n == m.source).unwrap()];
        let parent = src_parent(m.source).and_then(|p| RIN_TO_BIP01.iter().position(|x| x.source == p)).map(|k| k + 2).unwrap_or(1);
        names.push(m.target.to_string());
        parents.push(Some(parent));
        world.push((j.pos, j.rot));
    }
    let rest = (0..names.len()).map(|i| match parents[i] {
        Some(p) => (world[p].1.inverse() * (world[i].0 - world[p].0), world[p].1.inverse() * world[i].1),
        None => world[i],
    }).collect();
    TargetSkeleton { names, parents, rest, bind: None }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("O3DE checkout or MotionMatching assets folder"));
    let styles = PathBuf::from(std::env::args().nth(2).expect("100STYLE folder"));
    let assets = source::assets_dir(&dir).expect("no Animations folder");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let skel = stand_in(&rest);
    let t0 = std::time::Instant::now();
    let db = Database::load_with(&assets, Some(&styles), &skel, Default::default()).unwrap();
    println!("{} clips, {} standing frames, {} crouched, {:.2} s, scale {:.3}", db.clips.len(), db.frames.len(), db.crouch_frames.len(), t0.elapsed().as_secs_f32(), db.scale);
    if let Some(rig) = &db.legs {
        let ([lf, rf], hips) = rig.feet_and_hips();
        for c in db.clips.iter().filter(|c| c.name.starts_with("Crouched_FW") || c.name == "Walk1") {
            let mut worst = 0.0f32;
            let mut dropped = 0.0f32;
            for p in c.pose.iter().step_by(7) {
                let before = rig.world(p);
                let mut q = p.clone();
                rig.lower_hips(&mut q, 0.2 * rig.hips_height);
                let after = rig.world(&q);
                worst = worst.max((after[lf].0 - before[lf].0).length()).max((after[rf].0 - before[rf].0).length());
                dropped = dropped.max(before[hips].0.z - after[hips].0.z);
            }
            println!("IK {}: hips dropped {dropped:.1} of {:.1}, feet moved at most {worst:.2}", c.name, rig.hips_height);
        }
    }
    if let Some(rig) = &db.legs {
        let ([lf, rf], hips) = rig.feet_and_hips();
        if let Some(c) = db.clips.iter().find(|c| c.name == "Run1") {
            let (mut spread0, mut spread1, mut worst) = (0.0f32, 0.0f32, 0.0f32);
            for p in c.pose.iter().step_by(5) {
                let w0 = rig.world(p);
                let mut q = p.clone();
                rig.warp_stride(&mut q, Vec3::Y, 1.25);
                let w1 = rig.world(&q);
                spread0 = spread0.max((w0[lf].0.y - w0[rf].0.y).abs());
                spread1 = spread1.max((w1[lf].0.y - w1[rf].0.y).abs());
                for f in [lf, rf] {
                    let want = w0[f].0 + Vec3::Y * (w0[f].0 - w0[hips].0).y * 0.25;
                    worst = worst.max((w1[f].0 - want).length());
                }
            }
            println!("stride Run1: widest spread {spread0:.1} -> {spread1:.1} (x{:.2}), worst miss {worst:.1}", spread1 / spread0);
        }
    }
    for c in &db.clips {
        // The root's mean move in its own frame, and the pelvis height, over the clip.
        let n = c.len.saturating_sub(1).max(1);
        let mut local = glam::Vec2::ZERO;
        let mut turn = 0.0f32;
        for i in 0..n {
            let (d, t) = c.root_delta(i as f32 / 30.0, (i + 1) as f32 / 30.0);
            local += d;
            turn += t.abs();
        }
        let secs = n as f32 / 30.0;
        let hips: f32 = c.pose.iter().map(|p| p[1].0.z).sum::<f32>() / c.pose.len() as f32;
        println!("{:>22} {:?} {:5.1} s: right {:6.1} fwd {:6.1} units/s, turn {:5.0}°/s, pelvis z {:5.1}", c.name, c.stance, c.duration, local.x / secs, local.y / secs, turn.to_degrees() / secs, hips);
    }
}
