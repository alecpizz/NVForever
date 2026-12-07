//! NVForever's seamless world (docs/design/seamless-world.md): interiors placed where
//! their buildings stand (`fnv_world::relocate`), switched on with `--seamless-world`.

use bevy::prelude::*;
use bevy::render::globals::{NvfPlaces, NvfPlacesData, NVF_PLACES_DOORS, NVF_PLACES_ON, NVF_PLACES_ROOMS};
use fnv_world::relocate::{Relocation, Wanted};
use std::collections::HashMap;

/// Goodsprings' buildings, the prototype's town: every interior entered from Goodsprings
/// but its cave and the shack out east [observed: FalloutNV.esm, the interiors whose
/// load doors lead into WastelandNV round Goodsprings; their fit, docs/design/seamless-world.md §1].
pub const GOODSPRINGS: &[&str] = &[
    "GSDocMitchellHouse",
    "GSProspectorSaloonInterior",
    "GSGeneralStore",
    "GSSchoolHouse",
    "GSGasStation",
    "GSHouseInterior01",
    "GSHouseInterior02",
    "GSHouseInterior03",
    "GSHouseInterior04",
    "GSShackVictorInt",
];

/// The interiors `--seamless-world` names: Editor IDs, `Cell@DoorFormID` (the outdoor
/// door to put it on, hex), or `goodsprings`.
pub fn wanted(args: &[String]) -> Vec<Wanted> {
    let mut out: Vec<Wanted> = Vec::new();
    for a in args.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
        if a.eq_ignore_ascii_case("goodsprings") {
            out.extend(GOODSPRINGS.iter().map(|c| Wanted { cell: c.to_string(), anchor: None }));
            continue;
        }
        let (cell, anchor) = match a.split_once('@') {
            Some((c, d)) => (c, u32::from_str_radix(d.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()),
            None => (a, None),
        };
        out.retain(|w| !w.cell.eq_ignore_ascii_case(cell));
        out.push(Wanted { cell: cell.to_string(), anchor });
    }
    out
}

/// Build the table for `world` and install it for the process; its report goes to the log.
pub fn install(lo: &fnv_esm::LoadOrder, schema: &fnv_esm::Schema, index: &fnv_world::WorldIndex, world: u32, args: &[String]) {
    let wanted = wanted(args);
    if wanted.is_empty() {
        return;
    }
    let t = Relocation::build(lo, schema, index, world, &wanted);
    // Built before the app and its logger: to stderr, as the other start-up lines are.
    for line in &t.report {
        eprintln!("seamless world: {line}");
    }
    eprintln!("seamless world: {} interior(s) placed in {world:08X}, {} door(s) joined", t.cells.len(), t.joined.len());
    // The doorway mask goes into the mesh pipelines (bevy_pbr render/nvf_places.wesl):
    // set before any pipeline is made.
    if !t.cells.is_empty() {
        NVF_PLACES_ON.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fnv_world::relocate::install(t);
}

/// The seamless world's drawing: the doorway mask's data each frame, and each mesh tagged
/// with its space (docs/design/seamless-world.md §5).
pub struct SeamlessWorldPlugin;

impl Plugin for SeamlessWorldPlugin {
    fn build(&self, app: &mut App) {
        if fnv_world::relocate::table().is_none_or(|t| t.cells.is_empty()) {
            return;
        }
        app.init_resource::<NvfPlacesData>()
            .add_systems(PostUpdate, (tag_meshes, update_places).after(bevy::transform::TransformSystems::Propagate));
    }
}

/// Game space → Bevy space (`world::game_to_bevy`: a quarter turn about x).
fn g2b(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[2], -p[1])
}

/// The rooms' and doorways' data (Bevy space), from the table; the eye filled in each frame.
fn static_places(t: &Relocation) -> NvfPlaces {
    let mut out = NvfPlaces::default();
    let order = t.room_order();
    let mut rooms = 0;
    for (k, c) in order.iter().enumerate().take(NVF_PLACES_ROOMS) {
        let (Some(pl), Some((lo, hi))) = (t.cells.get(c), t.rooms.get(c)) else { continue };
        let m = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
        let centre = pl.point(m);
        out.rooms[k * 4] = g2b(centre).extend(0.0);
        for a in 0..3 {
            let mut q = m;
            q[a] = hi[a];
            let tip = pl.point(q);
            out.rooms[k * 4 + 1 + a] = g2b([tip[0] - centre[0], tip[1] - centre[1], tip[2] - centre[2]]).extend(0.0);
        }
        rooms = k + 1;
    }
    let mut doors = 0;
    for d in &t.doorways {
        let Some(k) = order.iter().position(|c| *c == d.cell).filter(|&k| k < NVF_PLACES_ROOMS) else { continue };
        if doors == NVF_PLACES_DOORS {
            break;
        }
        let j = doors * 4;
        out.doors[j] = g2b(d.centre).extend(k as f32);
        // w: the frame's depth, how far into the room from the opening the outdoor frame
        // reaches (nvf_places.wesl `nvf_through`).
        out.doors[j + 1] = g2b([d.inward[0], d.inward[1], 0.0]).extend(d.frame_depth);
        // Along the wall: the inward direction turned a quarter.
        out.doors[j + 2] = g2b([d.inward[1] * d.half_width, -d.inward[0] * d.half_width, 0.0]).extend(0.0);
        out.doors[j + 3] = g2b([0.0, 0.0, d.half_height]).extend(0.0);
        doors += 1;
    }
    out.counts = UVec4::new(rooms as u32, doors as u32, 0, 0);
    out
}

