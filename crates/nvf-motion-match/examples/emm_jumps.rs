//! EMM's jump takes: each flight (both feet up), its approach speed and duration.
use nvf_motion_match::{bvh, source};
use std::path::PathBuf;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    for f in &a[2..] {
        let (c, _) = bvh::load_clip(&PathBuf::from(f), rin, None, false).unwrap();
        let low: Vec<f32> = c.samples.iter().map(|s| s[19].pos.z.min(s[23].pos.z)).collect();
        let n = low.len();
        let speed = |i: usize| { let j = (i + 1).min(n - 1); (c.samples[j][0].pos - c.samples[i][0].pos).truncate().length() * 30.0 };
        let mut i = 0;
        while i < n {
            if low[i] > 12.0 {
                let a0 = i;
                while i < n && low[i] > 12.0 { i += 1; }
                let dur = (i - a0) as f32 / 30.0;
                if dur >= 0.15 {
                    let before: f32 = (a0.saturating_sub(9)..a0).map(speed).sum::<f32>() / 9.0;
                    let after: f32 = (i..(i + 9).min(n)).map(speed).sum::<f32>() / 9.0;
                    let peak = c.samples[a0..i].iter().map(|s| s[1].pos.z).fold(0.0, f32::max);
                    println!("{} {:6.2}s..{:6.2}s air {:.2}s in {:4.0} out {:4.0} cm/s, hips peak {:.0}", c.name, a0 as f32 / 30.0, i as f32 / 30.0, dur, before, after, peak);
                }
            }
            i += 1;
        }
    }
}
