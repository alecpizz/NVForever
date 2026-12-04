//! Quaternius's loops read: speed, hips, the rest pose's sides.
use nvf_motion_match::{source, ual};
use std::path::PathBuf;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    let (clips, r) = ual::load(&PathBuf::from(&a[2]), &["Sprint_Loop", "Jog_Fwd_Loop", "Walk_Loop"], rin, 4, true).unwrap();
    println!("rest: L foot {:?} R foot {:?} head {:?} L hand {:?}", r.joints[19].pos, r.joints[23].pos, r.joints[8].pos, r.joints[12].pos);
    for (c, v) in &clips {
        let hips: Vec<f32> = c.samples.iter().map(|s| s[1].pos.z / rin).collect();
        let lean: Vec<f32> = c.samples.iter().map(|s| (s[8].pos.y - s[1].pos.y) - (r.joints[8].pos.y - r.joints[1].pos.y)).collect();
        let n = c.samples.len() / 4;
        for f in [19usize, 23] {
            let ys: Vec<(f32, f32)> = c.samples[..n].iter().zip(c.samples[..n].iter().map(|s| s[1].pos.y)).map(|(s, h)| (s[f].pos.y - h, s[f].pos.z)).collect();
            let line: Vec<String> = ys.iter().map(|(y, z)| format!("{y:.0}/{z:.0}")).collect();
            println!("  foot {f}: {}", line.join(" "));
        }
        println!("{}: {:.0} cm/s, {} frames; hips {:.2}..{:.2}; head ahead of hips by {:.0} cm on average", c.name, v, c.samples.len(), hips.iter().cloned().fold(9.0, f32::min), hips.iter().cloned().fold(0.0, f32::max), lean.iter().sum::<f32>() / lean.len() as f32);
    }
}
