//! Interiors placed in a worldspace: NVForever's seamless world, not the original's.
//!
//! In the data every interior cell has coordinates of its own; the 376 interiors of
//! FalloutNV.esm overlap one another and the middle of the Mojave [observed: their
//! references span x −7,040..18,378, y −22,592..16,000]. A load door joins an interior
//! to the outdoors by a teleport (REFR XTEL), and the original shows a loading screen
//! through it [observed: docs/spec-notes/loading-screens.md].
//!
//! The seamless world gives an interior a [`Place`]: a turn about the vertical and a move
//! that put its door on the outdoor door it is entered by, facing the same way in
//! (docs/design/seamless-world.md). Every reader of placed positions applies it:
//! [`crate::placed::placement`], the simulation's reference table, the navmeshes and the
//! doors' destinations ([`teleport`]). So an interior is drawn, collided and walked where
//! its building stands, in the worldspace's own space, while its references keep their
//! cell: scripts asking "is the player in the saloon" still have the saloon.
//!
//! A pair of doors that a place joins (each door at the other's doorway, [`Relocation`]
//! `joined`) leads nowhere any more: walking through the doorway is walking in, so both
//! doors are left out (read as initially disabled, with no enable parent).
//!
//! The table is built once at start ([`Relocation::build`]) and installed for the
//! process ([`install`]); with none installed every function here is the identity.

use crate::fields::{num, vec3, winner, Fields};
use crate::index::WorldIndex;
use crate::transform::{axis, mul, ref_angles, ref_rotation};
use fnv_esm::{LoadOrder, Schema};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Where an interior is put in a worldspace: points are turned by `turn` (radians, the
/// way a reference's z angle turns: clockwise seen from above) about `from`, then moved
/// so `from` lands on `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The worldspace it is put in (FormID).
    pub world: u32,
    pub turn: f32,
    /// The interior's door (its bounds' centre), interior coordinates.
    pub from: [f32; 3],
    /// The outdoor door it is put on (its bounds' centre), worldspace coordinates.
    pub to: [f32; 3],
}

impl Place {
    /// An interior point in the worldspace.
    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let (s, c) = self.turn.sin_cos();
        let (dx, dy) = (p[0] - self.from[0], p[1] - self.from[1]);
        [dx * c + dy * s + self.to[0], -dx * s + dy * c + self.to[1], p[2] - self.from[2] + self.to[2]]
    }

    /// A worldspace point back in the interior's own coordinates ([`Self::point`]'s
    /// inverse).
    pub fn local(&self, p: [f32; 3]) -> [f32; 3] {
        let (s, c) = self.turn.sin_cos();
        let (dx, dy) = (p[0] - self.to[0], p[1] - self.to[1]);
        [dx * c - dy * s + self.from[0], dx * s + dy * c + self.from[1], p[2] - self.to[2] + self.from[2]]
    }

    /// A reference's stored angles (x, y, z radians) once placed.
    pub fn angles(&self, a: [f32; 3]) -> [f32; 3] {
        if a[0] == 0.0 && a[1] == 0.0 {
            return [0.0, 0.0, a[2] + self.turn];
        }
        // M = Rx(-x) Ry(-y) Rz(-z) (crate::transform): the turn goes on the left.
        ref_angles(&mul(&axis(2, -self.turn), &ref_rotation(a)))
    }

    /// A heading in degrees (compass, clockwise) once placed.
    pub fn heading_deg(&self, h: f32) -> f32 {
        (h + self.turn.to_degrees()).rem_euclid(360.0)
    }
}

/// The interiors placed in one worldspace.
#[derive(Debug, Clone, Default)]
pub struct Relocation {
    pub world: u32,
    /// Placed interior cells.
    pub cells: HashMap<u32, Place>,
    /// Every reference (and navmesh) of a placed cell, to its cell.
    refs: HashMap<u32, u32>,
    /// Each placed cell's room: a box in its own coordinates (min, max) round where its
    /// references stand ([`Self::build`]); standing in it is being in the cell.
    pub rooms: HashMap<u32, ([f32; 3], [f32; 3])>,
    /// The open doorways of the joined door pairs.
    pub doorways: Vec<Doorway>,
    /// Load doors whose two sides a place puts at one doorway: both are left out.
    pub joined: HashSet<u32>,
    /// What [`Self::build`] did, one line per interior (for the log).
    pub report: Vec<String>,
}

