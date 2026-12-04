//! The motion database: every clip sampled at 30 Hz, each sample's features (the gem's
//! feature matrix, one row a sample), its pose on the game's skeleton and its root on the
//! ground; the frames a search may pick, and the KD-tree over them.

use crate::kdtree::KdTree;
use crate::retarget::{root_frame, Retarget, TargetSkeleton};
use crate::source::{self, Joint, SourceClip};
use crate::trajectory::{self, FUTURE_SAMPLES, FUTURE_TIME, PAST_SAMPLES, PAST_TIME};
use crate::{dir_to_local, forward, to_local, wrap, SAMPLE_RATE};
use glam::{Quat, Vec2, Vec3};
use std::path::Path;

/// Trajectory samples a row holds: past, the present, future.
pub const TRAJ_SAMPLES: usize = PAST_SAMPLES + 1 + FUTURE_SAMPLES;
/// Columns of a trajectory sample: position (2) and facing (2).
pub const TRAJ_COMPONENTS: usize = 4;
/// Column offsets of the default schema's features.
pub const COL_TRAJ: usize = 0;
pub const COL_L_FOOT_POS: usize = TRAJ_SAMPLES * TRAJ_COMPONENTS;
pub const COL_R_FOOT_POS: usize = COL_L_FOOT_POS + 3;
pub const COL_L_FOOT_VEL: usize = COL_R_FOOT_POS + 3;
pub const COL_R_FOOT_VEL: usize = COL_L_FOOT_VEL + 3;
pub const COL_PELVIS_VEL: usize = COL_R_FOOT_VEL + 3;
/// Columns a row has (59, as the gem's default schema).
pub const COLUMNS: usize = COL_PELVIS_VEL + 3;
/// The pose features (in the KD-tree): every column after the trajectory.
pub const KD_FROM: usize = COL_L_FOOT_POS;
/// Cost factors of the pose features, in column order (`FeatureSchemaDefault.cpp`).
pub const POSE_FEATURES: [(usize, f32); 5] = [(COL_L_FOOT_POS, 1.0), (COL_R_FOOT_POS, 1.0), (COL_L_FOOT_VEL, 0.75), (COL_R_FOOT_VEL, 0.75), (COL_PELVIS_VEL, 1.0)];

/// The row's column of a past trajectory point `i` (0 now … 3 oldest): the gem stores
/// them oldest first.
pub fn past_column(i: usize) -> usize {
    COL_TRAJ + (PAST_SAMPLES - 1 - i) * TRAJ_COMPONENTS
}

/// The row's column of future trajectory point `i` (0 now … 5 farthest).
pub fn future_column(i: usize) -> usize {
    COL_TRAJ + (PAST_SAMPLES + 1 + i) * TRAJ_COMPONENTS
}

/// The KD-tree's limits (the controllable character's anim graph).
#[derive(Debug, Clone, Copy)]
pub struct BuildSettings {
    pub max_depth: usize,
    pub min_frames: usize,
}

impl Default for BuildSettings {
    fn default() -> Self {
        BuildSettings { max_depth: 15, min_frames: 1000 }
    }
}

/// One clip in the database.
#[derive(Debug, Clone)]
pub struct ClipData {
    pub name: String,
    /// Row of its first sample.
    pub start: usize,
    pub len: usize,
    pub duration: f32,
    /// The root on the ground at each sample: position (target units) and heading.
    pub root: Vec<(Vec2, f32)>,
    /// The pose of each sample: local transforms of [`Database::bones`].
    pub pose: Vec<Vec<(Vec3, Quat)>>,
    /// The stance it is matched in.
    pub stance: Stance,
}

/// Which clips a search may pick: the standing ones, or the crouched ones (sneaking).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stance {
    #[default]
    Stand,
    Crouch,
    /// The weapon out, standing (100STYLE's Swat: "as if holding a rifle").
    Aim,
    /// Sprinting (Quaternius's keyframed sprint loop; no capture we can use has one).
    Sprint,
    /// Never searched: clips the game plays by name (the jump's).
    Played,
}

