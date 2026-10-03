//! Day/night cycle + real 2D lighting and shadows (`lighting`).
//!
//! Real lights come from `bevy_firefly` (Firefly): one [`FireflyConfig`] on
//! the follow camera drives the ambient day/night level, while entities carry
//! [`PointLight2d`] (truck headlight cone, walker lantern, moon fill) and
//! [`Occluder2d`] (trees, truck, walker) for dynamic soft shadows.
//!
//! The headlight cone is per-vehicle: the catalog resolves each def's
//! `<arcade headlight_*>` attrs into a [`HeadlightMount`] resource (see
//! `crate::drive`), and the follow system below glues the cone to that
//! mount every frame — origin ahead of the bumper, throw + spread per rig.
//!
//! Pure time-of-day math ([`sun_elevation`], [`ambient_for_time`], ...) is
//! dependency-free and unit-tested below; the [`LightingPlugin`] only wires
//! it into Bevy resources each frame.

use bevy::prelude::*;
use bevy_firefly::prelude::*;
use std::f32::consts::PI;

use crate::drive::HeadlightMount;

// Full day length at the default speed: 24 game-hours over 6 real minutes.
pub const DEFAULT_DAY_SPEED: f32 = 24.0 / 360.0;
// Game-hour the world starts at (late morning, bright).
pub const DEFAULT_START_HOUR: f32 = 10.0;
// Night ambient floor so unlit areas stay readable, never pitch black.
// (Replaced by the per-player `darkness` slider — see `night_floor_for`.)
pub const DEFAULT_DARKNESS: f32 = 0.8;
// Headlight cone color + intensity: warm halogen. Throw, spread, and mount
// point are per-vehicle (see [`HeadlightMount`]) — these stay global.
pub const HEADLIGHT_COLOR: (u8, u8, u8) = (255, 225, 160);
pub const HEADLIGHT_INTENSITY: f32 = 2.2;
// Walker lantern: subtle warm pool around the player on foot (dim by
// design — the flashlight cone below does the real work).
pub const LANTERN_RADIUS: f32 = 260.0;
pub const LANTERN_INTENSITY: f32 = 0.7;
// Player flashlight: hand-held cone facing travel, a touch softer than car
// headlights. Origin sits just ahead of the walker.
pub const FLASHLIGHT_RADIUS: f32 = 560.0;
pub const FLASHLIGHT_INTENSITY: f32 = 1.9;
pub const FLASHLIGHT_INNER_DEG: f32 = 30.0;
pub const FLASHLIGHT_OUTER_DEG: f32 = 60.0;
pub const FLASHLIGHT_FORWARD_PX: f32 = 25.0;
// Moon fill follows the camera so off-headlight areas keep faint shape.
// Its strength obeys `darkness` too (see `moon_wash_for`) — otherwise it
// would wash out the slider the way a porch light ruins star-gazing.
pub const MOON_RADIUS: f32 = 1400.0;
pub const MOON_INTENSITY: f32 = 0.55;

// Which headlight behavior the player picked in the lighting window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HeadlightMode {
    // On at night, off by day.
    #[default]
    Auto,
    On,
    Off,
}

// Wall-clock of the world. Single resource (one world, one sun).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DayNightCycle {
    // Game hour in [0, 24).
    pub time_hours: f32,
    // Advance automatically when true.
    pub auto_cycle: bool,
    // Game-hours advanced per real second.
    pub speed: f32,
    pub headlights: HeadlightMode,
    // Player flashlight mode (same Auto/On/Off semantics, on-foot only).
    pub flashlight: HeadlightMode,
    // How dark nights get, 0 (bright) .. 1 (pitch black). Drives the
    // ambient floor via `night_floor_for` (slider in the lighting window).
    pub darkness: f32,
    // Lighting window visibility (toggled with `L`).
    pub ui_open: bool,
}

