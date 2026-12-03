// The classic look (classic_look.rs): pixel blocks, colour banding, a retro grade and a 4:3
// frame on the finished picture, after the image-space grade. Display (sRGB) values are
// worked on; light over 1 (HDR output, hdr.rs) is kept apart and added back unchanged.
// Engineering choices, not the original game's.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Classic {
    // x: block size in pixels (|x| < 2: none; negative: soft blocks), y: levels per channel (< 2: none),
    // z: grade (0 none, 1 sepia, 2 muted), w: aspect kept (0: the whole screen).
    params: vec4<f32>,
}

@group(0) @binding(0) var screen: texture_2d<f32>;
@group(0) @binding(1) var screen_sampler: sampler;
@group(0) @binding(2) var<uniform> classic: Classic;

// The grade [design, by eye against the reference footage]: how much colour is kept, the
// sepia tint (multiplied into the colour, about neutral at mid grey), the black point and
// how far towards a smooth S-curve the contrast goes.
const SEPIA_KEEP: f32 = 0.30;
const MUTED_KEEP: f32 = 0.45;
const SEPIA_TINT: vec3<f32> = vec3<f32>(1.10, 0.98, 0.80);
// Faded blacks: the darkest display value the grade leaves (the reference's darkest
// tenth sits at 3 to 7 % grey) [design: measured on the user's reference footage].
const BLACK_LIFT: f32 = 0.03;
const S_CURVE: f32 = 0.8;

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(screen));
    let p = floor(in.position.xy);
    let k = classic.params;
    // The 4:3 frame: black outside the kept width, centred.
    if k.w > 0.0 {
        let keep = min(k.w / (dims.x / dims.y), 1.0) * dims.x;
        let left = floor(0.5 * (dims.x - keep));
        if p.x < left || p.x >= left + keep {
            return vec4(0.0, 0.0, 0.0, 1.0);
        }
    }
    // Pixel blocks counted from the screen's centre, each the colour of its centre pixel;
    // soft blocks (a negative size) blend each pixel between its four nearest blocks.
    var src = textureLoad(screen, vec2<i32>(p), 0);
    let block = abs(k.x);
    if block >= 2.0 {
        let centre = floor(0.5 * dims);
        let half = floor(0.5 * block);
        if k.x > 0.0 {
            let q = clamp(floor((p - centre) / block) * block + half + centre, vec2(0.0), dims - 1.0);
            src = textureLoad(screen, vec2<i32>(q), 0);
        } else {
            let g = (p + 0.5 - centre - half - 0.5) / block;
            let g0 = floor(g);
            let f = g - g0;
            let q00 = clamp((g0) * block + half + centre, vec2(0.0), dims - 1.0);
            let q10 = clamp((g0 + vec2(1.0, 0.0)) * block + half + centre, vec2(0.0), dims - 1.0);
            let q01 = clamp((g0 + vec2(0.0, 1.0)) * block + half + centre, vec2(0.0), dims - 1.0);
            let q11 = clamp((g0 + vec2(1.0, 1.0)) * block + half + centre, vec2(0.0), dims - 1.0);
            let top = mix(textureLoad(screen, vec2<i32>(q00), 0), textureLoad(screen, vec2<i32>(q10), 0), f.x);
            let bottom = mix(textureLoad(screen, vec2<i32>(q01), 0), textureLoad(screen, vec2<i32>(q11), 0), f.x);
            src = mix(top, bottom, f.y);
        }
    }
    let lin = max(src.rgb, vec3(0.0));
    let excess = max(lin - vec3(1.0), vec3(0.0));
    var c = to_srgb(min(lin, vec3(1.0)));
    if k.z > 0.5 {
        let lum = dot(c, vec3(0.2126, 0.7152, 0.0722));
        let sepia = k.z < 1.5;
        c = mix(vec3(lum), c, select(MUTED_KEEP, SEPIA_KEEP, sepia));
        if sepia {
            c = c * SEPIA_TINT;
        }
        c = clamp(c, vec3(0.0), vec3(1.0));
        c = mix(c, c * c * (3.0 - 2.0 * c), S_CURVE);
        c = vec3(BLACK_LIFT) + c * (1.0 - BLACK_LIFT);
    }
    // Banding on the lightness, the colour scaled with it: banding each channel apart
    // turned dark near-greys green and purple where their channels rounded apart
    // [observed 2026-12-03: South Vegas ruins, Strong].
    if k.y >= 2.0 {
        let n = k.y - 1.0;
        let lum = max(dot(c, vec3(0.2126, 0.7152, 0.0722)), 1e-4);
        let banded = floor(lum * n + 0.5) / n;
        c = c * (banded / lum);
    }
    return vec4(to_linear(clamp(c, vec3(0.0), vec3(1.0))) + excess, src.a);
}