/// One clip to build from, with its retarget and stance.
pub struct Input<'a> {
    pub clip: SourceClip,
    pub retarget: &'a Retarget,
    pub stance: Stance,
}

/// 100STYLE's styles loaded: each style's moves, and the stance it is matched in.
pub const STYLE_MOVES: [&str; 8] = ["FW", "BW", "SW", "FR", "BR", "SR", "ID", "TR1"];
pub const STYLES: [(&str, Stance); 3] = [("Neutral", Stance::Stand), ("Crouched", Stance::Crouch), ("Swat", Stance::Aim)];

/// The Environment-aware Motion Matching capture's takes (UPC ViRVIG, Zenodo 17220516,
/// CC BY 4.0; Xsens, one actor) and the stance each is matched in. Its crouching takes
/// keep only their crouched frames ([`EMM_CROUCH_HIPS`]); its jumps are not loaded yet.
pub const EMM_TAKES: [(&str, Stance); 21] = [
    ("jumps", Stance::Played),
    ("jump_extra", Stance::Played),
    ("basic_locomotion_1", Stance::Stand),
    ("basic_locomotion_2", Stance::Stand),
    ("additional_basic_locomotion_1", Stance::Stand),
    ("additional_basic_locomotion_2", Stance::Stand),
    ("circles_1", Stance::Stand),
    ("circles_2", Stance::Stand),
    ("circles_3", Stance::Stand),
    ("circles_4", Stance::Stand),
    ("locomotion_loops_1", Stance::Stand),
    ("locomotion_loops_2", Stance::Stand),
    ("locomotion_loops_3", Stance::Stand),
    ("locomotion_loops_4", Stance::Stand),
    ("locomotion_dial", Stance::Stand),
    ("snakes", Stance::Stand),
    ("strafe", Stance::Stand),
    ("turn_in_place", Stance::Stand),
    ("crouching", Stance::Crouch),
    ("crouching_extra", Stance::Crouch),
    ("weapon", Stance::Aim),
];

/// A jump found in a played take: both feet up from `takeoff` to `land` (seconds into
/// the clip), the speed coming in (game units a second), and the hips' rise over their
/// height at take-off, a share of standing, each sample of the flight.
#[derive(Debug, Clone)]
pub struct JumpEvent {
    pub clip: usize,
    pub takeoff: f32,
    pub land: f32,
    pub speed: f32,
    pub lift: Vec<f32>,
}

/// A flight: the lower foot this high (cm, Rin's scale) for at least `JUMP_MIN_AIR`
/// seconds, with a second of the take before it and `JUMP_AFTER` after [design].
const JUMP_FOOT: f32 = 12.0;
const JUMP_MIN_AIR: f32 = 0.3;
const JUMP_AFTER: f32 = 0.8;

/// The flights in a clip: (takeoff, land, speed in (cm/s), lift shares).
fn flights(c: &SourceClip, hips: f32) -> Vec<(f32, f32, f32, Vec<f32>)> {
    let low: Vec<f32> = c.samples.iter().map(|s| s[source::L_FOOT].pos.z.min(s[source::R_FOOT].pos.z)).collect();
    let n = low.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if low[i] <= JUMP_FOOT {
            i += 1;
            continue;
        }
        let a = i;
        while i < n && low[i] > JUMP_FOOT {
            i += 1;
        }
        let (t0, t1) = (a as f32 / SAMPLE_RATE, i as f32 / SAMPLE_RATE);
        if t1 - t0 < JUMP_MIN_AIR || t0 < 1.0 || t1 + JUMP_AFTER > c.duration() {
            continue;
        }
        let k = (0.3 * SAMPLE_RATE) as usize;
        let speed = (a - k..a).map(|j| (c.samples[j + 1][0].pos - c.samples[j][0].pos).truncate().length() * SAMPLE_RATE).sum::<f32>() / k as f32;
        let base = c.samples[a][source::PELVIS].pos.z;
        let lift = (a..=i.min(n - 1)).map(|j| ((c.samples[j][source::PELVIS].pos.z - base) / hips).max(0.0)).collect();
        out.push((t0, t1, speed, lift));
    }
    out
}

