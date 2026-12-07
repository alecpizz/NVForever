// NVForever's seamless world (globals.rs `NvfPlaces`): the placed rooms and their open
// doorways, in Bevy's world space.
struct NvfPlaces {
    // xyz the main camera, w its space (0 outdoors, k + 1 room k; negative: no rooms).
    eye: vec4<f32>,
    // x rooms, y doorways.
    counts: vec4<u32>,
    // Room k: [4k] centre, [4k + 1..4k + 3] half axes.
    rooms: array<vec4<f32>, 64>,
    // Doorway j: [4j] centre (w its room), [4j + 1] normal into the room, [4j + 2] half
    // width, [4j + 3] half height.
    doors: array<vec4<f32>, 128>,
};

struct Globals {
    /// The time since startup in seconds
    /// Wraps to 0 after 1 hour.
    time: f32,
    /// The delta time since the previous frame in seconds
    delta_time: f32,
    /// Frame count since the start of the app.
    /// It wraps to zero when it reaches the maximum value of a u32.
    frame_count: u32,
    @if(SIXTEEN_BYTE_ALIGNMENT)
    // WebGL2 structs must be 16 byte aligned.
    _webgl2_padding: f32,
    nvf_places: NvfPlaces,
};

// The test that reads them: bevy_pbr render/nvf_places.wesl.
