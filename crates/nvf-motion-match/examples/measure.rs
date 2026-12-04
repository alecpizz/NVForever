//! Each 100STYLE take's hips height (Rin's scale) and travel: `measure <assets> <100STYLE> <Style>...`.
use nvf_motion_match::{bvh, source};
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    let dir = PathBuf::from(&a[2]);
    let cuts = bvh::frame_cuts(&std::fs::read_to_string(dir.join("Frame_Cuts.csv")).unwrap());
    println!("Rin hips {rin:.1}");
    for style in &a[3..] {
        for m in ["FW", "FR", "SW", "BW", "ID", "TR1"] {
            let p = dir.join(style).join(format!("{style}_{m}.bvh"));
            let key = format!("{style}_{m}").to_ascii_lowercase();
            let Ok((c, _)) = bvh::load_clip(&p, rin, cuts.get(&key).copied(), style == "Swat") else { continue };
            let n = c.samples.len() as f32;
            let hips = c.samples.iter().map(|s| s[source::PELVIS].pos.z).sum::<f32>() / n;
            let lo = c.samples.iter().map(|s| s[source::PELVIS].pos.z).fold(f32::MAX, f32::min);
            let d = (c.samples.last().unwrap()[0].pos - c.samples[0][0].pos).truncate().length();
            let path: f32 = c.samples.windows(2).map(|w| (w[1][0].pos - w[0][0].pos).truncate().length()).sum();
            println!("{style:>15}_{m:<3} {:5.1} s hips mean {hips:5.1} ({:3.0}%) min {lo:5.1}, path {:5.0} cm/s, net {d:5.0}", c.duration(), hips / rin * 100.0, path / c.duration());
        }
    }
}
