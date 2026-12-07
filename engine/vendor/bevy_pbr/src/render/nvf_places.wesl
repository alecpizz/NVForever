// NVForever's seamless world (bevy_render globals.rs `NvfPlaces`; nvforever
// docs/design/seamless-world.md §5): the doorway mask every mesh shader of a camera applies.
// Interiors stand where their buildings do; a pixel is drawn if it is in the camera's space
// (outdoors or one room) and not seen through a doorway, or in the other space and seen
// through one. The data is in the globals, which the prepass binds at 1 and the main pass at 11.

@if(PREPASS_PIPELINE) import package::prepass::bindings::prepass_globals;
@if(!PREPASS_PIPELINE) import package::render::mesh_view_bindings::globals;
import package::render::mesh_view_bindings::view;
import package::render::mesh_functions::get_tag;

// The mask for a mesh fragment at `world_position` of instance `instance_index` (its tag):
// discarded where the view does not show it. Call where the shader may discard.
fn nvf_place_mask(world_position: vec3<f32>, instance_index: u32) {
    if !nvf_place_visible(view.world_position, world_position, get_tag(instance_index)) {
        discard;
    }
}

fn nvf_eye() -> vec4<f32> {
    @if(PREPASS_PIPELINE) { return prepass_globals.nvf_places.eye; }
    @if(!PREPASS_PIPELINE) { return globals.nvf_places.eye; }
}
fn nvf_counts() -> vec4<u32> {
    @if(PREPASS_PIPELINE) { return prepass_globals.nvf_places.counts; }
    @if(!PREPASS_PIPELINE) { return globals.nvf_places.counts; }
}
fn nvf_room(i: u32) -> vec4<f32> {
    @if(PREPASS_PIPELINE) { return prepass_globals.nvf_places.rooms[i]; }
    @if(!PREPASS_PIPELINE) { return globals.nvf_places.rooms[i]; }
}
fn nvf_door(i: u32) -> vec4<f32> {
    @if(PREPASS_PIPELINE) { return prepass_globals.nvf_places.doors[i]; }
    @if(!PREPASS_PIPELINE) { return globals.nvf_places.doors[i]; }
}

// A point's room: the first whose box holds it and which it is on the inner side of every
// doorway of; -1 outdoors.
fn nvf_room_at(p: vec3<f32>) -> i32 {
    let counts = nvf_counts();
    for (var k = 0u; k < counts.x; k++) {
        let d = p - nvf_room(k * 4u).xyz;
        var inside = true;
        for (var a = 1u; a < 4u; a++) {
            let h = nvf_room(k * 4u + a).xyz;
            if abs(dot(d, h)) > dot(h, h) {
                inside = false;
            }
        }
        for (var j = 0u; j < counts.y; j++) {
            let c = nvf_door(j * 4u);
            if u32(c.w) == k && dot(p - c.xyz, nvf_door(j * 4u + 1u).xyz) < -2.0 {
                inside = false;
            }
        }
        if inside {
            return i32(k);
        }
    }
    return -1;
}

// Whether the line from the eye `e` to `p` passes through an open doorway of room `room`.
// `frame`: the eye is in the room and `p` outdoors; then the line may reach the opening past
// `p`, for a `p` in the doorway's frame (on the room's side of its plane, within the frame's
// depth: the door's [4j + 1].w): the frame stands between the room's door and the opening.
fn nvf_through(e: vec3<f32>, p: vec3<f32>, room: i32, frame: bool) -> bool {
    let counts = nvf_counts();
    for (var j = 0u; j < counts.y; j++) {
        let c = nvf_door(j * 4u);
        if i32(c.w) != room {
            continue;
        }
        let nd = nvf_door(j * 4u + 1u);
        let n = nd.xyz;
        let se = dot(e - c.xyz, n);
        let sp = dot(p - c.xyz, n);
        if se * sp >= 0.0 && !(frame && se > 0.0 && sp < se && sp < nd.w) {
            continue;
        }
        let x = e + (p - e) * (se / (se - sp)) - c.xyz;
        let u = nvf_door(j * 4u + 2u).xyz;
        let v = nvf_door(j * 4u + 3u).xyz;
        // From the room the opening reaches the frame's depth further round: the room's own
        // door may be wider than the building's, and its walls hide what is past it.
        let grow = select(0.0, nd.w, frame);
        if abs(dot(x, u)) <= dot(u, u) + grow * length(u) && abs(dot(x, v)) <= dot(v, v) + grow * length(v) {
            return true;
        }
    }
    return false;
}

// Whether a mesh's pixel at world position `p` is drawn in the view at `view_pos`, by its
// mesh tag: 0 its room by where it is (actors, items, effects), 1 outdoors, 2 + k room k,
// any other tag (placed water's reference) drawn as ever. Only the main camera's view is
// masked: shadow maps and other cameras draw everything.
fn nvf_place_visible(view_pos: vec3<f32>, p: vec3<f32>, tag: u32) -> bool {
    let eye = nvf_eye();
    if eye.w < 0.0 || distance(view_pos, eye.xyz) > 1.0 {
        return true;
    }
    let rooms = nvf_counts().x;
    var f: i32;
    if tag == 0u {
        f = nvf_room_at(p);
    } else if tag == 1u {
        f = -1;
    } else if tag < 2u + rooms {
        f = i32(tag) - 2;
    } else {
        return true;
    }
    let cam = i32(eye.w) - 1;
    if f == cam {
        if cam >= 0 {
            return !nvf_through(view_pos, p, cam, false);
        }
        for (var k = 0; k < i32(rooms); k++) {
            if nvf_through(view_pos, p, k, false) {
                return false;
            }
        }
        return true;
    }
    if cam < 0 {
        return nvf_through(view_pos, p, f, false);
    }
    if f < 0 {
        return nvf_through(view_pos, p, cam, true);
    }
    return false;
}
