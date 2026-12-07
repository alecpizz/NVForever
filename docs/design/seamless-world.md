# Seamless world

NVForever's own feature, not the original's: through a load door the original always shows
a loading screen [observed: docs/spec-notes/loading-screens.md]. With `--seamless-world`
(off by default) an interior stands where its building does in the worldspace, and the
player walks in through the doorway: no fade, no loading screen, no second space. Prototype
on Goodsprings (`--seamless-world goodsprings`), branch `feat/seamless-world`, fork only.

It follows the portal prototype (`feat/seamless-doors`, docs/design/seamless-doors.md on
that branch), which kept the two places in two coordinate systems and drew one into the
other through the doorway: every system then needed its own bridge across the doorway
(projectiles, aiming, detection, the sky, the door, actors coming through), and each bridge
was one more seam. Here there is one space.

## 1. Do interiors fit their buildings?

Each interior of FalloutNV.esm put on its outdoor door (its door's centre on the outdoor
door's, turned so the way in is the way in), measured against the largest model round the
outdoor door (the building's shell) [observed 2026-12-06, a scratch measure: model bounds
from `fnvtool nif scene` without node transforms, the shell guessed, so single results can
be wrong; the counts are the point]:

| | |
|---|---|
| outdoor → interior door pairs (WastelandNV) | 322 |
| with a building round the door (the rest: caves, vaults, hatches) | 209 |
| fit inside the building at 1.0× / 1.1× / 1.25× / 1.5× its size | 23 % / 33 % / 45 % / 61 % |
| interiors entered by two or more outdoor doors whose doors all put it in one place | 18 of 51 (about 10 more within a few hundred units) |

Goodsprings' buildings fit at 1.0–1.2× (the Prospector Saloon 1.03–1.09, Doc Mitchell's
1.0, the general store 1.15). Unlike Skyrim, whose interiors are 1.5–1.8× their buildings
(the Skyrim in Unity project scaled its whole world 1.5× for that), New Vegas needs no
scaling of the world. About 23 interiors have doors that no single place satisfies (Hoover
Dam's towers and checkpoint, the Vegas sewers, Vault 34, HELIOS One, the Nellis tunnel):
they keep their load doors.

## 2. How it works

- **The table** (`fnv_world::relocate`): for each interior asked for, its load doors into
  the worldspace; the one with the lowest FormID, or the one named
  (`--seamless-world Cell@DoorFormID`), anchors a `Place`: a turn about the vertical and a
  move that put the interior's door (its bounds' centre) on the outdoor door's, turned so
  that the arrival headings of the two teleports (XTEL) face away from each other across
  the doorway. Its other door pairs that land within 160 units and 12° of each other are
  joined as well; the rest stay load doors. Built once at start, installed for the process.
- **Every reader of positions applies it**: `fnv_world::placed::placement` (the renderer,
  physics, rooms, lights), the simulation's reference table (`fnv_sim::refs`, positions and
  the teleports' arrivals), the navmeshes (`fnv_nav::record`: vertices) and the nav graph's
  door teleports. So the saloon's chairs, Sunny Smiles and its navmesh all stand in
  Goodsprings, at the saloon.
- **Cells keep their identity.** A reference of the saloon is in the saloon still: `GetInCell`,
  ownership, `IsInInterior`, quest conditions see what they always saw. The player is in a
  placed interior while standing in its room: a box round its references in its own axes
  (2nd–98th percentile, 96 units more across), `relocate::cell_at`; physics and drawing
  stay outdoors. Placed interiors load with the squares round their door
  (`fnv_game::Game::cells_around`).
- **Loading**: the placed interiors' references are added to the grid squares they stand in,
  beside the worldspace's persistent references, for the renderer
  (`WorldData::set_world`) and physics (`PhysState::set_world`); everything that takes a
  square's references (residents, rooms, distant lights, read-ahead) takes them too.
