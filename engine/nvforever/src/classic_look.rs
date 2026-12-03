//! The classic look (fork experiment, 2026-12-03): an old-game finish on the picture, after
//! the user's reference footage of a modded Fallout 4 run through a ReShade retro preset
//! (DOS-style pixel blocks, posterized colour, a sepia grade, a 4:3 frame, heavy motion and
//! shot blur) [design: none of it is in the original].
//!
//! Ten rows on the settings page (Graphics > Classic Look), each a short list:
//!
//! - **Pixelation**: the picture drawn in square blocks of 2, 3 or 4 pixels of a 1080-line
//!   screen (scaled with the screen's height), each block the colour of its centre pixel.
//! - **Colour banding**: each channel held to 24 or 12 levels of its display value.
//! - **Retro grade**: Sepia (most colour taken out, a warm brown tint, a soft S-curve and
//!   faded, milky blacks) or Muted (the same without the tint).
//! - **4:3 picture**: black bars at the sides of a wider screen.
//! - **Camera motion blur**: the image-space grade's smear of camera motion
//!   (imagespace.rs `motion_blur`), held at least at this strength.
//! - **Sky colour**: the weather's sky, horizon, fog and cloud colours leaned toward a
//!   dusty brown-grey of the same lightness (sky.rs `polluted`), Dusty or Polluted.
//! - **Overcast**: the sun's light cut, the ambient light raised and the weather's fog drawn
//!   in to a haze a few hundred metres off (sky.rs `overcast`), Grey or Heavy.
//! - **Soft pixels**: the pixel blocks blended into each other (each pixel between the four
//!   nearest blocks' colours) instead of hard squares.
//! - **Minimal HUD**: only the health bar (nvf_play hud.rs `HudMinimal`).
//! - **Shot blur**: each of the player's shots sends a short radial blur out from the screen
//!   centre with a slight flash, through the grade's radial blur (as an image-space
//!   modifier's would).
//!
//! The first four are one pass of their own ([`ClassicLookPass`], `classic_look.wesl`)
//! after the grade and the 3D scope's composite, so the scope's picture takes the same
//! finish; the pass is on the camera only while one of them is on. The last two write into
//! the main camera's [`ImageSpaceGrade`] each frame after `update_grade`.

use crate::fly::FlyCam;
use crate::imagespace::{ImageSpaceGrade, LensGrade};
use bevy::core_pipeline::fullscreen_material::{FullscreenMaterial, FullscreenMaterialPlugin};
use bevy::core_pipeline::Core3dSystems;
use bevy::ecs::schedule::ScheduleConfigs;
use bevy::ecs::system::BoxedSystem;
use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponent;
use bevy::render::render_resource::ShaderType;
use bevy::shader::ShaderRef;
use nvf_play::settings::{add_choice_list, ChoiceList, Setting};

/// The pass's parameters on the main camera: x the block size in screen pixels (under 2:
/// none), y the levels per channel (under 2: none), z the grade (0 none, 1 sepia, 2 muted),
/// w the aspect kept (width over height; 0: the whole screen).
#[derive(Component, ExtractComponent, Clone, Copy, ShaderType, Default, PartialEq)]
#[extract_app(bevy::render::RenderApp)]
pub struct ClassicLookPass {
    pub params: Vec4,
}

impl FullscreenMaterial for ClassicLookPass {
    fn fragment_shader() -> ShaderRef {
        "embedded://nvforever/classic_look.wesl".into()
    }

    /// Last of the picture's own passes: after the grade and the 3D scope's composite.
    fn schedule_configs(system: ScheduleConfigs<BoxedSystem>) -> ScheduleConfigs<BoxedSystem> {
        system.in_set(Core3dSystems::PostProcess).after(crate::scope_view::scope_composite_pass)
    }
}

/// A row of the Classic Look category: its key, label, note and choices (the first is Off).
struct Row {
    key: &'static str,
    label: &'static str,
    note: &'static str,
    names: &'static [&'static str],
}

const PIXELS: usize = 0;
const COLOURS: usize = 1;
const GRADE: usize = 2;
const ASPECT: usize = 3;
const MOTION: usize = 4;
const SHOT: usize = 5;
const SKY: usize = 6;
const OVERCAST: usize = 7;
const SOFT: usize = 8;
const HUD: usize = 9;