impl Default for DayNightCycle {
    fn default() -> Self {
        DayNightCycle {
            time_hours: DEFAULT_START_HOUR,
            auto_cycle: true,
            speed: DEFAULT_DAY_SPEED,
            headlights: HeadlightMode::Auto,
            flashlight: HeadlightMode::Auto,
            darkness: DEFAULT_DARKNESS,
            ui_open: false,
        }
    }
}

// Hours wrapped into [0, 24). Pure.
pub fn wrap_time(hours: f32) -> f32 {
    hours.rem_euclid(24.0)
}

// Sun height: 1 at noon, 0 at 6am/6pm, -1 at midnight. Pure.
pub fn sun_elevation(time_hours: f32) -> f32 {
    ((wrap_time(time_hours) - 6.0) / 12.0 * PI).sin()
}

// Daylight factor 0 (night) .. 1 (full noon). Pure.
pub fn daylight_factor(time_hours: f32) -> f32 {
    sun_elevation(time_hours).clamp(0.0, 1.0)
}

// Night ambient floor for a darkness setting: 0 = bright night (0.5),
// 1 = pitch black (0.0). Default 0.8 lands on the classic 0.10 floor. Pure.
pub fn night_floor_for(darkness: f32) -> f32 {
    (1.0 - darkness.clamp(0.0, 1.0)) * 0.5
}

// Ambient brightness for the hour: bright day, `night_floor` at night. Pure.
pub fn ambient_brightness_for(time_hours: f32, night_floor: f32) -> f32 {
    let day = daylight_factor(time_hours);
    night_floor + (1.0 - night_floor) * day.powf(0.65)
}

// Moon wash strength: full `MOON_INTENSITY` on bright nights, fading to
// zero at full darkness — Darkness governs the whole night (ambient floor
// + moon), so 100% is true black outside your own lights. Pure.
pub fn moon_wash_for(time_hours: f32, darkness: f32) -> f32 {
    MOON_INTENSITY * (1.0 - daylight_factor(time_hours)) * (1.0 - darkness.clamp(0.0, 1.0))
}

// Ambient tint: white by day, deep blue at night, warm flash at dawn/dusk.
// Pure (returns linear-ish 0..1 channels for `Color::srgb`).
pub fn ambient_color_for(time_hours: f32) -> [f32; 3] {
    let elev = sun_elevation(time_hours);
    let day = daylight_factor(time_hours);
    // Night base -> day white lerp.
    let night = [0.22, 0.30, 0.55];
    let mut rgb = [
        night[0] + (1.0 - night[0]) * day,
        night[1] + (1.0 - night[1]) * day,
        night[2] + (1.0 - night[2]) * day,
    ];
    // Dawn/dusk ember band while the sun is near the horizon.
    let band = (1.0 - elev.abs() * 3.0).clamp(0.0, 1.0) * (1.0 - day * 0.5);
    rgb[0] = (rgb[0] + band * 0.45).min(1.0);
    rgb[1] = (rgb[1] + band * 0.12).min(1.0);
    rgb
}

// True when the world reads as night (headlight territory). Pure.
pub fn is_night(time_hours: f32) -> bool {
    sun_elevation(time_hours) < 0.06
}

// Whether a light with this mode should be lit at this hour. Pure.
pub fn mode_wanted(mode: HeadlightMode, time_hours: f32) -> bool {
    match mode {
        HeadlightMode::On => true,
        HeadlightMode::Off => false,
        HeadlightMode::Auto => is_night(time_hours),
    }
}

// Whether the headlight cone should be lit under this cycle state. Pure.
pub fn headlights_wanted(cycle: &DayNightCycle) -> bool {
    mode_wanted(cycle.headlights, cycle.time_hours)
}

// Headlight cone origin in world space: vehicle center pushed `forward`
// along travel plus `side` lateral (+ = left of travel). Pure.
pub fn headlight_origin(pos: Vec2, heading: f32, mount: &HeadlightMount) -> Vec2 {
    let fwd = Vec2::new(heading.cos(), heading.sin());
    let side = Vec2::new(-fwd.y, fwd.x);
    pos + fwd * mount.forward_px + side * mount.side_px
}