/// A crouching take's frames kept: the hips between these shares of their standing
/// height (lower is kneeling or lying down, higher is standing) [design].
pub const EMM_CROUCH_HIPS: (f32, f32) = (0.45, 0.82);

/// A keyframed loop's repeats, for a stretch long enough to match into [design].
const UAL_REPEATS: usize = 12;

/// `path` if it is the file named `name`, else that file somewhere under the folder.
fn find_named(path: &Path, name: &str) -> Option<std::path::PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)) {
                return Some(p);
            }
        }
    }
    None
}

/// The seconds of a clip whose hips are outside `keep` (shares of `hips`), as discard
/// ranges.
fn hips_outside(c: &SourceClip, hips: f32, keep: (f32, f32)) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    let mut from: Option<usize> = None;
    let n = c.samples.len();
    for i in 0..=n {
        let out_now = i < n && {
            let s = c.samples[i][source::PELVIS].pos.z / hips;
            s < keep.0 || s > keep.1
        };
        match (out_now, from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                out.push((a as f32 / SAMPLE_RATE, (i as f32 - 1.0) / SAMPLE_RATE));
                from = None;
            }
            _ => {}
        }
    }
    out
}

impl ClipData {
    /// The root at a time (between samples by blending).
    pub fn root_at(&self, t: f32) -> (Vec2, f32) {
        let (i, j, f) = self.between(t);
        let (a, b) = (self.root[i], self.root[j]);
        (a.0.lerp(b.0, f), a.1 + wrap(b.1 - a.1) * f)
    }

    /// The pose at a time.
    pub fn pose_at(&self, t: f32, out: &mut Vec<(Vec3, Quat)>) {
        let (i, j, f) = self.between(t);
        out.clear();
        out.extend(self.pose[i].iter().zip(&self.pose[j]).map(|(a, b)| (a.0.lerp(b.0, f), a.1.slerp(b.1, f))));
    }

    /// The root's move from `t0` to `t1`, in its frame at `t0`: (right, forward) and the
    /// turn (compass radians).
    pub fn root_delta(&self, t0: f32, t1: f32) -> (Vec2, f32) {
        let (p0, h0) = self.root_at(t0);
        let (p1, h1) = self.root_at(t1);
        (to_local(p0, h0, p1), wrap(h1 - h0))
    }

    fn between(&self, t: f32) -> (usize, usize, f32) {
        let x = (t.clamp(0.0, self.duration) * SAMPLE_RATE).max(0.0);
        let i = (x.floor() as usize).min(self.len - 1);
        let j = (i + 1).min(self.len - 1);
        (i, j, x - i as f32)
    }
}

pub struct Database {
    pub clips: Vec<ClipData>,
    /// The feature matrix, [`COLUMNS`] values a row, a row a sample.
    pub features: Vec<f32>,
    /// The clip of each row.
    pub row_clip: Vec<u16>,
    /// The rows a search may pick (samples outside the discard ranges), standing.
    pub frames: Vec<u32>,
    pub kd: KdTree,
    /// The same for the crouched clips (empty without any).
    pub crouch_frames: Vec<u32>,
    pub crouch_kd: KdTree,
    /// The same for the weapon-out clips.
    pub aim_frames: Vec<u32>,
    pub aim_kd: KdTree,
    pub sprint_frames: Vec<u32>,
    pub sprint_kd: KdTree,
    /// Lowering the hips on a pose (none when the skeleton lacks a leg bone).
    pub legs: Option<crate::retarget::LegRig>,
    /// The crouched frames' median hips height, a share of standing (1 with none).
    pub crouch_hips: f32,
    /// A sprint loop's speed (game units a second), where one was loaded.
    pub sprint_speed: Option<f32>,
    /// The jumps in the played takes (EMM's), for a jump on the move.
    pub jumps: Vec<JumpEvent>,
    /// The skeleton bones a pose writes, parents first.
    pub bones: Vec<usize>,
    /// Target units per source centimetre.
    pub scale: f32,
    /// Metres per target unit: the features are in metres, as the gem's (its costs mix
    /// squared and absolute residuals, so the unit sets their balance).
    pub metres: f32,
    /// Bones the bone map names that the skeleton lacks.
    pub missing: Vec<&'static str>,
}