/// The mask's data for this frame: the rooms and doorways, the player camera's position and
/// the room it is in.
fn update_places(
    camera: Query<&GlobalTransform, With<crate::fly::FlyCam>>,
    world: Res<crate::world::WorldData>,
    mut data: ResMut<NvfPlacesData>,
    mut fixed: Local<Option<NvfPlaces>>,
) {
    let Some(t) = fnv_world::relocate::table() else { return };
    let base = *fixed.get_or_insert_with(|| static_places(t));
    let Some(cam) = camera.iter().next() else {
        data.0 = NvfPlaces { eye: Vec4::new(0.0, 0.0, 0.0, -1.0), ..base };
        return;
    };
    let e = cam.translation();
    let game = crate::world::bevy_to_game(e);
    let space = if t.world == world.world {
        t.cell_at(game.to_array()).and_then(|c| t.room_order().iter().position(|r| *r == c)).map_or(0.0, |k| k as f32 + 1.0)
    } else {
        0.0
    };
    data.0 = NvfPlaces { eye: e.extend(space), ..base };
}

/// What a reference's meshes are tagged with: its room (2 + index) for a placed interior's
/// fixed things, 1 for the outdoors' fixed things, 0 (its place by where each pixel is) for
/// what moves between them: actors, items, effects.
fn ref_tag(world: &crate::world::WorldData, t: &Relocation, order: &[u32], r: u32) -> u32 {
    let Some(e) = world.index.refs.get(&r) else { return 0 };
    if &e.sig != b"REFR" {
        return 0;
    }
    let Some(base) = fnv_world::placed::placement(world.lo, world.schema, r).and_then(|p| p.base) else { return 0 };
    let fixed = fnv_world::fields::winner(world.lo, base).is_some_and(|(_, rec)| {
        matches!(&rec.header.sig, b"STAT" | b"SCOL" | b"MSTT" | b"ACTI" | b"TACT" | b"CONT" | b"DOOR" | b"FURN" | b"TERM" | b"LIGH" | b"TREE" | b"IDLM" | b"ADDN")
    });
    if !fixed {
        return 0;
    }
    match t.cell_of_ref(r) {
        Some(c) => order.iter().position(|o| *o == c).map_or(0, |k| 2 + k as u32),
        None => 1,
    }
}

/// Tag each new mesh: by the reference it draws ([`ref_tag`]), else as outdoors when it is
/// part of an exterior cell (the landscape, grass), else 0.
#[allow(clippy::type_complexity)]
fn tag_meshes(
    mut commands: Commands,
    new: Query<Entity, (Added<Mesh3d>, Without<bevy::mesh::MeshTag>)>,
    parents: Query<&ChildOf>,
    visuals: Query<&nvf_play::RefVisual>,
    cells: Query<&nvf_play::RenderCell>,
    world: Res<crate::world::WorldData>,
    mut cache: Local<HashMap<u32, u32>>,
    mut order: Local<Vec<u32>>,
) {
    let Some(t) = fnv_world::relocate::table() else { return };
    if order.is_empty() {
        *order = t.room_order();
    }
    for e in &new {
        let mut tag = 0;
        let mut at = e;
        for _ in 0..64 {
            if let Ok(v) = visuals.get(at) {
                tag = *cache.entry(v.0).or_insert_with(|| ref_tag(&world, t, &order, v.0));
                break;
            }
            if let Ok(c) = cells.get(at) {
                tag = u32::from(matches!(c, nvf_play::RenderCell::Exterior { .. }));
                break;
            }
            match parents.get(at) {
                Ok(p) => at = p.parent(),
                Err(_) => break,
            }
        }
        if tag != 0 {
            commands.entity(e).try_insert(bevy::mesh::MeshTag::new(tag));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_anchors() {
        let w = wanted(&["goodsprings".into(), "GSGeneralStore@0x00106373".into(), "Other".into()]);
        assert_eq!(w.len(), GOODSPRINGS.len() + 1);
        let store = w.iter().find(|w| w.cell == "GSGeneralStore").unwrap();
        assert_eq!(store.anchor, Some(0x0010_6373));
        assert!(w.iter().any(|w| w.cell == "Other" && w.anchor.is_none()));
    }
}