// Clock label for the UI (`21:30`). Pure.
pub fn clock_label(time_hours: f32) -> String {
    let t = wrap_time(time_hours);
    let h = t.floor() as u32;
    let m = ((t - h as f32) * 60.0).floor() as u32;
    format!("{h:02}:{m:02}")
}

// Marker on the truck headlight cone entity.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HeadlightCone;

// Marker on the walker lantern entity.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkerLantern;

// Marker on the player flashlight cone entity (hand-held, faces travel).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkerFlashlight;

// Marker on the camera-following moon fill light.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MoonFill;

// Bevy plugin: owns the cycle resource + light entities + per-frame sync.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LightingPlugin;

impl Plugin for LightingPlugin {
    fn build(&self, app: &mut App) {
        // Firefly owns the actual 2D lightmap render pass.
        app.add_plugins(FireflyPlugin)
            .init_resource::<DayNightCycle>()
            .add_systems(Startup, spawn_lights)
            .add_systems(
                Update,
                (
                    ensure_camera_config,
                    tick_day_night,
                    toggle_lighting_ui,
                    sync_ambient,
                    follow_truck_headlight,
                    follow_walker_lantern,
                    follow_walker_flashlight,
                    follow_moon_fill,
                    tag_occluders,
                ),
            )
            .add_systems(
                bevy_egui::EguiPrimaryContextPass,
                lighting_ui_system,
            );
    }
}

// Stamp a [`FireflyConfig`] onto the follow camera if it has none (the scene
// owns the camera — this keeps the lighting module decoupled). Soft shadows
// + z-sorting on: tree shadows never swallow the truck roof (see z docs).
fn ensure_camera_config(
    mut commands: Commands,
    query: Query<Entity, (With<Camera>, Without<FireflyConfig>)>,
) {
    for entity in &query {
        commands.entity(entity).insert(FireflyConfig {
            ambient_color: Color::srgb(1.0, 1.0, 1.0),
            ambient_brightness: ambient_brightness_for(
                DEFAULT_START_HOUR,
                night_floor_for(DEFAULT_DARKNESS),
            ),
            soft_shadows: true,
            z_sorting: true,
            ..default()
        });
    }
}

// Spawn the three dynamic lights: headlight cone (glued to the mount each
// frame), walker lantern, and camera moon fill. Spawn values mirror
// [`HeadlightMount::default`] — the follow system overwrites them per frame,
// so a catalog-set mount applies from the first frame on.
fn spawn_lights(mut commands: Commands) {
    // Headlight cone: Firefly aims `angle` around the entity UP (+Y), so the
    // per-frame follow system sets rotation = heading - PI/2 (see below).
    let mount = HeadlightMount::default();
    commands.spawn((
        HeadlightCone,
        PointLight2d {
            color: Color::srgb_u8(
                HEADLIGHT_COLOR.0,
                HEADLIGHT_COLOR.1,
                HEADLIGHT_COLOR.2,
            ),
            intensity: HEADLIGHT_INTENSITY,
            radius: mount.radius_px,
            angle: LightAngle {
                inner: mount.inner_deg,
                outer: mount.outer_deg,
            },
            cast_shadows: true,
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 5.0),
    ));
    // Walker lantern: omnidirectional warm pool.
    commands.spawn((
        WalkerLantern,
        PointLight2d {
            color: Color::srgb_u8(255, 214, 150),
            intensity: LANTERN_INTENSITY,
            radius: LANTERN_RADIUS,
            angle: LightAngle::FULL,
            cast_shadows: false,
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 5.0),
    ));
    // Player flashlight: hand-held cone facing travel (like a torch).
    commands.spawn((
        WalkerFlashlight,
        PointLight2d {
            color: Color::srgb_u8(255, 242, 214),
            intensity: FLASHLIGHT_INTENSITY,
            radius: FLASHLIGHT_RADIUS,
            angle: LightAngle {
                inner: FLASHLIGHT_INNER_DEG,
                outer: FLASHLIGHT_OUTER_DEG,
            },
            cast_shadows: true,
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 5.0),
    ));
    // Moon fill: cool dim wash that trails the camera.
    commands.spawn((
        MoonFill,
        PointLight2d {
            color: Color::srgb(0.45, 0.58, 0.95),
            intensity: 0.0,
            radius: MOON_RADIUS,
            angle: LightAngle::FULL,
            cast_shadows: false,
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 4.0),
    ));
}