impl Database {
    /// Load the gem's controllable-character clips from `assets` and build the database
    /// for `skel`.
    pub fn load(assets: &Path, skel: &TargetSkeleton, settings: BuildSettings) -> Result<Database, String> {
        Database::load_with(assets, None, skel, settings)
    }

    /// The gem's clips, and 100STYLE's ([`STYLES`]) from `styles` (a folder holding the
    /// `<Style>_<Move>.bvh` files, searched below it) when given.
    pub fn load_with(assets: &Path, styles: Option<&Path>, skel: &TargetSkeleton, settings: BuildSettings) -> Result<Database, String> {
        Database::load_all(assets, styles, None, None, skel, settings)
    }

    /// O3DE's capture, with 100STYLE's styles and the EMM capture's takes ([`EMM_TAKES`])
    /// where given, and Quaternius's loops ([`crate::ual::LOOPS`]) from `ual` (its
    /// `AL_Standard.fbx`, or a folder holding it). With EMM's crouch, 100STYLE's
    /// shallower one is left out.
    pub fn load_all(assets: &Path, styles: Option<&Path>, emm: Option<&Path>, ual: Option<&Path>, skel: &TargetSkeleton, settings: BuildSettings) -> Result<Database, String> {
        use rayon::prelude::*;
        let clips = source::load_clips(assets, &crate::CONTROLLABLE_CLIPS)?;
        let first = assets.join("Animations").join(format!("{}.fbx", crate::CONTROLLABLE_CLIPS[0]));
        let rest = source::load_rest(&first)?;
        let retarget = Retarget::new(skel, &rest, &crate::retarget::RIN_TO_BIP01)?;
        let rin_hips = rest.joints[source::PELVIS].pos.z - rest.joints[source::ROOT].pos.z;
        let mut bvh = Vec::new();
        let mut emm_crouch = false;
        let mut found_jumps: Vec<(String, (f32, f32, f32, Vec<f32>))> = Vec::new();
        let mut sprint_speed = None;
        if let Some(p) = ual {
            let fbx = find_named(p, "AL_Standard.fbx").ok_or_else(|| format!("no AL_Standard.fbx under {}", p.display()))?;
            let (mut loops, rest) = crate::ual::load(&fbx, &crate::ual::LOOPS, rin_hips, UAL_REPEATS, true)?;
            loops.extend(crate::ual::load(&fbx, &crate::ual::JUMPS, rin_hips, 1, false)?.0);
            let rt = Retarget::new(skel, &rest, &crate::retarget::RIN_TO_BIP01)?;
            for (clip, speed) in loops {
                if clip.name == "Sprint_Loop" {
                    sprint_speed = Some(speed);
                }
                let stance = if clip.name == "Sprint_Loop" {
                    Stance::Sprint
                } else if crate::ual::JUMPS.contains(&clip.name.as_str()) {
                    Stance::Played
                } else {
                    Stance::Stand
                };
                bvh.push((clip, rt.clone(), stance));
            }
        }
        if let Some(dir) = emm {
            let files = crate::bvh::find_files(dir);
            let wanted: Vec<(std::path::PathBuf, Stance)> = EMM_TAKES
                .iter()
                .filter_map(|&(take, stance)| files.iter().find(|p| p.file_stem().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(take))).map(|p| (p.clone(), stance)))
                .collect();
            if wanted.is_empty() {
                return Err(format!("no EMM takes under {}", dir.display()));
            }
            let loaded = wanted
                .par_iter()
                .map(|(p, stance)| {
                    let (mut clip, rest) = crate::bvh::load_clip(p, rin_hips, None, *stance == Stance::Aim)?;
                    if *stance == Stance::Crouch {
                        clip.discard = hips_outside(&clip, rin_hips, EMM_CROUCH_HIPS);
                    }
                    let rt = Retarget::new(skel, &rest, &crate::retarget::RIN_TO_BIP01)?;
                    Ok((clip, rt, *stance))
                })
                .collect::<Result<Vec<_>, String>>()?;
            emm_crouch = loaded.iter().any(|(_, _, s)| *s == Stance::Crouch);
            for (c, _, s) in &loaded {
                if *s == Stance::Played {
                    found_jumps.extend(flights(c, rin_hips).into_iter().map(|f| (c.name.clone(), f)));
                }
            }
            bvh.extend(loaded);
        }
        if let Some(dir) = styles {
            let files = crate::bvh::find_files(dir);
            let wanted: Vec<(std::path::PathBuf, Stance)> = STYLES
                .iter()
                .filter(|&&(_, stance)| !(emm_crouch && stance == Stance::Crouch))
                .flat_map(|&(style, stance)| STYLE_MOVES.iter().map(move |m| (format!("{style}_{m}.bvh"), stance)))
                .filter_map(|(name, stance)| files.iter().find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(&name))).map(|p| (p.clone(), stance)))
                .collect();
            if wanted.is_empty() {
                return Err(format!("no 100STYLE clips under {}", dir.display()));
            }
            let cuts = files
                .iter()
                .filter_map(|p| p.parent())
                .flat_map(|d| [d.join("Frame_Cuts.csv"), d.join("..").join("Frame_Cuts.csv")])
                .chain([dir.join("Frame_Cuts.csv"), dir.join("100STYLE").join("Frame_Cuts.csv")])
                .find_map(|p| std::fs::read_to_string(p).ok())
                .map(|t| crate::bvh::frame_cuts(&t))
                .unwrap_or_default();
            let styled = wanted
                .par_iter()
                .map(|(p, stance)| {
                    let key = p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                    let (clip, rest) = crate::bvh::load_clip(p, rin_hips, cuts.get(&key).copied(), *stance == Stance::Aim)?;
                    let rt = Retarget::new(skel, &rest, &crate::retarget::RIN_TO_BIP01)?;
                    Ok((clip, rt, *stance))
                })
                .collect::<Result<Vec<_>, String>>()?;
            bvh.extend(styled);
        }
        // The crouch's depth: the median hips' share over the crouched frames kept.
        let mut crouched: Vec<f32> = bvh
            .iter()
            .filter(|(_, _, s)| *s == Stance::Crouch)
            .flat_map(|(c, _, _)| c.samples.iter().enumerate().filter(|(i, _)| {
                let t = *i as f32 / SAMPLE_RATE;
                !c.discard.iter().any(|&(a, b)| t >= a && t <= b)
            }).map(|(_, s)| s[source::PELVIS].pos.z / rin_hips))
            .collect();
        crouched.sort_by(f32::total_cmp);
        let crouch_hips = crouched.get(crouched.len() / 2).copied().unwrap_or(1.0);
        let mut inputs: Vec<Input> = clips.into_iter().map(|clip| Input { clip, retarget: &retarget, stance: Stance::Stand }).collect();
        inputs.extend(bvh.iter().map(|(c, rt, stance)| Input { clip: c.clone(), retarget: rt, stance: *stance }));
        let mut db = Database::build_from(&inputs, settings);
        db.crouch_hips = crouch_hips;
        db.sprint_speed = sprint_speed.map(|v| v * db.scale);
        db.jumps = found_jumps
            .into_iter()
            .filter_map(|(name, (takeoff, land, speed, lift))| Some(JumpEvent { clip: db.clip_named(&name)?, takeoff, land, speed: speed * db.scale, lift }))
            .collect();
        Ok(db)
    }

    pub fn build(clips: &[SourceClip], retarget: &Retarget, settings: BuildSettings) -> Database {
        let inputs: Vec<Input> = clips.iter().map(|c| Input { clip: c.clone(), retarget, stance: Stance::Stand }).collect();
        Database::build_from(&inputs, settings)
    }

    pub fn build_from(inputs: &[Input], settings: BuildSettings) -> Database {
        use rayon::prelude::*;
        let clips: Vec<&SourceClip> = inputs.iter().map(|i| &i.clip).collect();
        let retarget = inputs[0].retarget;
        let scale = retarget.scale;
        let metres = 0.01 / scale;
        let mut start = 0;
        let mut out = Vec::with_capacity(clips.len());
        for c in &clips {
            out.push(start);
            start += c.samples.len();
        }
        let rows = start;
        let built: Vec<(ClipData, Vec<f32>)> = inputs
            .par_iter()
            .zip(out.par_iter())
            .map(|(input, &start)| {
                let c = &input.clip;
                let scale = input.retarget.scale;
                let root: Vec<(Vec2, f32)> = c.samples.iter().map(|s| {
                    let (p, h) = root_frame(&s[source::ROOT]);
                    (p * scale, h)
                }).collect();
                let data = ClipData { name: c.name.clone(), start, len: c.samples.len(), duration: c.duration(), root, pose: input.retarget.clip(c), stance: input.stance };
                let mut f = vec![0.0; c.samples.len() * COLUMNS];
                for i in 0..c.samples.len() {
                    features_of(c, &data, i, scale, metres, &mut f[i * COLUMNS..(i + 1) * COLUMNS]);
                }
                (data, f)
            })
            .collect();
        let mut features = Vec::with_capacity(rows * COLUMNS);
        let mut row_clip = Vec::with_capacity(rows);
        let mut frames = Vec::new();
        let mut crouch_frames = Vec::new();
        let mut aim_frames = Vec::new();
        let mut sprint_frames = Vec::new();
        let mut data = Vec::with_capacity(clips.len());
        for (k, (d, f)) in built.into_iter().enumerate() {
            features.extend_from_slice(&f);
            row_clip.extend(std::iter::repeat_n(k as u16, d.len));
            let discard = &clips[k].discard;
            let set = match d.stance {
                Stance::Crouch => &mut crouch_frames,
                Stance::Aim => &mut aim_frames,
                Stance::Sprint => &mut sprint_frames,
                Stance::Played => {
                    data.push(d);
                    continue;
                }
                Stance::Stand => &mut frames,
            };
            set.extend((0..d.len).filter(|&i| {
                let t = i as f32 / SAMPLE_RATE;
                !discard.iter().any(|&(a, b)| t >= a && t <= b)
            }).map(|i| (d.start + i) as u32));
            data.push(d);
        }
        let kd = KdTree::build(&frames, COLUMNS - KD_FROM, settings.max_depth, settings.min_frames, |r, d| features[r as usize * COLUMNS + KD_FROM + d]);
        let crouch_kd = KdTree::build(&crouch_frames, COLUMNS - KD_FROM, settings.max_depth, settings.min_frames, |r, d| features[r as usize * COLUMNS + KD_FROM + d]);
        let sprint_kd = KdTree::build(&sprint_frames, COLUMNS - KD_FROM, settings.max_depth, settings.min_frames, |r, d| features[r as usize * COLUMNS + KD_FROM + d]);
        let aim_kd = KdTree::build(&aim_frames, COLUMNS - KD_FROM, settings.max_depth, settings.min_frames, |r, d| features[r as usize * COLUMNS + KD_FROM + d]);
        let legs = retarget.leg_rig();
        Database { clips: data, features, row_clip, frames, kd, crouch_frames, crouch_kd, aim_frames, aim_kd, sprint_frames, sprint_kd, legs, crouch_hips: 1.0, sprint_speed: None, jumps: Vec::new(), bones: retarget.out.clone(), scale, metres, missing: retarget.missing().to_vec() }
    }

    /// The frames and KD-tree a search in a stance picks from (the standing ones when the
    /// stance has none).
    /// The clip of this name.
    pub fn clip_named(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    pub fn set(&self, stance: Stance) -> (&[u32], &KdTree) {
        match stance {
            Stance::Crouch if !self.crouch_frames.is_empty() => (&self.crouch_frames, &self.crouch_kd),
            Stance::Aim if !self.aim_frames.is_empty() => (&self.aim_frames, &self.aim_kd),
            Stance::Sprint if !self.sprint_frames.is_empty() => (&self.sprint_frames, &self.sprint_kd),
            _ => (&self.frames, &self.kd),
        }
    }

    pub fn row(&self, r: usize) -> &[f32] {
        &self.features[r * COLUMNS..(r + 1) * COLUMNS]
    }

    /// The row of a clip's sample nearest a time.
    pub fn row_at(&self, clip: usize, t: f32) -> usize {
        let c = &self.clips[clip];
        c.start + ((t.clamp(0.0, c.duration) * SAMPLE_RATE).round() as usize).min(c.len - 1)
    }

    /// Seconds of motion a search may pick from.
    pub fn seconds(&self) -> f32 {
        self.frames.len() as f32 / SAMPLE_RATE
    }

    /// The trajectory part of a query (the gem's `FeatureTrajectory::FillQueryVector`):
    /// the control points in the character's frame (at `pos` facing `heading`).
    pub fn fill_trajectory(&self, query: &mut [f32], q: &trajectory::Query, pos: Vec2, heading: f32) {
        let m = self.metres;
        let mut put = |col: usize, p: &trajectory::ControlPoint| {
            let l = to_local(pos, heading, p.pos) * m;
            let f = dir_to_local(heading, p.facing);
            query[col..col + 4].copy_from_slice(&[l.x, l.y, f.x, f.y]);
        };
        for (i, p) in q.past.iter().enumerate() {
            put(past_column(i), p);
        }
        for (i, p) in q.future.iter().enumerate() {
            put(future_column(i), p);
        }
        // The present sample is never costed; keep it at the origin facing ahead.
        let mid = COL_TRAJ + PAST_SAMPLES * TRAJ_COMPONENTS;
        query[mid..mid + 4].copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
    }

    /// The gem's frame cost: the pose features' squared distances by their factors, and
    /// the past and future trajectory costs by theirs.
    pub fn cost(&self, row: usize, query: &[f32]) -> f32 {
        let r = self.row(row);
        let mut cost = 0.0;
        for &(col, k) in &POSE_FEATURES {
            let d = Vec3::from_slice(&r[col..col + 3]) - Vec3::from_slice(&query[col..col + 3]);
            cost += d.length_squared() * k;
        }
        cost += trajectory_cost(r, query, PAST_SAMPLES, past_column) * trajectory::PAST_COST;
        cost += trajectory_cost(r, query, FUTURE_SAMPLES, future_column) * trajectory::FUTURE_COST;
        cost
    }
}

