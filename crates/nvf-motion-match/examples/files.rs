//! BVH takes measured on Rin's scale: `files <assets> <file.bvh>...`; hips height share and
//! root speed (in the root's frame: forward, sideways).
use nvf_motion_match::{bvh, source};
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let rest = source::load_rest(&assets.join("Animations/Acceleration1.fbx")).unwrap();
    let rin = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
    for f in &a[2..] {
        let p = PathBuf::from(f);
        let (c, _) = match bvh::load_clip(&p, rin, None, false) {
            Ok(x) => x,
            Err(e) => {
                println!("{f}: {e}");
                continue;
            }
        };
        let mut hips: Vec<f32> = c.samples.iter().map(|s| s[source::PELVIS].pos.z / rin).collect();
        hips.sort_by(f32::total_cmp);
        let q = |v: &Vec<f32>, x: f32| v[((v.len() - 1) as f32 * x) as usize];
        let mut sp: Vec<f32> = c.samples.windows(2).map(|w| (w[1][0].pos - w[0][0].pos).truncate().length() * 30.0).collect();
        sp.sort_by(f32::total_cmp);
        let mut side = 0.0f32;
        let mut fwd = 0.0f32;
        for w in c.samples.windows(2) {
            let d = (w[1][0].pos - w[0][0].pos).truncate();
            let h = nvf_motion_match::heading_of(glam::Vec2::new((w[0][0].rot * glam::Vec3::Y).x, (w[0][0].rot * glam::Vec3::Y).y));
            let l = nvf_motion_match::to_local(glam::Vec2::ZERO, h, d);
            side += l.x.abs();
            fwd += l.y;
        }
        let name = p.file_stem().unwrap().to_string_lossy();
        println!("{name:>32} {:5.0} s  hips p5 {:.2} p50 {:.2} p95 {:.2}  speed p50 {:4.0} p95 {:4.0}  |side| {:4.0} fwd {:4.0} cm/s", c.duration(), q(&hips, 0.05), q(&hips, 0.5), q(&hips, 0.95), q(&sp, 0.5), q(&sp, 0.95), side / c.duration(), fwd / c.duration());
    }
}
