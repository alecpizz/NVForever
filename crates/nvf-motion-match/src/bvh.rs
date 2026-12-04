//! BVH motion capture (the 100STYLE dataset, Ian Mason, CC BY 4.0: "The 100STYLE Dataset
//! - Ian Mason"), read into the same joints as O3DE's Rin ([`crate::source::JOINTS`]) so
//! one bone map serves both.
//!
//! BVH has no motion extraction joint: the root is made from the hips, on the ground and
//! smoothed, facing the way the hips face [engineering choice, as is usual for BVH
//! motion matching]. The axes are worked out from the rest pose (up is +Y in BVH; the
//! character's right from the hips), and the clip is scaled so its hips stand as high as
//! Rin's, so every clip shares one scale.

use crate::source::{Joint, SourceClip, SourceRest, JOINTS};
use glam::{Mat3, Quat, Vec2, Vec3};
use std::path::Path;

struct Node {
    name: String,
    parent: Option<usize>,
    offset: Vec3,
    /// Channel kinds in order: 0-2 position x y z, 3-5 rotation x y z.
    channels: Vec<u8>,
}

pub struct Bvh {
    nodes: Vec<Node>,
    frame_time: f32,
    /// Channel values, a row a frame.
    values: Vec<Vec<f32>>,
}

pub fn parse(text: &str) -> Result<Bvh, String> {
    let mut t = text.split_whitespace().peekable();
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut pending: Option<(String, bool)> = None;
    let num = |s: Option<&str>| -> Result<f32, String> { s.ok_or("unexpected end")?.parse::<f32>().map_err(|e| e.to_string()) };
    loop {
        let Some(w) = t.next() else { return Err("no MOTION".into()) };
        match w {
            "HIERARCHY" => {}
            "ROOT" | "JOINT" => pending = Some((t.next().ok_or("joint name")?.to_string(), true)),
            "End" => {
                t.next();
                pending = Some((String::new(), false));
            }
            "{" => {
                let parent = stack.iter().rev().find_map(|p| *p);
                match pending.take() {
                    Some((name, true)) => {
                        nodes.push(Node { name, parent, offset: Vec3::ZERO, channels: Vec::new() });
                        stack.push(Some(nodes.len() - 1));
                    }
                    _ => stack.push(None),
                }
            }
            "}" => {
                stack.pop();
            }
            "OFFSET" => {
                let v = Vec3::new(num(t.next())?, num(t.next())?, num(t.next())?);
                if let Some(Some(i)) = stack.last() {
                    nodes[*i].offset = v;
                }
            }
            "CHANNELS" => {
                let n: usize = t.next().ok_or("channel count")?.parse().map_err(|_| "channel count")?;
                let mut ch = Vec::with_capacity(n);
                for _ in 0..n {
                    let c = t.next().ok_or("channel")?.to_ascii_lowercase();
                    ch.push(match c.as_str() {
                        "xposition" => 0,
                        "yposition" => 1,
                        "zposition" => 2,
                        "xrotation" => 3,
                        "yrotation" => 4,
                        "zrotation" => 5,
                        _ => return Err(format!("channel {c}")),
                    });
                }
                if let Some(Some(i)) = stack.last() {
                    nodes[*i].channels = ch;
                }
            }
            "MOTION" => break,
            _ => {}
        }
    }
    let mut frames = 0usize;
    let mut frame_time = 1.0 / 60.0;
    while let Some(&w) = t.peek() {
        if w == "Frames:" {
            t.next();
            frames = t.next().ok_or("frames")?.parse().map_err(|_| "frames")?;
        } else if w == "Frame" {
            t.next();
            t.next();
            frame_time = num(t.next())?;
            break;
        } else {
            t.next();
        }
    }
    let per: usize = nodes.iter().map(|n| n.channels.len()).sum();
    let mut values = Vec::with_capacity(frames);
    for _ in 0..frames {
        let mut row = Vec::with_capacity(per);
        for _ in 0..per {
            match t.next() {
                Some(s) => row.push(s.parse::<f32>().map_err(|e| e.to_string())?),
                None => break,
            }
        }
        if row.len() < per {
            break;
        }
        values.push(row);
    }
    Ok(Bvh { nodes, frame_time, values })
}

