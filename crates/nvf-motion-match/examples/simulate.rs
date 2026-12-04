//! Build the database from O3DE's assets and drive a character through a scripted run:
//! `cargo run --release -p nvf-motion-match --example simulate -- <o3de checkout or assets>`.
use glam::{Quat, Vec2, Vec3};
use nvf_motion_match::retarget::{TargetSkeleton, RIN_TO_BIP01};
use nvf_motion_match::{source, Database, Goal, Instance};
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
    let assets = source::assets_dir(&dir).expect("no Animations folder");
    let t0 = std::time::Instant::now();
    let clips = source::load_clips(&assets, &nvf_motion_match::CONTROLLABLE_CLIPS).unwrap();
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    println!("loaded {} clips in {:.2} s", clips.len(), t0.elapsed().as_secs_f32());
    let skel = stand_in(&rest);
    let r = nvf_motion_match::retarget::Retarget::new(&skel, &rest, &RIN_TO_BIP01).unwrap();
    // Identity check: a sample's pose rebuilt through the stand-in matches the source.
    let pose = r.pose(&clips[0].samples[100]);
    let rest_pose = r.pose(&rest.joints);
    let max_rest_err = r.out.iter().enumerate().map(|(k, &i)| rest_pose[k].1.angle_between(skel.rest[i].1)).fold(0.0f32, f32::max);
    println!("retarget: scale {:.3}, {} bones, rest pose error {:.4} rad, sample pelvis at {:?}", r.scale, r.out.len(), max_rest_err, pose[1].0);
    let t1 = std::time::Instant::now();
    let db = Database::build(&clips, &r, Default::default());
    let (leaves, avg) = db.kd.stats();
    println!("database: {} rows, {} frames ({:.1} min) in {:.2} s; kd-tree {} leaves, {} frames each", db.features.len() / 59, db.frames.len(), db.seconds() / 60.0, t1.elapsed().as_secs_f32(), leaves, avg);
    for c in &db.clips {
        let (p0, _) = c.root[0];
        let (p1, _) = c.root[c.len - 1];
        println!("  {:20} {:6.1} s  travels {:7.0} cm", c.name, c.duration, (p1 - p0).length());
    }
    // A scripted run: stand, walk north, turn east, run east, stop. Speeds in cm/s.
    let mut mm = Instance::new();
    mm.brute_force = std::env::var_os("MM_BRUTE").is_some();
    let (mut pos, mut heading) = (Vec2::ZERO, 0.0f32);
    mm.reset(pos, heading);
    let dt = 1.0 / 60.0;
    let mut last_clip = String::new();
    let mut moved_since = (pos, 0.0f32);
    for f in 0..(16.0 / dt) as usize {
        let t = f as f32 * dt;
        let (dir, speed) = match t {
            t if t < 2.0 => (Vec2::Y, 0.0),
            t if t < 6.0 => (Vec2::Y, 150.0),
            t if t < 11.0 => (Vec2::X, 450.0),
            _ => (Vec2::X, 0.0),
        };
        // The target ahead: the gem's path covers the distance over the time range.
        let target = pos + dir * speed * 1.2 * 1.2;
        let s = mm.update(&db, dt, pos, heading, Goal { target, face: None, dead_zone: 20.0, future: None, force_search: false, stance: Default::default() });
        pos += s.moved;
        heading = nvf_motion_match::wrap(heading + s.turn);
        let name = mm.clip_name(&db).to_string();
        if s.switched && name != last_clip {
            last_clip = name.clone();
        }
        if f % 30 == 0 {
            let v = (pos - moved_since.0).length() / (t - moved_since.1).max(1e-3);
            moved_since = (pos, t);
            println!("t={t:5.2} pos=({:7.0},{:7.0}) heading={:6.1}° speed={:4.0} cm/s clip={:18} at {:5.1}s cost={:.2} weighed={}", pos.x, pos.y, heading.to_degrees(), v, name, mm.cur.time, mm.last_cost, mm.last_weighed);
        }
    }
    println!("switches: {}", mm.switches);
}