/// The rows, in the page's order (nvf_settings_layout `SECTIONS`).
const ROWS: [Row; 10] = [
    Row { key: "retro-pixels", label: "Pixelation", note: "Draws the picture in square blocks, like an old game at a low resolution. Not in the original.", names: &["Off", "Small", "Medium", "Large"] },
    Row { key: "retro-colours", label: "Colour banding", note: "Holds the picture's lightness to fewer steps, so smooth skies and shadows show bands. Not in the original.", names: &["Off", "Subtle", "Strong"] },
    Row { key: "retro-grade", label: "Retro grade", note: "Sepia: most colour out, a warm brown tint and faded blacks. Muted: the same without the tint. Not in the original.", names: &["Off", "Sepia", "Muted"] },
    Row { key: "retro-aspect", label: "4:3 picture", note: "Black bars at the sides of a wide screen, for the shape of an old monitor. The HUD stays at the screen's edges.", names: &["Off", "On"] },
    Row { key: "camera-motion-blur", label: "Camera motion blur", note: "Smears the world as the view turns and moves; your arms and weapon stay sharp. Not in the original.", names: &["Off", "Low", "Medium", "High"] },
    Row { key: "shot-blur", label: "Shot blur", note: "Each of your shots blurs the picture out from the centre for a moment, with a slight flash. Not in the original.", names: &["Off", "Light", "Heavy"] },
    Row { key: "retro-sky", label: "Sky colour", note: "Turns the blue out of the sky, the clouds and the distant haze toward a dusty brown-grey, like polluted air. Not in the original.", names: &["Off", "Dusty", "Polluted"] },
    Row { key: "retro-overcast", label: "Overcast", note: "A dead overcast: weak sun and faint shadows, flatter light, and a brown haze that swallows the distance. Not in the original.", names: &["Off", "Grey", "Heavy"] },
    Row { key: "retro-soft", label: "Soft pixels", note: "Blends the pixel blocks into each other instead of hard squares, like an old screen. Needs Pixelation. Not in the original.", names: &["Off", "On"] },
    Row { key: "retro-hud", label: "Minimal HUD", note: "Only the health bar stays: no compass, action points, ammo or crosshair. The use prompt and messages stay.", names: &["Off", "On"] },
];

/// Block size of each Pixelation choice on a 1080-line screen [design: Large is the
/// reference preset's pixel size 4].
const PIXEL_SIZES: [f32; 4] = [0.0, 2.0, 3.0, 4.0];
/// Levels per channel of each Colour banding choice [design, by eye].
const COLOUR_LEVELS: [f32; 3] = [0.0, 24.0, 12.0];
/// The smallest strength of the camera motion blur for each choice (imagespace.rs
/// `motion_blur`: 1 smears a thirtieth of a second) [design, by eye against the reference].
const MOTION_FLOOR: [f32; 4] = [0.0, 0.25, 0.5, 1.0];
/// The radial blur's strength at a shot for each choice (imagespace.wesl: 2 % of a point's
/// distance from the centre per unit) [design, by eye against the reference].
const SHOT_PEAK: [f32; 3] = [0.0, 2.5, 5.0];
/// How long a shot's blur takes to fade (seconds) [design].
const SHOT_FADE: f32 = 0.22;
/// How much brighter the picture is at a shot's height, at full strength [design].
const SHOT_FLASH: f32 = 0.10;
/// Where the radial blur starts, as a distance from the centre (1: a corner) and how fast
/// it rises (imagespace.wesl `radial_amount`) [design: the centre stays readable].
const SHOT_START: f32 = 0.12;
const SHOT_RAMP: f32 = 0.6;
/// How far the sky's colours lean to brown-grey for each Sky colour choice (sky.rs
/// `polluted`) [design, by eye against the reference].
const SKY_AMOUNT: [f32; 3] = [0.0, 0.55, 0.9];
/// The Overcast amount of each choice (sky.rs `overcast`) [design, by eye].
const OVERCAST_AMOUNT: [f32; 3] = [0.0, 0.55, 1.0];

/// The chosen index of each row.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClassicLook {
    pub chosen: [usize; 10],
}