impl Bvh {
    fn index(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name.eq_ignore_ascii_case(name))
    }

    /// World transforms (BVH frame) of every node at a frame; `None` for the rest pose.
    fn world(&self, frame: Option<usize>) -> Vec<(Vec3, Quat)> {
        let mut out: Vec<(Vec3, Quat)> = Vec::with_capacity(self.nodes.len());
        let mut k = 0;
        for n in &self.nodes {
            let mut pos = n.offset;
            let mut rot = Quat::IDENTITY;
            for &c in &n.channels {
                let v = frame.map_or(0.0, |f| self.values[f][k]);
                k += 1;
                match c {
                    0 => pos.x = v,
                    1 => pos.y = v,
                    2 => pos.z = v,
                    3 => rot *= Quat::from_rotation_x(v.to_radians()),
                    4 => rot *= Quat::from_rotation_y(v.to_radians()),
                    _ => rot *= Quat::from_rotation_z(v.to_radians()),
                }
            }
            // A root's position channels are absolute; a joint without them keeps its offset.
            out.push(match n.parent {
                Some(p) => {
                    let (pp, pr) = out[p];
                    (pp + pr * pos, (pr * rot).normalize())
                }
                None => (pos, rot),
            });
        }
        out
    }
}

/// 100STYLE's joints for each of Rin's ([`JOINTS`]); `root` is made, not read.
const NAMES: [&str; 25] = [
    "",
    "Hips",
    "Chest",
    "Chest2",
    "Chest3",
    "Chest4",
    "Neck",
    "Neck",
    "Head",
    "LeftCollar",
    "LeftShoulder",
    "LeftElbow",
    "LeftWrist",
    "RightCollar",
    "RightShoulder",
    "RightElbow",
    "RightWrist",
    "LeftHip",
    "LeftKnee",
    "LeftAnkle",
    "LeftToe",
    "RightHip",
    "RightKnee",
    "RightAnkle",
    "RightToe",
];

/// How a BVH file turns into Rin's joints: the axes, the scale onto Rin's height, and the
/// hips' forward in their own frame.
struct Frame {
    axes: Mat3,
    q: Quat,
    scale: f32,
    hips_forward: Vec3,
    chest_forward: Vec3,
    idx: Vec<usize>,
}

impl Frame {
    fn of(b: &Bvh, rin_hips: f32) -> Result<Frame, String> {
        let idx = NAMES.iter().enumerate().map(|(i, n)| if i == 0 { b.index("Hips") } else { b.index(n) }.ok_or_else(|| format!("joint {n} missing"))).collect::<Result<Vec<_>, _>>()?;
        let rest = b.world(None);
        let up = Vec3::Y;
        let right = rest[idx[21]].0 - rest[idx[17]].0;
        let right = (right - up * right.dot(up)).normalize_or_zero();
        if right == Vec3::ZERO {
            return Err("no hips width in the rest pose".into());
        }
        let forward = up.cross(right);
        // Rows: the game's x (right), y (forward), z (up) in BVH coordinates.
        let axes = Mat3::from_cols(right, forward, up).transpose();
        if axes.determinant() < 0.0 {
            return Err("left-handed BVH axes".into());
        }
        let q = Quat::from_mat3(&axes);
        let feet = rest[idx[19]].0.y.min(rest[idx[23]].0.y);
        let hips = rest[idx[1]].0.y - feet;
        if hips <= 0.0 {
            return Err("hips below the feet in the rest pose".into());
        }
        let scale = rin_hips / hips;
        let hips_forward = rest[idx[1]].1.inverse() * forward;
        let chest_forward = rest[idx[8]].1.inverse() * forward;
        Ok(Frame { axes, q, scale, hips_forward, chest_forward, idx })
    }

    fn joint(&self, w: (Vec3, Quat), floor: f32) -> Joint {
        let p = self.axes * w.0 * self.scale;
        Joint { pos: Vec3::new(p.x, p.y, p.z - floor), rot: (self.q * w.1 * self.q.inverse()).normalize() }
    }
}

fn smooth(v: &[f32], sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as isize;
    let w: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    (0..v.len() as isize)
        .map(|i| {
            let (mut s, mut n) = (0.0, 0.0);
            for (k, wk) in (-r..=r).zip(&w) {
                let j = (i + k).clamp(0, v.len() as isize - 1) as usize;
                s += v[j] * wk;
                n += wk;
            }
            s / n
        })
        .collect()
}