// Advance the clock when auto-cycle is on. Paused while the Map Editor owns
// the frame (editing is timeless — light shouldn't race the spline work).
fn tick_day_night(
    time: Res<Time>,
    mut cycle: ResMut<DayNightCycle>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if !cycle.auto_cycle {
        return;
    }
    cycle.time_hours = wrap_time(cycle.time_hours + cycle.speed * time.delta_secs());
}

// `L` toggles the lighting window (keyboard-only, like `V`/`Tab`).
fn toggle_lighting_ui(
    keys: Res<ButtonInput<KeyCode>>,
    mut cycle: ResMut<DayNightCycle>,
) {
    if keys.just_pressed(KeyCode::KeyL) {
        cycle.ui_open = !cycle.ui_open;
    }
}

// Push the clock into the camera ambient + moon fill each frame.
fn sync_ambient(
    cycle: Res<DayNightCycle>,
    mut configs: Query<&mut FireflyConfig>,
    mut moon: Query<&mut PointLight2d, With<MoonFill>>,
) {
    let floor = night_floor_for(cycle.darkness);
    let brightness = ambient_brightness_for(cycle.time_hours, floor);
    let rgb = ambient_color_for(cycle.time_hours);
    for mut config in &mut configs {
        config.ambient_brightness = brightness;
        config.ambient_color = Color::srgb(rgb[0], rgb[1], rgb[2]);
    }
    // Moon wash fades in as daylight dies — and obeys Darkness, so the
    // slider owns the whole night (at 100% only your own lights remain).
    for mut light in &mut moon {
        light.intensity = moon_wash_for(cycle.time_hours, cycle.darkness);
    }
}

// Glue the headlight cone to the per-vehicle mount: origin ahead of the
// bumper, throw + spread from the def. Cone UP (+Y) mapping:
// rotation = heading - PI/2 (see spawn comment).
fn follow_truck_headlight(
    car: Res<crate::drive::DriveState>,
    cycle: Res<DayNightCycle>,
    mount: Res<HeadlightMount>,
    mut query: Query<(&mut Transform, &mut PointLight2d), With<HeadlightCone>>,
) {
    let origin = headlight_origin(car.pos, car.heading, &mount);
    let on = headlights_wanted(&cycle);
    for (mut transform, mut light) in &mut query {
        transform.translation.x = origin.x;
        transform.translation.y = origin.y;
        transform.rotation = Quat::from_rotation_z(car.heading - PI / 2.0);
        light.intensity = if on { HEADLIGHT_INTENSITY } else { 0.0 };
        light.radius = mount.radius_px;
        light.angle = LightAngle {
            inner: mount.inner_deg,
            outer: mount.outer_deg,
        };
    }
}

// Walker lantern trails the walker, lit only at night (or forced on).
fn follow_walker_lantern(
    walker: Res<crate::walk::WalkState>,
    cycle: Res<DayNightCycle>,
    avatar: Option<Res<crate::avatar::AvatarMode>>,
    mut query: Query<(&mut Transform, &mut PointLight2d), With<WalkerLantern>>,
) {
    let lit = headlights_wanted(&cycle) && avatar.as_ref().is_some_and(|a| a.on_foot());
    for (mut transform, mut light) in &mut query {
        transform.translation.x = walker.pos.x;
        transform.translation.y = walker.pos.y;
        light.intensity = if lit { LANTERN_INTENSITY } else { 0.0 };
    }
}