/// `FeatureTrajectory::CalculateCost`, absolute residuals: from the second point on, the
/// distance to the query's point, the difference of the steps from the previous points
/// and twice the facing difference.
fn trajectory_cost(r: &[f32], q: &[f32], n: usize, col: fn(usize) -> usize) -> f32 {
    let mut cost = 0.0;
    let (mut last_q, mut last_s) = (Vec2::ZERO, Vec2::ZERO);
    for i in 0..n {
        let c = col(i);
        let s = Vec2::new(r[c], r[c + 1]);
        let p = Vec2::new(q[c], q[c + 1]);
        if i != 0 {
            let pos = (s - p).length();
            let delta = ((p - last_q) - (s - last_s)).length();
            let facing = direction_difference(Vec2::new(r[c + 2], r[c + 3]), Vec2::new(q[c + 2], q[c + 3]));
            cost += pos + delta + facing * 2.0;
        }
        last_q = p;
        last_s = s;
    }
    cost
}

/// `Feature::GetNormalizedDirectionDifference`: 0 for the same direction, 1 for opposite.
fn direction_difference(a: Vec2, b: Vec2) -> f32 {
    let dot = a.normalize_or_zero().dot(b.normalize_or_zero());
    ((2.0 - (1.0 + dot)) * 0.5).abs()
}

