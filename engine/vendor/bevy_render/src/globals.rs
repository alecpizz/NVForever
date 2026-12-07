use crate::{
    extract_resource::ExtractResource,
    render_resource::{ShaderType, UniformBuffer},
    renderer::{RenderDevice, RenderQueue},
    Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderSystems,
};
use bevy_app::{App, Plugin};
use bevy_diagnostic::FrameCount;
use bevy_ecs::prelude::*;
use bevy_reflect::prelude::*;
use bevy_shader::load_shader_library;
use bevy_time::Time;

pub struct GlobalsPlugin;

impl Plugin for GlobalsPlugin {
    fn build(&self, app: &mut App) {
        load_shader_library!(app, "globals.wesl");
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .init_gpu_resource::<GlobalsBuffer>()
                .init_resource::<Time>()
                .add_systems(ExtractSchedule, (extract_frame_count, extract_time, extract_nvf_places))
                .add_systems(
                    Render,
                    prepare_globals_buffer.in_set(RenderSystems::PrepareResources),
                );
        }
    }
}

fn extract_frame_count(mut commands: Commands, frame_count: Extract<Res<FrameCount>>) {
    commands.insert_resource(**frame_count);
}

fn extract_time(mut commands: Commands, time: Extract<Res<Time>>) {
    commands.insert_resource(**time);
}

fn extract_nvf_places(mut commands: Commands, places: Extract<Option<Res<NvfPlacesData>>>) {
    commands.insert_resource(places.as_deref().copied().unwrap_or_default());
}

/// Contains global values useful when writing shaders.
/// Currently only contains values related to time.
#[derive(Default, Clone, Resource, ExtractResource, Reflect, ShaderType)]
#[reflect(Resource, Default, Clone)]
#[extract_app(RenderApp)]
pub struct GlobalsUniform {
    /// The time since startup in seconds.
    /// Wraps to 0 after 1 hour.
    time: f32,
    /// The delta time since the previous frame in seconds
    delta_time: f32,
    /// Frame count since the start of the app.
    /// It wraps to zero when it reaches `u32::MAX`.
    frame_count: u32,
    /// WebGL2 structs must be 16 byte aligned.
    #[cfg(all(feature = "webgl", target_arch = "wasm32", not(feature = "webgpu")))]
    _webgl2_padding: f32,
    /// NVForever's seamless world: the placed rooms and their open doorways
    /// ([`NvfPlaces`]), for the doorway mask every mesh shader applies.
    #[reflect(ignore)]
    pub nvf_places: NvfPlaces,
}

/// NVForever's seamless world (engine/vendor/README.md; nvforever docs/design/seamless-world.md
/// §5): interiors stand where their buildings do, and each pixel of a mesh is drawn only if it
/// is in the camera's space (outdoors or one room) and not seen through a doorway, or in the
/// other space and seen through one. `globals.wesl` `nvf_place_visible` is the test; this is
/// its data, in Bevy's world space, set by the game each frame ([`NvfPlacesData`]).
#[derive(Clone, Copy, ShaderType)]
pub struct NvfPlaces {
    /// xyz: the main camera's position; w: its space (0 outdoors, k + 1 room k), negative
    /// with no rooms (the mask off).
    pub eye: bevy_math::Vec4,
    /// x: rooms, y: doorways.
    pub counts: bevy_math::UVec4,
    /// Room k: [4k] its box's centre, [4k + 1..4k + 3] its three half axes.
    pub rooms: [bevy_math::Vec4; NVF_PLACES_ROOMS * 4],
    /// Doorway j: [4j] its centre (w: its room), [4j + 1] its normal into the room, [4j + 2]
    /// half its width along the wall, [4j + 3] half its height; [4j + 1].w how deep its frame is.
    pub doors: [bevy_math::Vec4; NVF_PLACES_DOORS * 4],
}

/// Rooms and doorways [`NvfPlaces`] holds (`globals.wesl` has the same numbers).
pub const NVF_PLACES_ROOMS: usize = 16;
pub const NVF_PLACES_DOORS: usize = 32;

impl Default for NvfPlaces {
    fn default() -> Self {
        Self {
            eye: bevy_math::Vec4::new(0.0, 0.0, 0.0, -1.0),
            counts: bevy_math::UVec4::ZERO,
            rooms: [bevy_math::Vec4::ZERO; NVF_PLACES_ROOMS * 4],
            doors: [bevy_math::Vec4::ZERO; NVF_PLACES_DOORS * 4],
        }
    }
}

/// The game's [`NvfPlaces`] for this frame (main world), copied into the globals.
#[derive(Resource, Default, Clone, Copy)]
pub struct NvfPlacesData(pub NvfPlaces);

/// Whether the seamless world's mask is compiled into the mesh pipelines (shader def
/// `NVF_PLACES`): set once at start, before any pipeline is made.
pub static NVF_PLACES_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn nvf_places_on() -> bool {
    NVF_PLACES_ON.load(core::sync::atomic::Ordering::Relaxed)
}

/// The buffer containing the [`GlobalsUniform`]
#[derive(Resource, Default)]
pub struct GlobalsBuffer {
    pub buffer: UniformBuffer<GlobalsUniform>,
}

fn prepare_globals_buffer(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut globals_buffer: ResMut<GlobalsBuffer>,
    time: Res<Time>,
    frame_count: Res<FrameCount>,
    places: Option<Res<NvfPlacesData>>,
) {
    let buffer = globals_buffer.buffer.get_mut();
    buffer.time = time.elapsed_secs_wrapped();
    buffer.delta_time = time.delta_secs();
    buffer.frame_count = frame_count.0;
    buffer.nvf_places = places.map(|p| p.0).unwrap_or_default();

    globals_buffer
        .buffer
        .write_buffer(&render_device, &render_queue);
}
