//! The source motion capture: O3DE's sample clips (FBX, Y up, centimetres, the actor
//! facing +Z), read with ufbx and turned into the game's frame (Z up, +Y forward).

use glam::{Mat3, Quat, Vec3};
use std::path::{Path, PathBuf};

/// The source joints read, by name (O3DE's Rin rig); a joint's parent is the nearest
/// listed ancestor. `root` is the motion extraction joint, on the ground.
pub const JOINTS: [&str; 25] = [
    "root",
    "C_pelvis_JNT",
    "C_spine_01_JNT",
    "C_spine_02_JNT",
    "C_spine_03_JNT",
    "C_spine_04_JNT",
    "C_neck_01_JNT",
    "C_neck_02_JNT",
    "C_head_JNT",
    "L_clavicle_JNT",
    "L_arm_JNT",
    "L_elbow_JNT",
    "L_wrist_JNT",
    "R_clavicle_JNT",
    "R_arm_JNT",
    "R_elbow_JNT",
    "R_wrist_JNT",
    "L_leg_JNT",
    "L_knee_JNT",
    "L_foot_JNT",
    "L_toe_JNT",
    "R_leg_JNT",
    "R_knee_JNT",
    "R_foot_JNT",
    "R_toe_JNT",
];

/// Indices into [`JOINTS`] the features use.
pub const ROOT: usize = 0;
pub const PELVIS: usize = 1;
pub const L_FOOT: usize = 19;
pub const R_FOOT: usize = 23;

/// A joint's world transform, the game's frame, source units (centimetres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joint {
    pub pos: Vec3,
    pub rot: Quat,
}

/// One clip sampled at [`crate::SAMPLE_RATE`].
#[derive(Debug, Clone)]
pub struct SourceClip {
    pub name: String,
    /// `samples[i][j]`: joint `j` ([`JOINTS`]) at `i / SAMPLE_RATE` seconds.
    pub samples: Vec<Vec<Joint>>,
    /// Time ranges whose frames are never matched (the asset's `DiscardFrameEventData`).
    pub discard: Vec<(f32, f32)>,
}

impl SourceClip {
    pub fn duration(&self) -> f32 {
        (self.samples.len().saturating_sub(1)) as f32 / crate::SAMPLE_RATE
    }
}

/// The source rig's rest pose (the file's node transforms), the game's frame.
#[derive(Debug, Clone)]
pub struct SourceRest {
    pub joints: Vec<Joint>,
}

/// FBX (x right of a character facing +z, y up, z forward) to the game's (x right, y
/// forward, z up): a proper rotation, x → −x for the left-handedness of "facing +z".
fn axes() -> Mat3 {
    Mat3::from_cols(Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0))
}

pub fn to_game_vec(v: Vec3) -> Vec3 {
    axes() * v
}

pub fn to_game_quat(q: Quat) -> Quat {
    let c = Quat::from_mat3(&axes());
    (c * q * c.inverse()).normalize()
}

pub(crate) fn joint_of(m: glam::Affine3A) -> Joint {
    let (_, r, t) = m.to_scale_rotation_translation();
    Joint { pos: to_game_vec(t), rot: to_game_quat(r) }
}

pub(crate) fn affine(t: &ufbx::Transform) -> glam::Affine3A {
    glam::Affine3A::from_scale_rotation_translation(
        Vec3::new(t.scale.x as f32, t.scale.y as f32, t.scale.z as f32),
        Quat::from_xyzw(t.rotation.x as f32, t.rotation.y as f32, t.rotation.z as f32, t.rotation.w as f32).normalize(),
        Vec3::new(t.translation.x as f32, t.translation.y as f32, t.translation.z as f32),
    )
}

pub(crate) fn find<'a>(scene: &'a ufbx::Scene, name: &str) -> Option<&'a ufbx::Node> {
    scene.nodes.iter().find(|n| n.element.name.as_ref() == name).map(|n| &**n)
}