/// One sample's features (`ExtractFeatureValues` of each feature).
fn features_of(c: &SourceClip, d: &ClipData, i: usize, scale: f32, m: f32, row: &mut [f32]) {
    let t = i as f32 / SAMPLE_RATE;
    let (pos, h) = d.root[i];
    let mut put = |col: usize, at: f32| {
        let (p, ph) = d.root_at(at);
        let l = to_local(pos, h, p) * m;
        let f = dir_to_local(h, forward(ph));
        row[col..col + 4].copy_from_slice(&[l.x, l.y, f.x, f.y]);
    };
    for k in 0..PAST_SAMPLES {
        put(past_column(k), t - k as f32 * PAST_TIME / (PAST_SAMPLES - 1) as f32);
    }
    for k in 0..FUTURE_SAMPLES {
        put(future_column(k), t + k as f32 * FUTURE_TIME / (FUTURE_SAMPLES - 1) as f32);
    }
    put(COL_TRAJ + PAST_SAMPLES * TRAJ_COMPONENTS, t);
    // Joints relative to the root joint (its place on the ground and heading).
    let root_z = c.samples[i][source::ROOT].pos.z;
    let inv = crate::retarget::heading_rot(h).inverse();
    let rel = |j: &Joint| inv * (j.pos * scale - pos.extend(root_z * scale)) * m;
    let s = &c.samples[i];
    row[COL_L_FOOT_POS..COL_L_FOOT_POS + 3].copy_from_slice(&rel(&s[source::L_FOOT]).to_array());
    row[COL_R_FOOT_POS..COL_R_FOOT_POS + 3].copy_from_slice(&rel(&s[source::R_FOOT]).to_array());
    let (a, b) = (i.saturating_sub(1), (i + 1).min(c.samples.len() - 1));
    let span = (b - a).max(1) as f32 / SAMPLE_RATE;
    let vel = |j: usize| inv * ((c.samples[b][j].pos - c.samples[a][j].pos) * scale * m / span);
    row[COL_L_FOOT_VEL..COL_L_FOOT_VEL + 3].copy_from_slice(&vel(source::L_FOOT).to_array());
    row[COL_R_FOOT_VEL..COL_R_FOOT_VEL + 3].copy_from_slice(&vel(source::R_FOOT).to_array());
    row[COL_PELVIS_VEL..COL_PELVIS_VEL + 3].copy_from_slice(&vel(source::PELVIS).to_array());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_has_the_gems_59_columns() {
        assert_eq!(COLUMNS, 59);
        assert_eq!(past_column(0), 12);
        assert_eq!(past_column(3), 0);
        assert_eq!(future_column(0), 20);
        assert_eq!(future_column(5), 40);
    }

    #[test]
    fn trajectory_cost_is_zero_on_a_match() {
        let row: Vec<f32> = (0..COLUMNS).map(|i| (i as f32 * 0.37).sin()).collect();
        assert_eq!(trajectory_cost(&row, &row, FUTURE_SAMPLES, future_column), 0.0);
        let mut q = row.clone();
        q[future_column(2)] += 1.0;
        assert!(trajectory_cost(&row, &q, FUTURE_SAMPLES, future_column) > 0.0);
        assert!((direction_difference(Vec2::Y, -Vec2::Y) - 1.0).abs() < 1e-6);
    }
}
