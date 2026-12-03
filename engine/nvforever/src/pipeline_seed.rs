//! Pipeline seed (prototype, off unless `NVF_PIPELINE_SEED=1`): the pipelines of every
//! model the load order names, compiled in the background before the game first draws
//! them, so a place visited for the first time does not wait for its pipelines (a
//! loading screen's `pipelines` wait) and pops nothing in after it.
//!
//! **Why** [observed 2026-12-02, perf/pipeline-seed-scan notes]: on a first launch each new
//! place compiles its own pipelines, up to 0.9 s of an interior's loading screen; one
//! launch that visited every interior and every 12th exterior grid line asked for 466
//! pipelines, 345 of them the NIF material's, and the list's pool (`pipeline_disk_cache.rs`)
//! built them all in 24 s from a cold driver cache once they were listed. The list only
//! knows places this player has been; the seed finds the rest from the data.
//!
//! **How:**
//! 1. *Scan* (read pool): every base record's world model ([`fnv_world::placed::
//!    base_object`]), each file read and parsed once for the signature of each drawn shape
//!    (`nvf_assets::nif_spawn::pipeline_seed`: what in the file can change the pipeline).
//!    A model is kept while it brings a signature fewer than [`PER_SIGNATURE`] kept models
//!    have.
//! 2. *Zoo* (main thread, after the start's screen): the kept models are prepared by the
//!    loader on its worker threads as any model is (`ModelCtx::models_ready`), then drawn
//!    a few frames each, unculled, shrunk to a speck behind the camera, with and without
//!    the fade's visibility range (`fade.rs`: every streamed mesh has one, and it changes
//!    the pipeline); a rigged model by its rig (skinned shapes). Bevy then asks for their
//!    pipelines as it would for the real thing, and the pipeline list keeps them for the
//!    next runs.
//!
//! Log: `pipeline seed: scan …` and `pipeline seed: zoo done …` with the pipelines asked.

use crate::world::WorldData;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::prelude::*;
use bevy::tasks::Task;
use nvf_assets::data::GameData;
use nvf_assets::model::ModelCtx;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

/// Models kept per shape signature [engineering choice: a signature does not see what
/// only textures decide (module notes of `nvf_assets::nif_spawn::pipeline_seed`); a second
/// model with other textures covers part of that].
const PER_SIGNATURE: usize = 2;
/// Models being prepared or drawn at once.
const IN_FLIGHT: usize = 8;
/// Frames a zoo model is drawn once spawned [engineering choice: its material's textures
/// are in, the material prepared and its pipelines asked within a few frames].
const DRAW_FRAMES: u32 = 12;
/// Frames a model may wait to be prepared before it is given up.
const WAIT_FRAMES: u32 = 600;

pub struct PipelineSeedPlugin;

impl Plugin for PipelineSeedPlugin {
    fn build(&self, app: &mut App) {
        if !std::env::var("NVF_PIPELINE_SEED").is_ok_and(|v| v == "1") {
            return;
        }
        info!("pipeline seed: on (NVF_PIPELINE_SEED=1)");
        app.init_resource::<Seed>().add_systems(Update, (start_scan, take_scan, zoo).chain());
    }
}

struct ScanOut {
    models: Vec<String>,
    files: usize,
    unread: usize,
    shapes: usize,
    signatures: usize,
    ms: u128,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Scanning(Task<ScanOut>),
    Zoo,
    Done,
}

struct InFlight {
    path: String,
    frames: u32,
    entities: Vec<Entity>,
}

#[derive(Resource, Default)]
struct Seed {
    phase: Phase,
    queue: VecDeque<String>,
    flight: Vec<InFlight>,
    root: Option<Entity>,
    started: Option<Instant>,
    asked_at_start: u32,
    drawn: usize,
    failed: usize,
    shapes: usize,
    rigged: usize,
    /// The models the scan kept, drawn again for each new kind of view ([`Views`]).
    kept: Vec<String>,
    /// The kinds of view the zoo has been drawn for, and the one it is drawn for now.
    covered: HashSet<Views>,
    now: Option<Views>,
}

