//! The pipeline seed scan (nvforever `pipeline_seed.rs`): for one model file, a signature
//! of each drawn shape made of what the loader reads from the file that can change the
//! render pipeline the shape is drawn with, so that one model per signature can be drawn
//! unseen and its pipelines compiled before the game needs them.
//!
//! What is in a signature: the shape's properties as the loader reads them
//! ([`shape_props`]: the alpha property's flags, the shader flags it turns into decal,
//! refraction, skin, hair, eye, unlit, depth write, the env map, the stencil's sides), which
//! texture slots are named, and which vertex arrays the shape stores (UVs, colours, normals,
//! a skin). It is finer than the pipeline key [design]: two shapes with one signature may
//! still differ in what only their textures decide (an opaque base texture drawing a
//! blended shape opaque, a normal map that fails to load), which the seed covers by keeping
//! more than one model per signature. It reads no texture, builds no mesh, makes no handle.

use super::*;
use std::hash::{Hash, Hasher};

/// The signature of each shape of the model in `bytes` that the loader would draw (helper
/// geometry left out), in file order; empty for a file that does not parse.
pub fn shape_signatures(bytes: &[u8], schema: &fnv_nif::Schema) -> Vec<u64> {
    crate::guard::guarded(|| Ok::<_, String>(signatures(bytes, schema))).unwrap_or_default()
}

fn signatures(bytes: &[u8], schema: &fnv_nif::Schema) -> Vec<u64> {
    let Ok(file) = NifFile::parse(bytes, Some(schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let shaded = shaded_model(&file, &dec);
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        let Ok(shape) = &dec.blocks[o.block] else { continue };
        let Some(data) = shape.block_ref("data").and_then(|r| dec.get(r)) else { continue };
        let props = shape_props(&file, &dec, o, &by_block);
        if props.is_helper(shaded) {
            continue;
        }
        let md = mesh_data(data);
        if md.positions.is_empty() || md.triangles.is_empty() {
            continue;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // The alpha property's flags without its test threshold (a uniform).
        props.alpha.map(|(flags, _)| flags).hash(&mut h);
        props.material_alpha.is_some_and(|a| a < 1.0).hash(&mut h);
        (props.vertex_alpha, props.vertex_faded, props.shadow_patch, props.double_sided).hash(&mut h);
        props.stencil_draw_mode.hash(&mut h);
        (props.unlit, props.hair, props.skin, props.eye, props.decal, props.refraction.is_some()).hash(&mut h);
        (props.z_write, props.lod_building, props.parallax, props.glow.is_some(), props.specular).hash(&mut h);
        (props.dynamic_alpha, props.shader_texture, props.falloff.is_some(), props.external_emittance).hash(&mut h);
        (props.alpha_gated, props.vertex_colors_tint).hash(&mut h);
        props.env.map(|e| e.window).hash(&mut h);
        let slots: u32 = props.textures.iter().take(32).enumerate().filter(|(_, t)| !t.trim().is_empty()).fold(0, |m, (i, _)| m | 1 << i);
        slots.hash(&mut h);
        let uv = md.uv_sets.first().is_some_and(|s| s.len() == md.positions.len());
        let colours = md.colors.len() == md.positions.len();
        let colour_alpha = colours && md.colors.iter().any(|c| c[3] < 1.0);
        let skinned = shape.block_ref("skin_instance").is_some();
        (uv, colours, colour_alpha, !md.normals.is_empty(), !md.tangents.is_empty(), skinned).hash(&mut h);
        out.push(h.finish());
    }
    out
}
