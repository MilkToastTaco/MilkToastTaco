//! Day/night lighting + shadows (`lighting`).
//!
//! Real lights come from `bevy_firefly` (Firefly): one [`FireflyConfig`] on
//! the follow camera drives the ambient day/night level, while entities carry
//! [`PointLight2d`] (truck headlight cone, walker lantern + flashlight, moon
//! fill) and [`Occluder2d`] (trees, truck, walker) for dynamic soft shadows.
//!
//! The clock lives next door in [`crate::day_cycle`] ([`TimeOfDay`]) — this
//! module only turns hours into light. The headlight cone mount is
//! per-vehicle ([`HeadlightMount`], resolved from `<arcade headlight_*>`).
//!
//! Pure sun math ([`sun_elevation`], [`ambient_brightness_for`], ...) is
//! dependency-free and unit-tested below; the [`LightingPlugin`] only wires
//! it into Bevy resources each frame.

use bevy::prelude::*;
use bevy_firefly::prelude::*;
use std::f32::consts::PI;

use crate::day_cycle::{DEFAULT_START_HOUR, TimeOfDay, clock_label, wrap_time};
use crate::drive::HeadlightMount;

// How dark nights get by default, 0 (bright) .. 1 (pitch black).
// (Lives on `DayNightCycle.darkness` at runtime — slider in the window.)
pub const DEFAULT_DARKNESS: f32 = 0.8;
// Headlight cone color + intensity: warm halogen. Throw, spread, and mount
// point are per-vehicle (see [`HeadlightMount`]) — these stay global.
pub const HEADLIGHT_COLOR: (u8, u8, u8) = (255, 225, 160);
pub const HEADLIGHT_INTENSITY: f32 = 2.2;
// Walker lantern: tight warm pool around the player on foot (dim by
// design — the flashlight cone below does the real work). Kept small
// (~a body-length each way) so the night still feels dark outside it.
pub const LANTERN_RADIUS: f32 = 130.0;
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

// Lighting preferences (the clock itself lives in `crate::day_cycle`).
// Single resource: one world, one sky. Headlight/flashlight Auto/On/Off
// switches are NOT here — they're per-player ([`PlayerLights`], toggled
// with each pad's `Y`/North), so couch players own their own beams.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DayNightCycle {
    // How dark nights get, 0 (bright) .. 1 (pitch black). Drives the
    // ambient floor via `night_floor_for` (slider in the lighting window).
    pub darkness: f32,
    // Lighting window visibility (toggled with `L`).
    pub ui_open: bool,
}

impl Default for DayNightCycle {
    fn default() -> Self {
        DayNightCycle {
            darkness: DEFAULT_DARKNESS,
            ui_open: false,
        }
    }
}

// One player's light switches. A component on the player entity (see
// `crate::players`): pad `Y`/North cycles the headlight switch while
// driving and the flashlight switch on foot; the `L` window sets
// everyone's at once. Fresh players start Auto/Auto (the historic behavior
// — on at night, off by day).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlayerLights {
    pub headlight: HeadlightMode,
    pub flashlight: HeadlightMode,
}

// `Y`-button cycle: Auto → On → Off → Auto. Pure — unit-tested below.
pub fn cycle_light_mode(mode: HeadlightMode) -> HeadlightMode {
    match mode {
        HeadlightMode::Auto => HeadlightMode::On,
        HeadlightMode::On => HeadlightMode::Off,
        HeadlightMode::Off => HeadlightMode::Auto,
    }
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

// Headlight cone origin in world space: vehicle center pushed `forward`
// along travel plus `side` lateral (+ = left of travel). Pure.
pub fn headlight_origin(pos: Vec2, heading: f32, mount: &HeadlightMount) -> Vec2 {
    let fwd = Vec2::new(heading.cos(), heading.sin());
    let side = Vec2::new(-fwd.y, fwd.x);
    pos + fwd * mount.forward_px + side * mount.side_px
}

// Marker on a truck headlight cone entity, glued to its owner's car each
// frame. One cone per couch slot (unjoined slots park dark at the origin).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadlightCone {
    pub owner: crate::players::PlayerId,
}

