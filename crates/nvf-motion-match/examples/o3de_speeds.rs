//! O3DE's clips: root speed percentiles (cm/s) and seconds above a sprint's speed.
use nvf_motion_match::source;
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let assets = source::assets_dir(&PathBuf::from(&a[1])).expect("assets");
    let clips = source::load_clips(&assets, &nvf_motion_match::CONTROLLABLE_CLIPS).unwrap();
    for c in &clips {
        let mut v: Vec<f32> = c.samples.windows(2).map(|w| (w[1][0].pos - w[0][0].pos).truncate().length() * 30.0).collect();
        let spans: Vec<(usize, f32)> = v.iter().enumerate().filter(|(_, &x)| x > 500.0).map(|(i, &x)| (i, x)).collect();
        v.sort_by(f32::total_cmp);
        let q = |f: f32| v[((v.len() - 1) as f32 * f) as usize];
        let over = spans.len() as f32 / 30.0;
        let first = spans.first().map(|s| s.0 as f32 / 30.0).unwrap_or(-1.0);
        let last = spans.last().map(|s| s.0 as f32 / 30.0).unwrap_or(-1.0);
        println!("{:>20}: median {:4.0}, p90 {:4.0}, p99 {:4.0}, max {:4.0} cm/s; {over:5.1} s over 500 (from {first:.0} s to {last:.0} s); discard {:?}", c.name, q(0.5), q(0.9), q(0.99), v[v.len() - 1], c.discard);
    }
}