// Player flashlight cone: glued ahead of the walker, aimed along the facing
// (same UP-mapping as the headlight: rotation = heading - PI/2). Only
// meaningful on foot — driving puts the torch away.
fn follow_walker_flashlight(
    walker: Res<crate::walk::WalkState>,
    cycle: Res<DayNightCycle>,
    avatar: Option<Res<crate::avatar::AvatarMode>>,
    mut query: Query<(&mut Transform, &mut PointLight2d), With<WalkerFlashlight>>,
) {
    let on_foot = avatar.as_ref().is_some_and(|a| a.on_foot());
    let lit = on_foot && mode_wanted(cycle.flashlight, cycle.time_hours);
    let mount = HeadlightMount {
        forward_px: FLASHLIGHT_FORWARD_PX,
        side_px: 0.0,
        ..HeadlightMount::default()
    };
    let origin = headlight_origin(walker.pos, walker.heading, &mount);
    for (mut transform, mut light) in &mut query {
        transform.translation.x = origin.x;
        transform.translation.y = origin.y;
        transform.rotation = Quat::from_rotation_z(walker.heading - PI / 2.0);
        light.intensity = if lit { FLASHLIGHT_INTENSITY } else { 0.0 };
    }
}

// Moon fill trails the follow camera so the lit region never ends at the
// viewport edge on dark nights.
fn follow_moon_fill(
    camera: Query<&Transform, (With<Camera>, Without<MoonFill>)>,
    mut moon: Query<&mut Transform, With<MoonFill>>,
) {
    let Ok(cam) = camera.single() else {
        return;
    };
    for mut transform in &mut moon {
        transform.translation.x = cam.translation.x;
        transform.translation.y = cam.translation.y;
    }
}

// Tag shadow casters with Firefly occluders once: props get a trunk-sized
// circle, the truck + walker get body-sized shapes. Runs every frame but
// only touches entities missing the component (editor stamps new props).
fn tag_occluders(
    mut commands: Commands,
    props: Query<Entity, (With<crate::props::PropTile>, Without<Occluder2d>)>,
    trucks: Query<Entity, (With<crate::drive::PlayerTruck>, Without<Occluder2d>)>,
    walkers: Query<Entity, (With<crate::walk::PlayerWalker>, Without<Occluder2d>)>,
) {
    for entity in &props {
        commands
            .entity(entity)
            .insert(Occluder2d::circle(42.0).with_z_sorting(true));
    }
    for entity in &trucks {
        commands.entity(entity).insert(
            Occluder2d::rectangle(150.0, 66.0).with_z_sorting(true),
        );
    }
    for entity in &walkers {
        commands
            .entity(entity)
            .insert(Occluder2d::circle(22.0).with_z_sorting(true));
    }
}