/// What views see the zoo, as far as it changes the pipelines asked [observed 2026-12-02:
/// a seed drawn indoors and one drawn at Goodsprings each missed the water reflection's
/// pipelines (mirrored, no multisampling) a visit had asked for]: the water's reflection
/// camera while it draws, and the sun's shadow cascades.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Views {
    reflection: bool,
    sun_shadows: bool,
}

fn start_scan(mut seed: ResMut<Seed>, world: Option<Res<WorldData>>, data: Option<Res<GameData>>) {
    if !matches!(seed.phase, Phase::Idle) {
        return;
    }
    let (Some(world), Some(data)) = (world, data) else { return };
    let (lo, schema, data) = (world.lo, world.schema, (*data).clone());
    let task = nvf_assets::read_pool::read_pool().spawn(async move { scan(lo, schema, &data) });
    seed.phase = Phase::Scanning(task);
}

fn scan(lo: &'static fnv_esm::LoadOrder<'static>, schema: &'static fnv_esm::Schema, data: &GameData) -> ScanOut {
    let t0 = Instant::now();
    let mut fids: Vec<u32> = lo.index.keys().copied().collect();
    fids.sort_unstable();
    let mut paths: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for fid in fids {
        let Some(base) = fnv_world::placed::base_object(lo, schema, fid) else { continue };
        // The model in the world and the record's own (an armour's worn biped model, a
        // weapon's in the hand): the worn ones are skinned, drawn by their rig.
        for path in [base.world_model_path(), base.model_path()].into_iter().flatten() {
            if !path.ends_with(".nif") {
                continue;
            }
            let path = fnv_vfs::normalize(&path);
            if seen.insert(path.clone()) {
                paths.push(path);
            }
        }
    }
    let mut kept_per: HashMap<u64, usize> = HashMap::new();
    let (mut models, mut unread, mut shapes) = (Vec::new(), 0, 0);
    for path in &paths {
        let Some(bytes) = data.read(path) else {
            unread += 1;
            continue;
        };
        let sigs = nvf_assets::nif_spawn::pipeline_seed::shape_signatures(&bytes, &data.schema);
        shapes += sigs.len();
        if sigs.iter().any(|s| kept_per.get(s).copied().unwrap_or(0) < PER_SIGNATURE) {
            for s in sigs.iter().collect::<HashSet<_>>() {
                *kept_per.entry(*s).or_default() += 1;
            }
            models.push(path.clone());
        }
    }
    ScanOut { models, files: paths.len(), unread, shapes, signatures: kept_per.len(), ms: t0.elapsed().as_millis() }
}

fn take_scan(mut seed: ResMut<Seed>) {
    let Phase::Scanning(task) = &mut seed.phase else { return };
    let Some(out) = bevy::tasks::block_on(bevy::tasks::futures_lite::future::poll_once(task)) else { return };
    info!(
        "pipeline seed: scan: {} model files named by the records ({} not read), {} drawn shapes, {} signatures; {} models kept to draw; {} ms",
        out.files,
        out.unread,
        out.shapes,
        out.signatures,
        out.models.len(),
        out.ms
    );
    seed.kept = out.models;
    seed.phase = Phase::Done;
}

/// Draw the zoo again when the views now there are a kind it has not been drawn for.
fn views_now(reflections: &Query<&Camera, With<crate::reflection::ReflectionCamera>>, suns: &Query<&DirectionalLight>) -> Views {
    // The reflection camera is there indoors too, switched off without water in view.
    Views { reflection: reflections.iter().any(|c| c.is_active), sun_shadows: suns.iter().any(|l| l.shadow_maps_enabled) }
}