/// Door pairs within this distance (units) and turn of each other once placed are one
/// doorway [design: door models' origins differ by up to about 100 units from the
/// doorway's middle; the bounds' centres agree within a few tens on Goodsprings' doors].
const JOIN_DISTANCE: f32 = 160.0;
const JOIN_TURN_DEG: f32 = 12.0;

/// A load door: where it stands (its bounds' centre) and its teleport's destination door
/// and arrival heading.
struct LoadDoor {
    id: u32,
    centre: [f32; 3],
    to_door: u32,
    arrival_rz: f32,
    /// Half the door's width and height (its bounds, scaled).
    half: [f32; 2],
}

/// An open doorway between the worldspace and a placed room: at the outdoor door's
/// bounds' centre, facing into the room, the door's size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Doorway {
    pub cell: u32,
    /// Worldspace coordinates.
    pub centre: [f32; 3],
    /// Unit horizontal direction into the room (x, y).
    pub inward: [f32; 2],
    pub half_width: f32,
    pub half_height: f32,
    /// How far into the room from the opening the building's frame reaches.
    pub frame_depth: f32,
}

/// How far a doorway's opening reaches past its door's bounds (units) [design: a door
/// stands in its frame with a few units round it].
const DOORWAY_MARGIN: f32 = 6.0;

/// How far in front of its door's centre a doorway's opening is (units) [hypothesis: the
/// frame's depth; tuned on Goodsprings' saloon].
const DOORWAY_FRONT: f32 = 24.0;

fn load_door(lo: &LoadOrder, schema: &Schema, id: u32) -> Option<LoadDoor> {
    let (pi, r) = winner(lo, id)?;
    let f = Fields::new(r, pi, schema).ok()?;
    let x = f.get(b"XTEL")?;
    let to_door = crate::fields::global(lo, pi, crate::fields::formid_of(x.get("door")?)?)?;
    let arrival_rz = num(x.get("pos_rot")?.get("rotation_radians")?, "z")? as f32;
    let d = f.get(b"DATA")?;
    let pos = d.get("position").and_then(vec3)?;
    let rot = d.get("rotation_radians").and_then(vec3)?;
    let scale = f.get(b"XSCL").and_then(|v| v.as_f64()).map_or(1.0, |v| v as f32);
    let base = f.formid(b"NAME", lo)?;
    let bounds = crate::placed::base_object(lo, schema, base).and_then(|b| b.bounds);
    let mid = bounds.map_or([0.0; 3], |(a, b)| [(a[0] + b[0]) * 0.5 * scale, (a[1] + b[1]) * 0.5 * scale, (a[2] + b[2]) * 0.5 * scale]);
    // The slab is thin across: its width is the larger of its two horizontal extents.
    let half = bounds.map_or([48.0, 100.0], |(a, b)| [(b[0] - a[0]).max(b[1] - a[1]) * 0.5 * scale, (b[2] - a[2]) * 0.5 * scale]);
    let m = ref_rotation(rot);
    let centre = [
        pos[0] + m[0] * mid[0] + m[1] * mid[1] + m[2] * mid[2],
        pos[1] + m[3] * mid[0] + m[4] * mid[1] + m[5] * mid[2],
        pos[2] + m[6] * mid[0] + m[7] * mid[1] + m[8] * mid[2],
    ];
    Some(LoadDoor { id, centre, to_door, arrival_rz, half })
}

/// The room a placed cell's references stand in: per axis the 2nd to 98th percentile of
/// their positions (an interior cell keeps markers and holding spots far from its rooms
/// [hypothesis: a few references per cell, to be measured]), widened by [`ROOM_MARGIN`]
/// across (a wall's origin is in its middle, half a piece in from the room's edge) and
/// from a little under the floor to over the ceiling.
fn room_of(at: &[[f32; 3]]) -> Option<([f32; 3], [f32; 3])> {
    if at.len() < 8 {
        return None;
    }
    let mut lo = [0.0; 3];
    let mut hi = [0.0; 3];
    for i in 0..3 {
        let mut v: Vec<f32> = at.iter().map(|p| p[i]).collect();
        v.sort_by(f32::total_cmp);
        let q = |f: f32| v[((v.len() - 1) as f32 * f).round() as usize];
        let m = if i == 2 { 64.0 } else { ROOM_MARGIN };
        lo[i] = q(0.02) - m;
        hi[i] = q(0.98) + m;
    }
    Some((lo, hi))
}