// Marker on a walker lantern entity (warm pool around its owner's feet).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkerLantern {
    pub owner: crate::players::PlayerId,
}

// Marker on a player flashlight cone entity (hand-held, faces its owner's
// travel). Driving puts that player's torch away.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkerFlashlight {
    pub owner: crate::players::PlayerId,
}

// Marker on the camera-following moon fill light.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MoonFill;

// Bevy plugin: owns the lighting switches + light entities + per-frame
// sync. The clock itself comes from `crate::day_cycle` (ticked before us
// in `run()` — worst case the light lags the hour by one frame).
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
                    toggle_lighting_ui,
                    toggle_player_lights,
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

// Spawn one headlight cone + lantern + flashlight per couch slot (up to
// `MAX_PLAYERS`), each glued to its owner's body per frame. Spawn values
// mirror [`HeadlightMount::default`] — the follow systems overwrite them per
// frame, so a catalog-set mount applies from the first frame on. Slots with
// no live player stay dark (intensity forced to 0 by the follow systems).
fn spawn_lights(mut commands: Commands) {
    // Headlight cone: Firefly aims `angle` around the entity UP (+Y), so the
    // per-frame follow system sets rotation = heading - PI/2 (see below).
    let mount = HeadlightMount::default();
    for slot in 0..crate::players::MAX_PLAYERS {
        let owner = crate::players::PlayerId(slot as u8);
        commands.spawn((
            HeadlightCone { owner },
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
            WalkerLantern { owner },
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
            WalkerFlashlight { owner },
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
    }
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

// `L` toggles the lighting window (keyboard-only, like `V`/`Tab`).
fn toggle_lighting_ui(
    keys: Res<ButtonInput<KeyCode>>,
    mut cycle: ResMut<DayNightCycle>,
) {
    if keys.just_pressed(KeyCode::KeyL) {
        cycle.ui_open = !cycle.ui_open;
    }
}

// Pad `Y`/North edge per player: driving cycles that player's headlight
// switch, on foot cycles their flashlight switch (Auto → On → Off).
// Keyboard owners have no `Y` — the `L` window is theirs.
fn toggle_player_lights(
    gamepads: Query<(Entity, &bevy::input::gamepad::Gamepad)>,
    mut players: Query<
        (
            &crate::players::PlayerInputSource,
            &crate::avatar::AvatarMode,
            &mut PlayerLights,
        ),
        With<crate::players::Player>,
    >,
) {
    for (source, avatar, mut lights) in &mut players {
        if !crate::input::light_toggle_pressed(*source, &gamepads) {
            continue;
        }
        if avatar.on_foot() {
            lights.flashlight = cycle_light_mode(lights.flashlight);
        } else {
            lights.headlight = cycle_light_mode(lights.headlight);
        }
    }
}

// Push the clock into the camera ambient + moon fill each frame.
fn sync_ambient(
    clock: Res<TimeOfDay>,
    cycle: Res<DayNightCycle>,
    mut configs: Query<&mut FireflyConfig>,
    mut moon: Query<&mut PointLight2d, With<MoonFill>>,
) {
    let floor = night_floor_for(cycle.darkness);
    let brightness = ambient_brightness_for(clock.time_hours, floor);
    let rgb = ambient_color_for(clock.time_hours);
    for mut config in &mut configs {
        config.ambient_brightness = brightness;
        config.ambient_color = Color::srgb(rgb[0], rgb[1], rgb[2]);
    }
    // Moon wash fades in as daylight dies — and obeys Darkness, so the
    // slider owns the whole night (at 100% only your own lights remain).
    for mut light in &mut moon {
        light.intensity = moon_wash_for(clock.time_hours, cycle.darkness);
    }
}

// Glue each owner's headlight cone to the per-vehicle mount: origin ahead
// of the bumper, throw + spread from the def, on/off from THAT player's
// own switch. Cone UP (+Y) mapping: rotation = heading - PI/2 (see spawn
// comment). Slots with no live player stay dark.
fn follow_truck_headlight(
    players: Query<
        (&crate::players::Player, &crate::drive::DriveState, &PlayerLights),
        With<crate::players::Player>,
    >,
    clock: Res<TimeOfDay>,
    mount: Res<HeadlightMount>,
    mut query: Query<(&HeadlightCone, &mut Transform, &mut PointLight2d)>,
) {
    let cars: Vec<(crate::players::PlayerId, Vec2, f32, HeadlightMode)> = players
        .iter()
        .map(|(p, c, l)| (p.id, c.pos, c.heading, l.headlight))
        .collect();
    for (cone, mut transform, mut light) in &mut query {
        match cars.iter().find(|(id, _, _, _)| *id == cone.owner) {
            None => {
                light.intensity = 0.0;
            }
            Some((_, pos, heading, mode)) => {
                let origin = headlight_origin(*pos, *heading, &mount);
                transform.translation.x = origin.x;
                transform.translation.y = origin.y;
                transform.rotation = Quat::from_rotation_z(*heading - PI / 2.0);
                let on = mode_wanted(*mode, clock.time_hours);
                light.intensity = if on { HEADLIGHT_INTENSITY } else { 0.0 };
                light.radius = mount.radius_px;
                light.angle = LightAngle {
                    inner: mount.inner_deg,
                    outer: mount.outer_deg,
                };
            }
        }
    }
}

// Each walker lantern trails its owner's feet, lit while that player is on
// foot and their own flashlight switch wants light.
fn follow_walker_lantern(
    players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::walk::WalkState,
            &PlayerLights,
        ),
        With<crate::players::Player>,
    >,
    clock: Res<TimeOfDay>,
    mut query: Query<(&WalkerLantern, &mut Transform, &mut PointLight2d)>,
) {
    let feet: Vec<(crate::players::PlayerId, Vec2, bool, HeadlightMode)> = players
        .iter()
        .map(|(p, a, w, l)| (p.id, w.pos, a.on_foot(), l.flashlight))
        .collect();
    for (lantern, mut transform, mut light) in &mut query {
        match feet.iter().find(|(id, _, _, _)| *id == lantern.owner) {
            None => {
                light.intensity = 0.0;
            }
            Some((_, pos, on_foot, mode)) => {
                transform.translation.x = pos.x;
                transform.translation.y = pos.y;
                let lit = *on_foot && mode_wanted(*mode, clock.time_hours);
                light.intensity = if lit { LANTERN_INTENSITY } else { 0.0 };
            }
        }
    }
}

// Each player flashlight cone: glued ahead of its owner's walker, aimed
// along the facing (same UP-mapping as the headlight:
// rotation = heading - PI/2), lit by that player's own switch. Only
// meaningful on foot — driving puts that player's torch away.
fn follow_walker_flashlight(
    players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::walk::WalkState,
            &PlayerLights,
        ),
        With<crate::players::Player>,
    >,
    clock: Res<TimeOfDay>,
    mut query: Query<(&WalkerFlashlight, &mut Transform, &mut PointLight2d)>,
) {
    let feet: Vec<(crate::players::PlayerId, Vec2, f32, bool, HeadlightMode)> = players
        .iter()
        .map(|(p, a, w, l)| (p.id, w.pos, w.heading, a.on_foot(), l.flashlight))
        .collect();
    let mount = HeadlightMount {
        forward_px: FLASHLIGHT_FORWARD_PX,
        side_px: 0.0,
        ..HeadlightMount::default()
    };
    for (torch, mut transform, mut light) in &mut query {
        match feet.iter().find(|(id, _, _, _, _)| *id == torch.owner) {
            None => {
                light.intensity = 0.0;
            }
            Some((_, pos, heading, on_foot, mode)) => {
                let origin = headlight_origin(*pos, *heading, &mount);
                transform.translation.x = origin.x;
                transform.translation.y = origin.y;
                transform.rotation = Quat::from_rotation_z(*heading - PI / 2.0);
                let lit = *on_foot && mode_wanted(*mode, clock.time_hours);
                light.intensity = if lit { FLASHLIGHT_INTENSITY } else { 0.0 };
            }
        }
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

// Tag shadow casters with Firefly occluders once: props get their catalog
// `occluder_radius` circle (0 = no shadow — bushes, decals, cones stay
// light), the truck + walker get body-sized shapes. Runs every frame but
// only touches entities missing the component (editor stamps new props).
// Missing catalog/kind = no shadow (decor must never break lighting).
#[allow(clippy::type_complexity)]
fn tag_occluders(
    mut commands: Commands,
    props: Query<(Entity, &crate::props::PropKind), (With<crate::props::PropTile>, Without<Occluder2d>)>,
    catalog: Option<Res<crate::props::PropCatalog>>,
    trucks: Query<Entity, (With<crate::drive::PlayerTruck>, Without<Occluder2d>)>,
    walkers: Query<(Entity, &Visibility), (With<crate::walk::PlayerWalker>, Without<Occluder2d>)>,
) {
    for (entity, kind) in &props {
        // Catalog rows state their own shadow (`occluder_radius`, 0 = none);
        // shadowless props are simply left alone (rechecked cheaply each
        // frame until their kind resolves — never an error).
        let radius = catalog
            .as_ref()
            .and_then(|c| c.get(&kind.0))
            .map(|d| d.occluder_radius)
            .unwrap_or(0.0);
        if radius > 0.5 {
            commands
                .entity(entity)
                .insert(Occluder2d::circle(radius).with_z_sorting(true));
        }
    }
    for entity in &trucks {
        commands.entity(entity).insert(
            Occluder2d::rectangle(150.0, 66.0).with_z_sorting(true),
        );
    }
    for (entity, vis) in &walkers {
        // Hidden walkers (owner back behind the wheel) stay shadowless —
        // the scene strips their occluder on hide, and re-tagging one here
        // would resurrect the ghost blob. Visible ones re-arm next frame.
        if *vis == Visibility::Hidden {
            continue;
        }
        commands
            .entity(entity)
            .insert(Occluder2d::circle(22.0).with_z_sorting(true));
    }
}

// Lighting window: clock slider, auto-cycle, light modes, darkness. The
// clock itself is `TimeOfDay` (see `crate::day_cycle`); this owns the rest.
// Runs in the egui pass (requires `EguiPlugin`).
fn lighting_ui_system(
    mut clock: ResMut<TimeOfDay>,
    mut cycle: ResMut<DayNightCycle>,
    mount: Res<HeadlightMount>,
    mut switches: Query<&mut PlayerLights, With<crate::players::Player>>,
    mut contexts: bevy_egui::EguiContexts,
    keys: Res<ButtonInput<KeyCode>>,
) {
    // `N` jumps straight to night for shadow ogling; `L` toggles (handled
    // in `toggle_lighting_ui` — kept separate so UI + key stay in sync).
    if keys.just_pressed(KeyCode::KeyN) {
        clock.time_hours = 0.0;
        cycle.ui_open = true;
    }
    if !cycle.ui_open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    bevy_egui::egui::Window::new(format!("Lighting ☀ {} (L)", clock_label(clock.time_hours)))
        .id("mtt_lighting_window".into())
        .default_size([300.0, 220.0])
        .resizable(true)
        .show(ctx, |ui| {
            let night = is_night(clock.time_hours);
            ui.label(if night { "🌙 night" } else { "☀ day" });
            let mut hours = clock.time_hours;
            if ui
                .add(
                    bevy_egui::egui::Slider::new(&mut hours, 0.0..=24.0)
                        .text("time")
                        .suffix("h"),
                )
                .changed()
            {
                clock.time_hours = wrap_time(hours);
            }
            ui.checkbox(&mut clock.auto_cycle, "auto-cycle day/night");
            let mut speed = clock.speed;
            if ui
                .add(
                    bevy_egui::egui::Slider::new(&mut speed, 0.0..=1.0)
                        .text("speed")
                        .suffix(" h/s"),
                )
                .changed()
            {
                clock.speed = speed.max(0.0);
            }
            ui.separator();
            // Per-player switches, set for the whole couch at once here
            // (pads toggle their own with `Y`). Mixed states read as-is per
            // option; picking one unifies everyone.
            let head_state = {
                let mut modes: Vec<HeadlightMode> =
                    switches.iter().map(|l| l.headlight).collect();
                modes.sort_by_key(|m| *m as u8);
                modes.dedup();
                modes
            };
            let flash_state = {
                let mut modes: Vec<HeadlightMode> =
                    switches.iter().map(|l| l.flashlight).collect();
                modes.sort_by_key(|m| *m as u8);
                modes.dedup();
                modes
            };
            ui.horizontal(|ui| {
                ui.label("headlights:").on_hover_text("All players (pads: Y)");
                for mode in [HeadlightMode::Auto, HeadlightMode::On, HeadlightMode::Off] {
                    let name = match mode {
                        HeadlightMode::Auto => "Auto",
                        HeadlightMode::On => "On",
                        HeadlightMode::Off => "Off",
                    };
                    let current = head_state.len() == 1 && head_state[0] == mode;
                    if ui.selectable_label(current, name).clicked() {
                        for mut l in &mut switches {
                            l.headlight = mode;
                        }
                    }
                }
                if head_state.len() > 1 {
                    ui.small("(mixed)");
                }
            });
            ui.horizontal(|ui| {
                ui.label("flashlight:")
                    .on_hover_text("Hand-held cone + glow while on foot — all players (pads: Y)");
                for mode in [HeadlightMode::Auto, HeadlightMode::On, HeadlightMode::Off] {
                    let name = match mode {
                        HeadlightMode::Auto => "Auto",
                        HeadlightMode::On => "On",
                        HeadlightMode::Off => "Off",
                    };
                    let current = flash_state.len() == 1 && flash_state[0] == mode;
                    if ui.selectable_label(current, name).clicked() {
                        for mut l in &mut switches {
                            l.flashlight = mode;
                        }
                    }
                }
                if flash_state.len() > 1 {
                    ui.small("(mixed)");
                }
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
                clock.time_hours = 0.0;
            }
            ui.small(format!(
                "ambient {:.2} · moon {:.2} · cone {:.0}px · {:.0}°/{:.0}° · mount +{:.0}px",
                ambient_brightness_for(
                    clock.time_hours,
                    night_floor_for(cycle.darkness)
                ),
                moon_wash_for(clock.time_hours, cycle.darkness),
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
    fn y_button_cycles_auto_on_off() {
        use HeadlightMode as M;
        assert_eq!(cycle_light_mode(M::Auto), M::On);
        assert_eq!(cycle_light_mode(M::On), M::Off);
        assert_eq!(cycle_light_mode(M::Off), M::Auto);
        // Fresh players start Auto/Auto (historic night behavior).
        assert_eq!(PlayerLights::default().headlight, M::Auto);
        assert_eq!(PlayerLights::default().flashlight, M::Auto);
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
    fn walker_lantern_is_a_tight_pool() {
        // The ambient pool stays small on purpose (~a body-length each way)
        // so the night still feels dark outside it — the flashlight cone
        // does the real seeing, not the glow.
        assert!((LANTERN_RADIUS - 130.0).abs() < 1e-6);
        assert!(LANTERN_RADIUS < FLASHLIGHT_RADIUS);
    }

    #[test]
    fn night_detector_matches_headlight_hours() {
        assert!(is_night(0.0));
        assert!(is_night(22.0));
        assert!(!is_night(12.0));
        assert!(!is_night(10.0));
    }

    #[test]
    fn headlight_modes_follow_night_manual_wins() {
        // `mode_wanted` is the shared Auto/On/Off core behind headlights,
        // lantern, and flashlight — spot-check it through all three modes.
        assert!(!mode_wanted(HeadlightMode::Auto, 12.0));
        assert!(mode_wanted(HeadlightMode::Auto, 0.0));
        assert!(!mode_wanted(HeadlightMode::Off, 0.0));
        assert!(mode_wanted(HeadlightMode::On, 12.0));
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
