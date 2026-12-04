//! Quaternius's jump clips: per frame, hips and lower foot height (cm, Rin's scale).
use nvf_motion_match::{source, ual};
use std::path::PathBuf;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    let (clips, _) = ual::load(&PathBuf::from(&a[2]), &["Jump_Start", "Jump_Loop", "Jump_Land"], rin, 1, false).unwrap();
    for (c, _) in &clips {
        let l: Vec<String> = c.samples.iter().map(|s| format!("{:.0}/{:.0}", s[1].pos.z, s[19].pos.z.min(s[23].pos.z))).collect();
        println!("{} ({} frames): {}", c.name, c.samples.len(), l.join(" "));
    }
}