// Lighting window: clock slider, auto-cycle, headlight mode. Runs in the
// egui pass (requires `EguiPlugin`, registered before this plugin).
fn lighting_ui_system(
    mut cycle: ResMut<DayNightCycle>,
    mount: Res<HeadlightMount>,
    mut contexts: bevy_egui::EguiContexts,
    keys: Res<ButtonInput<KeyCode>>,
) {
    // `N` jumps straight to night for shadow ogling; `L` toggles (handled
    // in `toggle_lighting_ui` — kept separate so UI + key stay in sync).
    if keys.just_pressed(KeyCode::KeyN) {
        cycle.time_hours = 0.0;
        cycle.ui_open = true;
    }
    if !cycle.ui_open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    bevy_egui::egui::Window::new(format!("Lighting ☀ {} (L)", clock_label(cycle.time_hours)))
        .id("mtt_lighting_window".into())
        .default_size([300.0, 220.0])
        .resizable(true)
        .show(ctx, |ui| {
            let night = is_night(cycle.time_hours);
            ui.label(if night { "🌙 night" } else { "☀ day" });
            let mut hours = cycle.time_hours;
            if ui
                .add(
                    bevy_egui::egui::Slider::new(&mut hours, 0.0..=24.0)
                        .text("time")
                        .suffix("h"),
                )
                .changed()
            {
                cycle.time_hours = wrap_time(hours);
            }
            ui.checkbox(&mut cycle.auto_cycle, "auto-cycle day/night");
            let mut speed = cycle.speed;
            if ui
                .add(
                    bevy_egui::egui::Slider::new(&mut speed, 0.0..=1.0)
                        .text("speed")
                        .suffix(" h/s"),
                )
                .changed()
            {
                cycle.speed = speed.max(0.0);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("headlights:");
                ui.selectable_value(&mut cycle.headlights, HeadlightMode::Auto, "Auto");
                ui.selectable_value(&mut cycle.headlights, HeadlightMode::On, "On");
                ui.selectable_value(&mut cycle.headlights, HeadlightMode::Off, "Off");
            });
            ui.horizontal(|ui| {
                ui.label("flashlight:")
                    .on_hover_text("Hand-held cone while on foot");
                ui.selectable_value(&mut cycle.flashlight, HeadlightMode::Auto, "Auto");
                ui.selectable_value(&mut cycle.flashlight, HeadlightMode::On, "On");
                ui.selectable_value(&mut cycle.flashlight, HeadlightMode::Off, "Off");
            });
            let mut darkness_pct = cycle.darkness * 100.0;
            if ui
                .add(
                    bevy_egui::egui::Slider::new(&mut darkness_pct, 0.0..=100.0)
                        .text("darkness")
                        .suffix("%"),
                )
                .on_hover_text("How dark nights get (ambient floor)")
                .changed()
            {
                cycle.darkness = (darkness_pct / 100.0).clamp(0.0, 1.0);
            }
            if ui.small_button("midnight (N)").clicked() {
                cycle.time_hours = 0.0;
            }
            ui.small(format!(
                "ambient {:.2} · moon {:.2} · cone {:.0}px · {:.0}°/{:.0}° · mount +{:.0}px",
                ambient_brightness_for(
                    cycle.time_hours,
                    night_floor_for(cycle.darkness)
                ),
                moon_wash_for(cycle.time_hours, cycle.darkness),
                mount.radius_px,
                mount.inner_deg,
                mount.outer_deg,
                mount.forward_px,
            ));
        });
}

#[cfg(test)]
mod lighting_tests {
    use super::*;

    #[test]
    fn clock_wraps_past_midnight() {
        assert!((wrap_time(25.5) - 1.5).abs() < 1e-6);
        assert!((wrap_time(-1.0) - 23.0).abs() < 1e-6);
        assert!((wrap_time(12.0) - 12.0).abs() < 1e-6);
    }

    #[test]
    fn noon_is_bright_midnight_is_dark() {
        let floor = night_floor_for(DEFAULT_DARKNESS);
        assert!((floor - 0.10).abs() < 1e-6, "floor: {floor}");
        let noon = ambient_brightness_for(12.0, floor);
        let midnight = ambient_brightness_for(0.0, floor);
        assert!(noon > 0.95, "noon: {noon}");
        assert!((midnight - floor).abs() < 1e-6, "midnight: {midnight}");
        assert!(ambient_brightness_for(6.0, floor) < noon);
    }