/// Each joint's chain of nodes from the scene root down to it (indices into
/// `scene.nodes`).
fn chains(scene: &ufbx::Scene) -> Result<Vec<Vec<usize>>, String> {
    JOINTS
        .iter()
        .map(|name| {
            let node = find(scene, name).ok_or_else(|| format!("joint {name} missing"))?;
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

/// Read one clip: every joint at every 1/30 s of its first animation stack.
pub fn load_clip(fbx: &Path, discard: Vec<(f32, f32)>) -> Result<SourceClip, String> {
    let scene = ufbx::load_file(&fbx.to_string_lossy(), ufbx::LoadOpts::default()).map_err(|e| format!("{}: {:?}", fbx.display(), e.description))?;
    let stack = scene.anim_stacks.first().ok_or_else(|| format!("{}: no animation", fbx.display()))?;
    let anim = &stack.anim;
    let chains = chains(&scene)?;
    let mut used: Vec<usize> = chains.iter().flatten().copied().collect();
    used.sort_unstable();
    used.dedup();
    let (begin, end) = (stack.time_begin, stack.time_end);
    let n = ((end - begin) * crate::SAMPLE_RATE as f64).floor() as usize + 1;
    let mut samples = Vec::with_capacity(n);
    let mut local = vec![glam::Affine3A::IDENTITY; scene.nodes.len()];
    for i in 0..n {
        let t = begin + i as f64 / crate::SAMPLE_RATE as f64;
        for &k in &used {
            local[k] = affine(&ufbx::evaluate_transform(anim, &scene.nodes[k], t));
        }
        samples.push(chains.iter().map(|c| joint_of(c.iter().fold(glam::Affine3A::IDENTITY, |m, &k| m * local[k]))).collect());
    }
    let name = fbx.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(SourceClip { name, samples, discard })
}

/// The rest pose from a file's node transforms (O3DE's Rin stands in a T-pose).
pub fn load_rest(fbx: &Path) -> Result<SourceRest, String> {
    let scene = ufbx::load_file(&fbx.to_string_lossy(), ufbx::LoadOpts::default()).map_err(|e| format!("{}: {:?}", fbx.display(), e.description))?;
    let chains = chains(&scene)?;
    let joints = chains.iter().map(|c| joint_of(c.iter().fold(glam::Affine3A::IDENTITY, |m, &k| m * affine(&scene.nodes[k].local_transform)))).collect();
    Ok(SourceRest { joints })
}

/// The discard ranges in a clip's `.fbx.assetinfo` (the gem's `DiscardFrameEventData`
/// events): none when the file is missing or has none.
pub fn discard_ranges(assetinfo: &str) -> Vec<(f32, f32)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(assetinfo) else { return Vec::new() };
    let mut out = Vec::new();
    fn walk(v: &serde_json::Value, out: &mut Vec<(f32, f32)>) {
        match v {
            serde_json::Value::Object(m) => {
                let discards = m.get("eventDatas").and_then(|d| d.as_array()).is_some_and(|d| d.iter().any(|e| e.get("$type").and_then(|t| t.as_str()) == Some("DiscardFrameEventData")));
                if discards {
                    if let (Some(a), Some(b)) = (m.get("startTime").and_then(|x| x.as_f64()), m.get("endTime").and_then(|x| x.as_f64())) {
                        out.push((a as f32, b as f32));
                    }
                }
                m.values().for_each(|x| walk(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    walk(&v, &mut out);
    out
}

/// Where the gem's assets are in a folder: the folder itself holding `Animations/`, or
/// an O3DE checkout (`Gems/MotionMatching/Assets`).
pub fn assets_dir(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("Gems/MotionMatching/Assets"), dir.join("o3de/Gems/MotionMatching/Assets")].into_iter().find(|d| d.join("Animations").is_dir())
}

/// The file in `dir` named `name` case-insensitively (the gem's assetinfo files are
/// lower case, its FBX files capitalised).
fn file_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let want = name.to_ascii_lowercase();
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().to_ascii_lowercase() == want))
}

/// Load the named clips from the assets folder, in parallel.
pub fn load_clips(assets: &Path, names: &[&str]) -> Result<Vec<SourceClip>, String> {
    use rayon::prelude::*;
    let anims = assets.join("Animations");
    names
        .par_iter()
        .map(|name| {
            let fbx = file_ci(&anims, &format!("{name}.fbx")).ok_or_else(|| format!("{name}.fbx missing from {}", anims.display()))?;
            let discard = file_ci(&anims, &format!("{name}.fbx.assetinfo")).and_then(|p| std::fs::read_to_string(p).ok()).map(|s| discard_ranges(&s)).unwrap_or_default();
            load_clip(&fbx, discard)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_turn_fbx_into_game_frame() {
        // Up, forward and the character's left.
        assert_eq!(to_game_vec(Vec3::Y), Vec3::Z);
        assert_eq!(to_game_vec(Vec3::Z), Vec3::Y);
        assert_eq!(to_game_vec(Vec3::X), -Vec3::X);
        // A rotation turns the same way in both frames.
        let q = Quat::from_rotation_y(0.7); // FBX: about up
        let g = to_game_quat(q);
        let v = Vec3::new(0.3, 0.2, 1.0);
        assert!((g * to_game_vec(v) - to_game_vec(q * v)).length() < 1e-5);
    }

    #[test]
    fn discard_ranges_from_assetinfo() {
        let s = r#"{"values":[{"rules":{"rules":[{"data":{"motionEventTable":{"tracks":[{"events":[
            {"eventDatas":[{"$type":"DiscardFrameEventData"}],"startTime":1.5,"endTime":2.0},
            {"eventDatas":[{"$type":"Other"}],"startTime":3.0,"endTime":4.0}]}]}}}]}}]}"#;
        assert_eq!(discard_ranges(s), vec![(1.5, 2.0)]);
    }
}