#[allow(clippy::too_many_arguments)]
fn zoo(
    mut commands: Commands,
    mut seed: ResMut<Seed>,
    mut models: ModelCtx,
    loading: Option<Res<nvf_play::loading::Loading>>,
    camera: Query<Entity, With<nvf_play::PlayerCamera>>,
    gate: Option<Res<crate::pipeline_gate::PipelineGate>>,
    reflections: Query<&Camera, With<crate::reflection::ReflectionCamera>>,
    suns: Query<&DirectionalLight>,
) {
    // After the start's screen and outside any other: the zoo's compiles hold up no screen.
    if loading.as_ref().is_some_and(|l| l.active()) {
        return;
    }
    if matches!(seed.phase, Phase::Done) && !seed.kept.is_empty() {
        let views = views_now(&reflections, &suns);
        if seed.covered.insert(views) {
            info!("pipeline seed: zoo for {views:?}");
            seed.queue = seed.kept.clone().into();
            seed.now = Some(views);
            (seed.drawn, seed.failed, seed.shapes, seed.rigged) = (0, 0, 0, 0);
            seed.phase = Phase::Zoo;
        }
    }
    if !matches!(seed.phase, Phase::Zoo) {
        return;
    }
    let asked = gate.as_ref().map_or(0, |g| g.asked());
    let root = match seed.root {
        Some(r) => r,
        None => {
            let Ok(cam) = camera.single() else { return };
            // Behind the camera (it looks down -Z), shrunk to a speck: drawn, never seen.
            let r = commands.spawn((Transform::from_xyz(0.0, 0.0, 4.0).with_scale(Vec3::splat(1.0e-4)), Visibility::Visible, ChildOf(cam))).id();
            seed.root = Some(r);
            seed.started = Some(Instant::now());
            seed.asked_at_start = asked;
            r
        }
    };
    // Start preparing the next models.
    while seed.flight.len() < IN_FLIGHT {
        let Some(path) = seed.queue.pop_front() else { break };
        models.models_ready([(path.as_str(), &[][..])]);
        seed.flight.push(InFlight { path, frames: 0, entities: Vec::new() });
    }
    let mut flight = std::mem::take(&mut seed.flight);
    flight.retain_mut(|f| {
        f.frames += 1;
        if f.entities.is_empty() {
            if !models.models_ready([(f.path.as_str(), &[][..])]) {
                if f.frames > WAIT_FRAMES {
                    seed.failed += 1;
                    return false;
                }
                return true;
            }
            let Some(model) = models.model(&f.path) else {
                seed.failed += 1;
                return false;
            };
            let range = crate::fade::drawn(crate::fade::STEPS);
            for (i, ranged) in [false, true].into_iter().enumerate() {
                let at = Transform::from_xyz(i as f32 * 4096.0, 0.0, 0.0);
                let holder = commands.spawn((at, Visibility::Visible, ChildOf(root))).id();
                f.entities.push(holder);
                for s in &model.shapes {
                    let e = commands
                        .spawn((Mesh3d(s.mesh.clone()), MeshMaterial3d(s.material.clone()), Transform::from_matrix(Mat4::from(s.transform)), NoFrustumCulling, ChildOf(holder)))
                        .id();
                    if ranged {
                        commands.entity(e).insert(range.clone());
                    }
                    seed.shapes += 1;
                }
                if let Some(rig) = &model.rig {
                    let (_, drawn, _) = rig.spawn_nodes(&mut commands, holder, Transform::IDENTITY, &f.path, 0.0);
                    for e in drawn {
                        commands.entity(e).insert(NoFrustumCulling);
                        if ranged {
                            commands.entity(e).insert(range.clone());
                        }
                        seed.shapes += 1;
                    }
                    seed.rigged += 1;
                }
            }
            f.frames = 0;
            seed.drawn += 1;
            return true;
        }
        if f.frames >= DRAW_FRAMES {
            for e in f.entities.drain(..) {
                commands.entity(e).despawn();
            }
            return false;
        }
        true
    });
    seed.flight = flight;
    if seed.queue.is_empty() && seed.flight.is_empty() {
        info!(
            "pipeline seed: zoo done for {:?}: {} models drawn ({} rigged, {} shapes), {} not prepared, in {:.1} s; {} pipelines asked meanwhile",
            seed.now,
            seed.drawn,
            seed.rigged,
            seed.shapes,
            seed.failed,
            seed.started.map_or(0.0, |t| t.elapsed().as_secs_f64()),
            asked.saturating_sub(seed.asked_at_start)
        );
        if let Some(r) = seed.root.take() {
            commands.entity(r).despawn();
        }
        seed.phase = Phase::Done;
    }
}