/// How far a room reaches past its references' positions, across (units) [design: about
/// half a wall piece].
const ROOM_MARGIN: f32 = 96.0;

fn angle_gap_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).to_degrees().rem_euclid(360.0);
    d.min(360.0 - d)
}

/// One interior's wish: its cell's Editor ID, and optionally the outdoor door to put it
/// on (load-order FormID) when it has several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub cell: String,
    pub anchor: Option<u32>,
}

impl Relocation {
    /// Place each `wanted` interior of `world` by its load doors into that worldspace:
    /// on its anchor door's pair (the one named, else the one with the lowest FormID),
    /// turned so that walking in through the outdoor door is walking in through the
    /// interior's (the arrival headings of the two teleports, XTEL, face away from each
    /// other across the doorway [observed: Goodsprings' doors, docs/design/seamless-doors.md
    /// §4 "Frames"]). Its other door pairs that land at one doorway are joined too; those
    /// that do not stay load doors. Interiors with no load door into `world` are left
    /// where they are (reported).
    pub fn build(lo: &LoadOrder, schema: &Schema, index: &WorldIndex, world: u32, wanted: &[Wanted]) -> Relocation {
        let mut out = Relocation { world, ..Default::default() };
        let world_cell = |c: u32| index.cells.get(&c).is_some_and(|c| c.world == Some(world));
        for w in wanted {
            let Some(cell) = index.cell_by_name(&w.cell).filter(|c| c.is_interior()) else {
                out.report.push(format!("{}: no such interior", w.cell));
                continue;
            };
            // (interior door, outdoor door) pairs.
            let mut pairs: Vec<(LoadDoor, LoadDoor)> = cell
                .refs
                .iter()
                .filter(|r| index.refs.get(r).is_some_and(|e| &e.sig == b"REFR"))
                .filter_map(|&r| load_door(lo, schema, r))
                .filter(|d| index.refs.get(&d.to_door).is_some_and(|e| world_cell(e.cell)))
                .filter_map(|inner| Some((load_door(lo, schema, inner.to_door)?, inner)))
                .map(|(outer, inner)| (inner, outer))
                .filter(|(inner, outer)| outer.to_door == inner.id)
                .collect();
            pairs.sort_by_key(|(_, o)| o.id);
            let anchor = match w.anchor {
                Some(a) => pairs.iter().position(|(_, o)| o.id == a),
                None => (!pairs.is_empty()).then_some(0),
            };
            let Some(anchor) = anchor else {
                out.report.push(format!("{}: no load door into the worldspace{}", w.cell, w.anchor.map_or(String::new(), |a| format!(" (anchor {a:08X} not one of its doors)"))));
                continue;
            };
            let (ai, ao) = &pairs[anchor];
            // Inward, inside: the way the arrival into the interior faces (the outdoor
            // door's XTEL, interior coordinates); outside: the opposite of the way the
            // arrival out faces (the interior door's XTEL, worldspace coordinates). The
            // turn takes the one onto the other.
            let place = Place { world, turn: ai.arrival_rz + std::f32::consts::PI - ao.arrival_rz, from: ai.centre, to: ao.centre };
            let place = Place { turn: place.turn.rem_euclid(std::f32::consts::TAU), ..place };
            let mut joined = 0;
            let mut apart = Vec::new();
            for (inner, outer) in &pairs {
                let at = place.point(inner.centre);
                let gap = ((at[0] - outer.centre[0]).powi(2) + (at[1] - outer.centre[1]).powi(2) + (at[2] - outer.centre[2]).powi(2)).sqrt();
                let turn_gap = angle_gap_deg(inner.arrival_rz + std::f32::consts::PI - outer.arrival_rz, place.turn);
                if gap <= JOIN_DISTANCE && turn_gap <= JOIN_TURN_DEG {
                    out.joined.insert(inner.id);
                    out.joined.insert(outer.id);
                    // Into the room: the opposite of the way out (the interior door's XTEL).
                    let h = inner.arrival_rz + std::f32::consts::PI;
                    let inward = [h.sin(), h.cos()];
                    out.doorways.push(Doorway {
                        cell: cell.form_id,
                        // At the front of the frame: a building's shell backs its door with
                        // a surface a few units behind it [observed: GS saloon].
                        centre: [outer.centre[0] - inward[0] * DOORWAY_FRONT, outer.centre[1] - inward[1] * DOORWAY_FRONT, outer.centre[2]],
                        inward,
                        half_width: outer.half[0] + DOORWAY_MARGIN,
                        half_height: outer.half[1] + DOORWAY_MARGIN,
                        frame_depth: DOORWAY_FRONT * 2.0,
                    });
                    joined += 1;
                } else {
                    apart.push(format!("{:08X} {gap:.0} units, {turn_gap:.0} deg", outer.id));
                }
            }
            out.report.push(format!(
                "{}: on door {:08X} at {:.0},{:.0},{:.0}, turned {:.1} deg, {} of {} door(s) joined{}",
                w.cell,
                ao.id,
                ao.centre[0],
                ao.centre[1],
                ao.centre[2],
                place.turn.to_degrees(),
                joined,
                pairs.len(),
                if apart.is_empty() { String::new() } else { format!("; apart: {}", apart.join(", ")) }
            ));
            // Placed references only: a navmesh is placed by its cell (fnv_nav), and a
            // NAVM's DATA is no position.
            let mut at: Vec<[f32; 3]> = Vec::new();
            for &r in cell.refs.iter().filter(|r| index.refs.get(r).is_some_and(|e| &e.sig != b"NAVM" && &e.sig != b"LAND")) {
                out.refs.insert(r, cell.form_id);
                // Read before the table is installed: the cell's own coordinates.
                if let Some(p) = crate::placed::placement(lo, schema, r).filter(|p| !p.deleted()) {
                    at.push(p.position);
                }
            }
            if let Some(mut room) = room_of(&at) {
                // Out to its doorways' openings: a room's things stand back from its door,
                // and the box would end short of it (the camera between, judged outdoors).
                for d in out.doorways.iter().filter(|d| d.cell == cell.form_id) {
                    let l = place.local(d.centre);
                    for (i, v) in l.iter().enumerate().take(2) {
                        room.0[i] = room.0[i].min(v - d.half_width);
                        room.1[i] = room.1[i].max(v + d.half_width);
                    }
                }
                out.rooms.insert(cell.form_id, room);
            }
            out.cells.insert(cell.form_id, place);
        }
        out
    }