/// Read a BVH clip into Rin's joints at [`crate::SAMPLE_RATE`]: the file's frames
/// `cut` (start and stop, the dataset's Frame_Cuts.csv), else all but `TRIM` seconds at
/// each end (the T-poses and the walk to the mark). `rin_hips`: Rin's hips' height.
/// `chest`: the root faces where the chest does, not the hips (a rifle held: the hips
/// turn aside, the chest faces the aim).
pub fn load_clip(path: &Path, rin_hips: f32, cut: Option<(usize, usize)>, chest: bool) -> Result<(SourceClip, SourceRest), String> {
    let trim = TRIM;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let b = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let f = Frame::of(&b, rin_hips).map_err(|e| format!("{}: {e}", path.display()))?;
    let rest_w = b.world(None);
    let floor = (f.axes * rest_w[f.idx[19]].0 * f.scale).z.min((f.axes * rest_w[f.idx[23]].0 * f.scale).z);
    let mut rest: Vec<Joint> = f.idx.iter().map(|&i| f.joint(rest_w[i], floor)).collect();
    rest[0] = Joint { pos: Vec3::new(rest[1].pos.x, rest[1].pos.y, 0.0), rot: Quat::IDENTITY };
    // Frames at 30 a second, trimmed.
    let step = (1.0 / crate::SAMPLE_RATE / b.frame_time.max(1e-4)).round().max(1.0) as usize;
    let (first, last) = match cut {
        Some((a, z)) => (a.min(b.values.len()), z.min(b.values.len())),
        None => ((trim.0 / b.frame_time) as usize, b.values.len().saturating_sub((trim.1 / b.frame_time) as usize)),
    };
    let picked: Vec<usize> = (first..last).step_by(step).collect();
    if picked.len() < 2 * crate::SAMPLE_RATE as usize {
        return Err(format!("{}: too short", path.display()));
    }
    let mut samples: Vec<Vec<Joint>> = picked.iter().map(|&k| {
        let w = b.world(Some(k));
        f.idx.iter().map(|&i| f.joint(w[i], 0.0)).collect()
    }).collect();
    // The take's floor at the ankles' height, as the rest pose's (`floor`): the lower
    // ankle's height, low in its range (a foot on the ground), not its very least.
    let mut low: Vec<f32> = samples.iter().map(|s| s[19].pos.z.min(s[23].pos.z)).collect();
    low.sort_by(f32::total_cmp);
    let ground = low[low.len() / 20];
    for s in &mut samples {
        for j in s.iter_mut() {
            j.pos.z -= ground;
        }
    }
    // The root: the hips on the ground and the way they face, smoothed (0.2 s).
    let sigma = 0.2 * crate::SAMPLE_RATE;
    let xs: Vec<f32> = samples.iter().map(|s| s[1].pos.x).collect();
    let ys: Vec<f32> = samples.iter().map(|s| s[1].pos.y).collect();
    let fwd: Vec<Vec2> = samples.iter().map(|s| {
        let g = if chest { s[8].rot * (f.axes * f.chest_forward) } else { s[1].rot * (f.axes * f.hips_forward) };
        Vec2::new(g.x, g.y).normalize_or_zero()
    }).collect();
    let (xs, ys) = (smooth(&xs, sigma), smooth(&ys, sigma));
    let (fx, fy) = (smooth(&fwd.iter().map(|v| v.x).collect::<Vec<_>>(), sigma), smooth(&fwd.iter().map(|v| v.y).collect::<Vec<_>>(), sigma));
    for (i, s) in samples.iter_mut().enumerate() {
        let h = crate::heading_of(Vec2::new(fx[i], fy[i]));
        s[0] = Joint { pos: Vec3::new(xs[i], ys[i], 0.0), rot: crate::retarget::heading_rot(h) };
    }
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok((SourceClip { name, samples, discard: Vec::new() }, SourceRest { joints: rest }))
}

/// Seconds dropped at each end of a 100STYLE take (the T-pose and the walk to the mark)
/// [design; the dataset's Frame_Cuts.csv gives exact cuts].
pub const TRIM: (f32, f32) = (2.0, 1.0);

/// The dataset's cuts (`Frame_Cuts.csv`): for a file `<Style>_<Move>.bvh`, its start
/// and stop frames.
pub fn frame_cuts(csv: &str) -> std::collections::HashMap<String, (usize, usize)> {
    let mut out = std::collections::HashMap::new();
    let mut lines = csv.lines();
    let Some(head) = lines.next() else { return out };
    let cols: Vec<&str> = head.trim().split(',').collect();
    for line in lines {
        let v: Vec<&str> = line.trim().split(',').collect();
        let Some(style) = v.first() else { continue };
        for (i, c) in cols.iter().enumerate() {
            let Some(mv) = c.strip_suffix("_START") else { continue };
            let stop = cols.iter().position(|x| *x == format!("{mv}_STOP"));
            if let (Some(a), Some(z)) = (v.get(i).and_then(|x| x.parse().ok()), stop.and_then(|j| v.get(j)).and_then(|x| x.parse().ok())) {
                out.insert(format!("{style}_{mv}").to_ascii_lowercase(), (a, z));
            }
        }
    }
    out
}

/// Every `.bvh` file under a folder.
pub fn find_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bvh")) {
                out.push(p);
            }
        }
    }
    out
}

/// Every BVH joint name this loader reads, for a check on a file.
pub fn joints_read() -> impl Iterator<Item = (&'static str, &'static str)> {
    JOINTS.iter().copied().zip(NAMES.iter().copied())
}