impl ClassicLook {
    /// The pass's parameters for a screen `height` pixels high.
    pub fn pass(&self, height: f32) -> ClassicLookPass {
        let block = PIXEL_SIZES[self.chosen[PIXELS]];
        let block = if block > 0.0 { (block * height / 1080.0).round().max(2.0) } else { 0.0 };
        // Soft blocks are sent as a negative size (classic_look.wesl).
        let block = if self.chosen[SOFT] == 1 { -block } else { block };
        let aspect = if self.chosen[ASPECT] == 1 { 4.0 / 3.0 } else { 0.0 };
        ClassicLookPass { params: Vec4::new(block, COLOUR_LEVELS[self.chosen[COLOURS]], self.chosen[GRADE] as f32, aspect) }
    }

    /// Whether the pass has anything to do.
    pub fn pass_on(&self) -> bool {
        self.chosen[PIXELS] > 0 || self.chosen[COLOURS] > 0 || self.chosen[GRADE] > 0 || self.chosen[ASPECT] > 0
    }

    fn pick(&mut self, row: usize, name: &str) -> bool {
        match ROWS[row].names.iter().position(|n| n.eq_ignore_ascii_case(name.trim())) {
            Some(i) => {
                self.chosen[row] = i;
                true
            }
            None => false,
        }
    }
}

fn names<const R: usize>(_: &World) -> Vec<String> {
    ROWS[R].names.iter().map(|n| n.to_string()).collect()
}

fn chosen<const R: usize>(w: &World) -> String {
    let i = w.get_resource::<ClassicLook>().map_or(0, |c| c.chosen[R]);
    ROWS[R].names[i].to_string()
}

fn pick<const R: usize>(w: &mut World, name: &str) -> bool {
    w.get_resource_or_init::<ClassicLook>().pick(R, name)
}

fn load<const R: usize>(w: &mut World, text: &str) -> bool {
    let mut look = w.get_resource_or_init::<ClassicLook>();
    if !look.pick(R, text) {
        info!("classic look: {} {:?} is not a choice; Off", ROWS[R].key, text.trim());
        look.chosen[R] = 0;
    }
    true
}

fn add_row<const R: usize>(app: &mut App) {
    let row = &ROWS[R];
    add_choice_list(
        app,
        Setting { key: row.key, group: "Graphics", label: row.label, note: row.note, switches: "", get: |_| false, set: |_, _| {}, slider: None },
        ChoiceList { names: names::<R>, chosen: chosen::<R>, pick: pick::<R>, save: chosen::<R>, load: load::<R>, ask_keep: false },
    );
}

pub struct ClassicLookPlugin;

impl Plugin for ClassicLookPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "classic_look.wesl");
        app.init_resource::<ClassicLook>()
            .add_message::<nvf_play::combat::ShotFired>()
            .add_plugins(FullscreenMaterialPlugin::<ClassicLookPass>::default())
            .add_systems(PostUpdate, (sync_pass, feed_grade.before(crate::imagespace::update_motion)));
        add_row::<PIXELS>(app);
        add_row::<COLOURS>(app);
        add_row::<GRADE>(app);
        add_row::<ASPECT>(app);
        add_row::<MOTION>(app);
        add_row::<SHOT>(app);
        add_row::<SKY>(app);
        add_row::<OVERCAST>(app);
        add_row::<SOFT>(app);
        add_row::<HUD>(app);
    }
}

/// The main camera's picture: graded, not a 3D scope's lens.
type MainView = (With<FlyCam>, With<ImageSpaceGrade>, Without<LensGrade>);

/// Put the pass on the main camera while one of its parts is on, with this screen's
/// block size; take it off when all are off.
#[allow(clippy::type_complexity)]
fn sync_pass(
    mut commands: Commands,
    look: Res<ClassicLook>,
    mut cams: Query<(Entity, &Camera, Option<&mut ClassicLookPass>), MainView>,
    hud: Option<ResMut<nvf_play::hud::HudMinimal>>,
    mut told: Local<Option<ClassicLook>>,
) {
    if *told != Some(*look) {
        let shown: Vec<String> = ROWS.iter().zip(look.chosen).map(|(r, i)| format!("{} {}", r.key, r.names[i])).collect();
        info!("classic look: {}", shown.join(", "));
        crate::sky::set_pollution(SKY_AMOUNT[look.chosen[SKY]]);
        crate::sky::set_overcast(OVERCAST_AMOUNT[look.chosen[OVERCAST]]);
        *told = Some(*look);
    }
    if let Some(mut hud) = hud {
        let on = look.chosen[HUD] == 1;
        if hud.on != on {
            hud.on = on;
        }
    }
    for (entity, camera, pass) in &mut cams {
        let height = camera.physical_target_size().map_or(1080.0, |s| s.y as f32);
        match (look.pass_on(), pass) {
            (true, Some(mut p)) => {
                let want = look.pass(height);
                if *p != want {
                    *p = want;
                }
            }
            (true, None) => {
                commands.entity(entity).insert(look.pass(height));
            }
            (false, Some(_)) => {
                commands.entity(entity).remove::<ClassicLookPass>();
            }
            (false, None) => {}
        }
    }
}