    pub fn of_cell(&self, cell: u32) -> Option<&Place> {
        self.cells.get(&cell)
    }

    pub fn of_ref(&self, r: u32) -> Option<&Place> {
        self.cells.get(self.refs.get(&r)?)
    }

    /// The placed cell of reference `r`.
    pub fn cell_of_ref(&self, r: u32) -> Option<u32> {
        self.refs.get(&r).copied()
    }

    /// The placed cell whose room holds worldspace point `p`, if any.
    ///
    /// In its box and on the room's side of each of its doorways: a box reaches past the
    /// walls (its margin), so a porch in front of a doorway would be in it otherwise.
    /// The shaders' `nvf_room_at` (bevy_pbr render/nvf_places.wesl) is the same test.
    pub fn cell_at(&self, p: [f32; 3]) -> Option<u32> {
        self.rooms
            .iter()
            .filter(|(c, (lo, hi))| {
                let Some(pl) = self.cells.get(c) else { return false };
                let l = pl.local(p);
                (0..3).all(|i| l[i] >= lo[i] && l[i] <= hi[i])
                    && self.doorways.iter().filter(|d| d.cell == **c).all(|d| (p[0] - d.centre[0]) * d.inward[0] + (p[1] - d.centre[1]) * d.inward[1] >= -2.0)
            })
            .map(|(&c, _)| c)
            .min()
    }