- **Doors**: both doors of a joined doorway are left out (read as initially disabled, no
  enable parent): the doorway is open. A travel into a placed interior (a door not joined, a
  script's MoveTo to one of its markers) is a travel outdoors (`nvf_play::loading::placed`).
- **NPCs through a doorway**: a joined door stays a way through in the nav graph (not
  counted disabled), and a walker at its edge walks on onto the next leg instead of stopping,
  facing the door and appearing at the far side (`fnv_nav::follow`, `residents.rs`)
  [observed 2026-12-06: `--npc-travel` Sunny Smiles out of the saloon to the porch and back
  in, seen through the doorway from the porch].
- **AI**: a placed interior's space is its worldspace (`fnv_ai::goal::space_of_cell`, the nav
  graph, `nav::space_of_cell`); an actor walking in a placed room is in that interior
  (`cell_of_place`).

## 3. Not done (the prototype's list)

- Lighting: a placed interior is lit by the sky as the outdoors are; its own lighting
  (XCLL, the lighting template, fog, image space) inside its room, and the sun kept out, is
  next.
- The landscape under a building with a floor below the ground pokes through it: a cut-out
  of the landscape (drawn and collided) inside each room.
- Doors: joined doors are gone, not open; a door that swings (as the portal prototype did)
  is wanted.
- Collision: the outdoor shell's walls still collide inside the room (and the room's walls
  outside it) where the two poke through each other; drawing is exclusive (§5), collision
  is not yet.
- Saves: references of placed interiors are saved where they stand in the worldspace; a game
  saved with the switch on and loaded with it off has them out of place.
- `GetPos`/`SetPos` of a placed interior's references give worldspace coordinates; scripts
  that write interior coordinates (none known in Goodsprings) would need them turned back
  (`Place::local`).
- Interiors entered from interiors (a building's upper floor), other worldspaces (the
  Strip, Freeside) and interiors not in the table keep their load doors.
- Drawing cost: a placed interior is drawn whenever its square is; hiding it unless the
  camera is in it or sees into it (portal culling, not portal drawing) is wanted for towns
  with many interiors.

## 4. Manual authoring

The places themselves come from the data (the door pairs); nothing is drawn or built by
hand. What a hand decides, per building, in the table:

- which interiors are placed at all (the ones that fit, §1);
- the anchor door of one with several doors that disagree;
- later, small moves where an interior's wall shows through its building, and the hinge of
  a door that swings.

## 5. Drawing: the doorway mask

The first try drew everything at once and was unplayable: a building's outdoor shell and its
interior are separate models that only roughly agree, so walls poked through each other,
doors were missing and nothing showed through the shell's dark door backing. Drawing is now
exclusive, as in the original where the two are never seen together:

- **Spaces.** Every mesh is tagged (`seamless_world::tag_meshes`, Bevy's `MeshTag`): 1 the
  outdoors' fixed things and the landscape, 2 + k room k's fixed things, 0 what moves
  between them (actors, items, effects), whose space is where each pixel stands. Placed
  water keeps its own tag and is always drawn.
- **Rooms and doorways.** A room is its box (§2, stretched out to its doorways) less what
  lies on the outer side of any of its doorways; a doorway is a rectangle the size of the
  outdoor door (6 units more round it) 24 units in front of its centre [hypothesis: the
  frame's depth; the saloon's shell backs its door a few units behind it].
- **The test**, per pixel (bevy_pbr `render/nvf_places.wesl`): drawn if the pixel is in the
  camera's space and the line to it does not pass through a doorway, or in the space on the
  other side of a doorway and the line passes through it. From a room, outdoor pixels within
  48 units of the doorway count as seen through it if the line reaches the opening past
  them, and the opening is 48 units larger round: the room's own door frame stands between
  and may be wider than the building's. The camera's space is worked out on the CPU each
  frame (`relocate::Relocation::cell_at`, the same test). Shadow maps and other cameras are
  not masked: the shell's shadow falls into the room as a roof's would.
- **Passes.** The main pass and the camera's depth prepass both discard (the prepass gets a
  fragment stage for it even depth-only); nvf-assets' NIF shaders, Bevy's prepass, terrain,
  grass and trees call it.

[observed 2026-12-06, the saloon alone, fly camera screenshots] From the porch the doorway
shows the saloon's room (Trudy, the pool table); from inside, the walls are the interior's
only and the doorway shows Goodsprings; at the doorway itself both sides are whole.