/// The camera motion blur's floor and the shot blur, on the main camera's grade, after
/// `update_grade` wrote it afresh this frame and before `update_motion` turns its strength
/// into an exposure. No smear while photo mode is open (as `update_grade` has it).
fn feed_grade(
    look: Res<ClassicLook>,
    time: Res<Time>,
    photo: Option<Res<nvf_play::photo_mode::PhotoMode>>,
    mut shots: MessageReader<nvf_play::combat::ShotFired>,
    mut grades: Query<&mut ImageSpaceGrade, MainView>,
    mut pulse: Local<f32>,
) {
    let peak = SHOT_PEAK[look.chosen[SHOT]];
    let fired = shots.read().any(|s| s.shooter == fnv_sim::FormId::PLAYER_REF);
    if peak <= 0.0 {
        *pulse = 0.0;
    } else if fired {
        *pulse = peak;
    } else {
        *pulse = (*pulse - peak * time.delta_secs() / SHOT_FADE).max(0.0);
    }
    let floor = MOTION_FLOOR[look.chosen[MOTION]];
    let photo_on = photo.is_some_and(|p| p.on);
    for mut grade in &mut grades {
        if floor > 0.0 && !photo_on && grade.motion.x < floor {
            grade.motion.x = floor;
        }
        if *pulse > 0.0 && *pulse > grade.radial.x {
            grade.radial = Vec4::new(*pulse, SHOT_RAMP, SHOT_START, 0.0);
            grade.radial2 = Vec4::new(1.0, 0.5, 0.5, grade.radial2.w);
            grade.brightness *= 1.0 + SHOT_FLASH * (*pulse / SHOT_PEAK[2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_off_needs_no_pass() {
        let look = ClassicLook::default();
        assert!(!look.pass_on());
        assert_eq!(look.pass(1080.0).params, Vec4::ZERO);
    }

    #[test]
    fn blocks_scale_with_the_screen_and_stay_at_least_two_pixels() {
        let look = ClassicLook { chosen: [3, 0, 0, 0, 0, 0, 0, 0, 0, 0] };
        assert_eq!(look.pass(1080.0).params.x, 4.0);
        assert_eq!(look.pass(2160.0).params.x, 8.0);
        assert_eq!(ClassicLook { chosen: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0] }.pass(720.0).params.x, 2.0);
    }

    #[test]
    fn choices_are_picked_by_name_and_unknown_ones_refused() {
        let mut look = ClassicLook::default();
        assert!(look.pick(GRADE, "sepia") && look.chosen[GRADE] == 1);
        assert!(look.pick(ASPECT, " On ") && look.pass(1080.0).params.w == 4.0 / 3.0);
        assert!(!look.pick(COLOURS, "Loud"));
        assert!(look.pass_on());
    }

    #[test]
    fn every_row_starts_with_off_and_has_its_tables() {
        for row in &ROWS {
            assert_eq!(row.names[0], "Off");
            assert!(row.names.len() <= 7 && row.note.len() <= 200);
        }
        assert_eq!(ROWS[PIXELS].names.len(), PIXEL_SIZES.len());
        assert_eq!(ROWS[COLOURS].names.len(), COLOUR_LEVELS.len());
        assert_eq!(ROWS[MOTION].names.len(), MOTION_FLOOR.len());
        assert_eq!(ROWS[SHOT].names.len(), SHOT_PEAK.len());
        assert_eq!(ROWS[SKY].names.len(), SKY_AMOUNT.len());
        assert_eq!(ROWS[OVERCAST].names.len(), OVERCAST_AMOUNT.len());
    }

    #[test]
    fn soft_pixels_send_a_negative_block_and_nothing_without_pixelation() {
        let mut look = ClassicLook::default();
        look.chosen[SOFT] = 1;
        assert!(!look.pass_on());
        look.chosen[PIXELS] = 3;
        assert_eq!(look.pass(1080.0).params.x, -4.0);
    }
}