    /// The placed cells in a fixed order (by FormID): a room's index in the shaders' data.
    pub fn room_order(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.cells.keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// Every reference of the placed cells, with its cell.
    pub fn refs(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.refs.iter().map(|(&r, &c)| (r, c))
    }
}

static TABLE: OnceLock<Relocation> = OnceLock::new();

/// Make `r` the process's table (once; later calls are ignored and return false).
pub fn install(r: Relocation) -> bool {
    TABLE.set(r).is_ok()
}

pub fn table() -> Option<&'static Relocation> {
    TABLE.get()
}

/// The place of reference `r`'s cell, when it is a placed interior's.
pub fn of_ref(r: u32) -> Option<&'static Place> {
    table()?.of_ref(r)
}

/// The place of cell `c`, when it is a placed interior.
pub fn of_cell(c: u32) -> Option<&'static Place> {
    table()?.of_cell(c)
}

/// Whether door `r` is one side of a doorway a place joined (left out).
pub fn joined(r: u32) -> bool {
    table().is_some_and(|t| t.joined.contains(&r))
}

/// A teleport's arrival (XTEL position and z angle, in its destination door's cell)
/// where it is drawn: placed with the destination door's cell.
pub fn teleport(to_door: u32, pos: [f32; 3], rot_z: f32) -> ([f32; 3], f32) {
    match of_ref(to_door) {
        Some(p) => (p.point(pos), rot_z + p.turn),
        None => (pos, rot_z),
    }
}

/// The placed interiors' references in worldspace `world`, by the grid square they stand
/// in, for the loaders that take a square's references from its cell and the
/// worldspace's persistent ones standing in it (the renderer, physics).
pub fn grid_refs(lo: &LoadOrder, schema: &Schema, world: u32) -> Vec<((i32, i32), u32)> {
    let Some(t) = table().filter(|t| t.world == world) else { return Vec::new() };
    let mut v: Vec<((i32, i32), u32)> = t
        .refs()
        .filter_map(|(r, _)| {
            let p = crate::placed::placement(lo, schema, r)?;
            Some((crate::cell_of(p.position[0], p.position[1]), r))
        })
        .collect();
    v.sort_unstable();
    v
}

/// The placed interior the point `p` of worldspace `world` stands in, if any.
pub fn cell_at(world: u32, p: [f32; 3]) -> Option<u32> {
    table().filter(|t| t.world == world)?.cell_at(p)
}

/// The worldspace a cell is drawn in: its own, or the one a place puts it in.
pub fn world_of(index: &WorldIndex, cell: u32) -> Option<u32> {
    of_cell(cell).map(|p| p.world).or_else(|| index.cells.get(&cell)?.world)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-2)
    }

    #[test]
    fn point_and_local_are_inverse() {
        let p = Place { world: 1, turn: 1.1, from: [10.0, -20.0, 5.0], to: [-60_000.0, 2_000.0, 8_000.0] };
        let a = [123.0, 456.0, -7.0];
        assert!(close(p.local(p.point(a)), a));
        assert!(close(p.point(p.from), p.to));
    }

    #[test]
    fn a_quarter_turn_is_clockwise_like_a_heading() {
        // Heading 0 faces +y; a reference turned by +90 degrees faces +x. A point one
        // unit along +y from `from` lands one unit along +x from `to`.
        let p = Place { world: 1, turn: std::f32::consts::FRAC_PI_2, from: [0.0; 3], to: [100.0, 0.0, 0.0] };
        assert!(close(p.point([0.0, 1.0, 0.0]), [101.0, 0.0, 0.0]));
        assert_eq!(p.angles([0.0, 0.0, 0.25]), [0.0, 0.0, 0.25 + std::f32::consts::FRAC_PI_2]);
    }

    #[test]
    fn tilted_angles_turn_with_the_place() {
        let p = Place { world: 1, turn: 0.7, from: [0.0; 3], to: [0.0; 3] };
        let a = [0.3, -0.2, 1.0];
        let want = mul(&axis(2, -0.7), &ref_rotation(a));
        assert!(crate::transform::max_diff(&ref_rotation(p.angles(a)), &want) < 1e-5);
        // A reference's own axes are carried as its position is: its local +y, once
        // placed, is the placed point one unit along it.
        let m = ref_rotation(a);
        let tip = p.point([m[1], m[4], m[7]]);
        let mp = ref_rotation(p.angles(a));
        assert!(close(tip, [mp[1], mp[4], mp[7]]));
    }
}
