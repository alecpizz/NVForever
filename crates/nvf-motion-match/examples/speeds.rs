//! Each 100STYLE style's forward run: speed percentiles (Rin's scale, cm/s), fastest first.
use nvf_motion_match::{bvh, source};
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    let dir = PathBuf::from(&a[2]);
    let cuts = bvh::frame_cuts(&std::fs::read_to_string(dir.join("Frame_Cuts.csv")).unwrap());
    let mut rows = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let style = e.file_name().to_string_lossy().into_owned();
        let p = e.path().join(format!("{style}_FR.bvh"));
        if !p.exists() {
            continue;
        }
        let key = format!("{style}_FR").to_ascii_lowercase();
        let Ok((c, _)) = bvh::load_clip(&p, rin, cuts.get(&key).copied(), false) else { continue };
        let mut v: Vec<f32> = c.samples.windows(2).map(|w| (w[1][0].pos - w[0][0].pos).truncate().length() * 30.0).collect();
        v.sort_by(f32::total_cmp);
        let q = |f: f32| v[((v.len() - 1) as f32 * f) as usize];
        let fast = v.iter().filter(|&&x| x > 350.0).count() as f32 / 30.0;
        rows.push((q(0.9), style, q(0.5), q(0.99), fast));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (p90, s, p50, p99, fast) in rows.iter().take(25) {
        println!("{s:>18}: median {p50:4.0}, p90 {p90:4.0}, p99 {p99:4.0} cm/s; {fast:4.1} s over 350");
    }
}