    #[test]
    fn darkness_slider_maps_to_night_floor() {
        assert!((night_floor_for(0.0) - 0.5).abs() < 1e-6);
        assert!((night_floor_for(1.0) - 0.0).abs() < 1e-6);
        // Out-of-range clamps instead of inverting the night.
        assert!((night_floor_for(-2.0) - 0.5).abs() < 1e-6);
        assert!((night_floor_for(9.0) - 0.0).abs() < 1e-6);
        // Darker slider = darker midnight, noon untouched.
        let dim = ambient_brightness_for(0.0, night_floor_for(1.0));
        let bright = ambient_brightness_for(0.0, night_floor_for(0.0));
        assert!(dim < bright);
        assert!((ambient_brightness_for(12.0, 0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn flashlight_modes_match_headlight_semantics() {
        assert!(mode_wanted(HeadlightMode::Auto, 0.0));
        assert!(!mode_wanted(HeadlightMode::Auto, 12.0));
        assert!(mode_wanted(HeadlightMode::On, 12.0));
        assert!(!mode_wanted(HeadlightMode::Off, 0.0));
    }

    #[test]
    fn moon_wash_obeys_darkness() {
        // Bright night, slider left: full wash.
        assert!((moon_wash_for(0.0, 0.0) - MOON_INTENSITY).abs() < 1e-6);
        // Full darkness: no wash — only your own lights remain.
        assert!((moon_wash_for(0.0, 1.0)).abs() < 1e-6);
        // Daytime: no wash whatever the slider says.
        assert!((moon_wash_for(12.0, 0.0)).abs() < 1e-6);
        // Default 80%: a faint remnant, well under the old always-0.55.
        let d = moon_wash_for(0.0, DEFAULT_DARKNESS);
        assert!(d > 0.0 && d < 0.2, "wash: {d}");
    }

    #[test]
    fn night_detector_matches_headlight_hours() {
        assert!(is_night(0.0));
        assert!(is_night(22.0));
        assert!(!is_night(12.0));
        assert!(!is_night(10.0));
    }

    #[test]
    fn headlight_auto_follows_night_manual_wins() {
        let mut cycle = DayNightCycle {
            time_hours: 12.0,
            headlights: HeadlightMode::Auto,
            ..Default::default()
        };
        assert!(!headlights_wanted(&cycle));
        cycle.time_hours = 0.0;
        assert!(headlights_wanted(&cycle));
        cycle.headlights = HeadlightMode::Off;
        assert!(!headlights_wanted(&cycle));
        cycle.headlights = HeadlightMode::On;
        cycle.time_hours = 12.0;
        assert!(headlights_wanted(&cycle));
    }

    #[test]
    fn headlight_mount_offsets_from_center() {
        // Facing +X: forward pushes +X, side pushes +Y (left of travel).
        let mount = HeadlightMount {
            forward_px: 120.0,
            side_px: 30.0,
            ..HeadlightMount::default()
        };
        let o = headlight_origin(Vec2::ZERO, 0.0, &mount);
        assert!((o.x - 120.0).abs() < 1e-4, "origin: {o:?}");
        assert!((o.y - 30.0).abs() < 1e-4, "origin: {o:?}");
        // Facing +Y (heading 90°): forward pushes +Y, side pushes -X.
        let o2 = headlight_origin(Vec2::ZERO, PI / 2.0, &mount);
        assert!((o2.x + 30.0).abs() < 1e-4, "origin: {o2:?}");
        assert!((o2.y - 120.0).abs() < 1e-4, "origin: {o2:?}");
    }

    #[test]
    fn clock_label_reads_like_a_clock() {
        assert_eq!(clock_label(0.0), "00:00");
        assert_eq!(clock_label(12.0), "12:00");
        assert_eq!(clock_label(21.5), "21:30");
    }

    #[test]
    fn headlight_cone_points_along_heading() {
        // Firefly aims `angle` around entity UP: rotation = heading - PI/2
        // must point the cone nose along the heading vector.
        for heading in [0.0, 1.0, -2.0, PI] {
            let r = heading - PI / 2.0;
            let up = Vec2::new(-r.sin(), r.cos());
            let want = Vec2::new(heading.cos(), heading.sin());
            assert!((up - want).length() < 1e-5, "h={heading}: {up:?}");
        }
    }

    #[test]
    fn ambient_color_stays_in_gamut() {
        for minutes in (0..24 * 4).map(|m| m as f32 * 0.25) {
            let rgb = ambient_color_for(minutes);
            for c in rgb {
                assert!((0.0..=1.0).contains(&c), "t={minutes}: {rgb:?}");
            }
        }
    }
}
