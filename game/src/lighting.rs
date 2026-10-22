//! Day/night lighting + shadows (`lighting`).
//!
//! Real lights come from `bevy_firefly` (Firefly): one [`FireflyConfig`] on
//! the follow camera drives the ambient day/night level, while entities carry
//! [`PointLight2d`] (truck headlight cone, walker lantern + flashlight,
//! on-foot vision omni, per-shot muzzle pops, moon fill) and [`Occluder2d`]
//! (trees, truck, walker) for dynamic soft shadows.
//!
//! The clock lives next door in [`crate::day_cycle`] ([`TimeOfDay`]) — this
//! module only turns hours into light. The headlight cone mount is
//! per-vehicle ([`HeadlightMount`], resolved from `<arcade headlight_*>`).
//!
//! Gunfeel ([`MuzzleFlash`]) is a standing pop light per slot that the
//! usable-items bridge (`crate::usable_items`) re-kicks on every shot and
//! that fades here; the on-foot
//! line-of-sight omni ([`VisionLight`], [`LineOfSightMode`]) widens the
//! walker view to all directions, dimming daylight to overcast while it
//! matters (Firefly ambient can't cast shadows, so bright noon would wash
//! the vision out — see [`los_dimmed_ambient`]).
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
// Muzzle flash: one PERSISTENT pop light per couch slot, parked at its
// owner's muzzle tip. The gun bridge *kicks* it (see [`MuzzleFlash::kick`])
// on every shot and the tick below fades it — light-only v1, no sprite, no
// new art. Persistent on purpose: spawning a fresh light entity per shot
// raced Firefly's visibility pipeline (first frame sits at the origin
// until transform propagation + the 0.1s visibility timer, while the pop
// only lived 0.07s), so rapid fire rendered erratically. A standing light
// is always extracted + visible; only its intensity pulses. Bright + tiny
// so it kicks the night without white-ing out the aim.
pub const MUZZLE_FLASH_COLOR: (u8, u8, u8) = (255, 200, 110);
pub const MUZZLE_FLASH_RADIUS: f32 = 210.0;
pub const MUZZLE_FLASH_INTENSITY: f32 = 2.4;
pub const MUZZLE_FLASH_LIFETIME: f32 = 0.2;
// Flash rides above the other small lights so the pop never z-fights the
// lantern cone on the same frame.
pub const MUZZLE_FLASH_Z: f32 = 6.0;
// Bullet-impact flash: a small warm pop where a round hits a tree, a prop
// or a player. Same standing-light trick as the muzzle pop (a fresh light
// entity per impact races Firefly's visibility pipeline and never shows
// up in time), so a small pool of them waits in the world and each impact
// snaps one to the spot and kicks it. Without it, night firefights were
// invisible unless you happened to be inside your own light.
pub const IMPACT_FLASH_COLOR: (u8, u8, u8) = (255, 165, 80);
pub const IMPACT_FLASH_RADIUS: f32 = 190.0;
pub const IMPACT_FLASH_INTENSITY: f32 = 3.0;
pub const IMPACT_FLASH_LIFETIME: f32 = 0.28;
// How many standing impact lights the world keeps. A ring of eight covers
// a burst of machine-gun fire without the pops fighting each other.
pub const IMPACT_FLASH_POOL: usize = 8;
// The impact pop sits above the muzzle pop so the two never z-fight.
pub const IMPACT_FLASH_Z: f32 = 6.5;
// On-foot line of sight: a shadow-casting omni "vision" light per walker.
// Trees already occlude Firefly point lights, so a lit omni hides whatever
// sits behind a trunk — the same way the flashlight cone does at night.
// Daylight needs help though: Firefly ambient is unshadowed by design, so
// at noon every vision light is invisible. The dim modes below pull the
// global ambient down to an overcast ceiling while LOS matters, and the
// vision pool re-reveals the ground around your feet (blocked by trunks).
pub const VISION_RADIUS: f32 = 700.0;
pub const VISION_INTENSITY: f32 = 1.8;
// Overcast ceiling for the LOS dim modes: bright enough to walk by,
// dark enough that trunk shadows read as hiding spots (ambient 1.0 noon
// drops here while LOS dims; nights already sit below it, untouched).
pub const LOS_DAY_DIM: f32 = 0.35;

// Which headlight behavior the player picked in the lighting window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HeadlightMode {
    // On at night, off by day.
    #[default]
    Auto,
    On,
    Off,
}

// On-foot line-of-sight policy (lighting window, one world — one sky).
// Firefly can only hide things behind occluders when the ambient is dim,
// so every mode except `Off`/`NightOnly` pulls daylight down to
// [`LOS_DAY_DIM`] while it matters. Vision itself is always on-foot only
// (vehicles keep their headlights — car LOS is future work).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LineOfSightMode {
    // Current look: no vision light, no dimming.
    #[default]
    Off,
    // Vision omni joins the walker at night only; days stay bright
    // (flashlight shadows already hide things after dark — this just
    // widens the night view to all directions).
    NightOnly,
    // On foot: dim noon to overcast + light the vision omni, so trunks
    // hide what sits behind them. Driving restores full daylight.
    OnFootDim,
    // Dim whenever the toggle is on, even with nobody on foot (stealth
    // testing look — drivers lose their daylight too).
    AlwaysDim,
}

impl LineOfSightMode {
    // Short label for the lighting window radio row. Pure.
    pub fn label(self) -> &'static str {
        match self {
            LineOfSightMode::Off => "Off",
            LineOfSightMode::NightOnly => "Night",
            LineOfSightMode::OnFootDim => "On-foot dim",
            LineOfSightMode::AlwaysDim => "Always dim",
        }
    }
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
    // Per-shot muzzle-flash light (checkbox in the lighting window).
    // Default ON: guns kick the night for a frame.
    pub muzzle_flash: bool,
    // On-foot line-of-sight policy (radio in the lighting window).
    // Default OFF so the current look is unchanged until toggled.
    pub los: LineOfSightMode,
}

impl Default for DayNightCycle {
    fn default() -> Self {
        DayNightCycle {
            darkness: DEFAULT_DARKNESS,
            ui_open: false,
            muzzle_flash: true,
            los: LineOfSightMode::Off,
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

// Pop-light brightness mid-pop: an eased fade from `peak` to 0 over
// `lifetime`. The curve is quadratic (fast initial drop, long soft
// tail) rather than linear: a linear pop reads as a harsh strobe (it
// holds half its brightness for half its life), while the eased one
// reads as a flash that settles. Garbage/expired reads as dark (never
// NaN out). Pure.
pub fn pop_brightness(age: f32, lifetime: f32, peak: f32) -> f32 {
    if !age.is_finite() || !lifetime.is_finite() || !peak.is_finite() {
        return 0.0;
    }
    if lifetime <= 0.0 || peak <= 0.0 || age < 0.0 || age >= lifetime {
        return 0.0;
    }
    let remaining = 1.0 - age / lifetime;
    peak * remaining * remaining
}

// Whether this walker's vision omni should be lit: always on-foot only,
// gated by policy (+ night for `NightOnly`). Pure.
pub fn vision_wanted(mode: LineOfSightMode, on_foot: bool, time_hours: f32) -> bool {
    if !on_foot {
        return false;
    }
    match mode {
        LineOfSightMode::Off => false,
        LineOfSightMode::NightOnly => is_night(time_hours),
        LineOfSightMode::OnFootDim | LineOfSightMode::AlwaysDim => true,
    }
}

// Dimmed ambient for the LOS policy: `NightOnly`/`Off` never touch the
// sky; `OnFootDim` ceilings daylight while anyone is on foot; `AlwaysDim`
// ceilings it whenever the toggle is on. Nights already sit below the
// ceiling, so `min` leaves them untouched. Pure.
pub fn los_dimmed_ambient(base: f32, mode: LineOfSightMode, on_foot_any: bool) -> f32 {
    if !base.is_finite() {
        return base;
    }
    match mode {
        LineOfSightMode::Off | LineOfSightMode::NightOnly => base,
        LineOfSightMode::OnFootDim => {
            if on_foot_any {
                base.min(LOS_DAY_DIM)
            } else {
                base
            }
        }
        LineOfSightMode::AlwaysDim => base.min(LOS_DAY_DIM),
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

// Marker on an on-foot vision omni (one per couch slot, glued to its
// owner's walker; lit per `vision_wanted`, blocked by trunk occluders).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisionLight {
    pub owner: crate::players::PlayerId,
}

// A request for an impact pop: "put a small light here". Sent by whatever
// caused the impact (the bullet bridge today) so the lighting module stays
// the only place that owns light entities.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct ImpactFlash {
    pub pos: Vec2,
}

// One standing impact pop (see [`IMPACT_FLASH_POOL`]). The trigger snaps it
// to the impact spot and kicks it; the tick fades it back to dark.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ImpactPop {
    // Which pool light this is (stable id — query order is not guaranteed).
    pub slot: usize,
    pub age: f32,
    pub lifetime: f32,
    pub peak: f32,
}

impl ImpactPop {
    // Dark standing pop. Pure constructor (spawned once in `spawn_lights`).
    pub fn fresh(slot: usize) -> Self {
        ImpactPop {
            slot,
            age: f32::INFINITY,
            lifetime: IMPACT_FLASH_LIFETIME,
            peak: IMPACT_FLASH_INTENSITY,
        }
    }

    // Re-arm to full brightness at the impact spot. Pure.
    pub fn kick(&mut self) {
        self.age = 0.0;
    }

    // Point light for the pop: warm omni, no shadow casting (the muzzle
    // pop's rules — a shadow-casting light that lives for a fraction of a
    // second only flickers). Pure.
    pub fn light() -> PointLight2d {
        PointLight2d {
            color: Color::srgb_u8(
                IMPACT_FLASH_COLOR.0,
                IMPACT_FLASH_COLOR.1,
                IMPACT_FLASH_COLOR.2,
            ),
            intensity: 0.0,
            radius: IMPACT_FLASH_RADIUS,
            angle: LightAngle::FULL,
            cast_shadows: false,
            ..default()
        }
    }
}

// Which pool light the next impact uses (round robin). A resource so the
// trigger and the tick agree on the ring order.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImpactFlashPool {
    next: usize,
}

impl ImpactFlashPool {
    // The pool index the next impact should use.
    pub fn next_slot(&mut self) -> usize {
        if IMPACT_FLASH_POOL == 0 {
            return 0;
        }
        let slot = self.next % IMPACT_FLASH_POOL;
        self.next = (self.next + 1) % IMPACT_FLASH_POOL;
        slot
    }
}

// Standing muzzle pop for one couch slot (see the constant docs for why
// it persists instead of spawning per shot). The gun bridge snaps the
// transform to the muzzle tip + calls [`MuzzleFlash::kick`] on every shot;
// the tick system fades `PointLight2d.intensity` via
// `pop_brightness` the rest of the time.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct MuzzleFlash {
    pub owner: crate::players::PlayerId,
    pub age: f32,
    pub lifetime: f32,
    pub peak: f32,
}

impl MuzzleFlash {
    // Dark standing pop for this owner. Pure constructor (spawned once in
    // `spawn_lights`; the bridge kicks it, the tick fades it).
    pub fn fresh(owner: crate::players::PlayerId) -> Self {
        MuzzleFlash {
            owner,
            age: f32::INFINITY,
            lifetime: MUZZLE_FLASH_LIFETIME,
            peak: MUZZLE_FLASH_INTENSITY,
        }
    }

    // Re-arm to full `peak` brightness: called once per bullet fired, so
    // every shot reads even when the previous pop hasn't faded yet. Pure.
    pub fn kick(&mut self) {
        self.age = 0.0;
    }

    // Point light for the pop: warm omni, no shadow casting (cheap —
    // see the constant docs). Pure.
    pub fn light() -> PointLight2d {
        PointLight2d {
            color: Color::srgb_u8(
                MUZZLE_FLASH_COLOR.0,
                MUZZLE_FLASH_COLOR.1,
                MUZZLE_FLASH_COLOR.2,
            ),
            intensity: 0.0,
            radius: MUZZLE_FLASH_RADIUS,
            angle: LightAngle::FULL,
            cast_shadows: false,
            ..default()
        }
    }
}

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
            .init_resource::<ImpactFlashPool>()
            .add_message::<ImpactFlash>()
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
                    follow_vision_light,
                    tick_muzzle_flash,
                    kick_impact_flashes,
                    tick_impact_flashes,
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

// Spawn one headlight cone + lantern + flashlight + vision omni + muzzle
// pop per couch slot (up to `MAX_PLAYERS`), each glued to its owner's body
// per frame. Spawn values mirror [`HeadlightMount::default`] — the follow
// systems overwrite them per frame, so a catalog-set mount applies from the
// first frame on. Slots with no live player stay dark (intensity forced to
// 0 by the follow systems; the muzzle pop starts dark until kicked).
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
        // LOS vision omni: all-directions "eyes" for the walker. Dark by
        // default (`Off`); the follow system lights it per policy. Shadow
        // casting is the whole point — trunks occlude it.
        commands.spawn((
            VisionLight { owner },
            PointLight2d {
                color: Color::srgb_u8(255, 240, 220),
                intensity: 0.0,
                radius: VISION_RADIUS,
                angle: LightAngle::FULL,
                cast_shadows: true,
                ..default()
            },
            Transform::from_xyz(0.0, 0.0, 5.0),
        ));
        // Muzzle pop: standing light for this slot, dark until the gun
        // bridge kicks it per shot (see `MuzzleFlash`). Slots with no live
        // player are never kicked, so they stay dark.
        commands.spawn((
            MuzzleFlash::fresh(owner),
            MuzzleFlash::light(),
            Transform::from_xyz(0.0, 0.0, MUZZLE_FLASH_Z),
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
    // Impact pops: a small ring of standing lights, all dark until an
    // impact kicks one (see `ImpactPop`).
    for slot in 0..IMPACT_FLASH_POOL {
        commands.spawn((
            ImpactPop::fresh(slot),
            ImpactPop::light(),
            Transform::from_xyz(0.0, 0.0, IMPACT_FLASH_Z),
        ));
    }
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

// Push the clock into the camera ambient + moon fill each frame. LOS dim
// modes ceiling the ambient (see `los_dimmed_ambient`) so trunk shadows
// can hide things on foot even at noon.
fn sync_ambient(
    clock: Res<TimeOfDay>,
    cycle: Res<DayNightCycle>,
    on_foot: Query<&crate::avatar::AvatarMode, With<crate::players::Player>>,
    mut configs: Query<&mut FireflyConfig>,
    mut moon: Query<&mut PointLight2d, With<MoonFill>>,
) {
    let floor = night_floor_for(cycle.darkness);
    let base = ambient_brightness_for(clock.time_hours, floor);
    let on_foot_any = on_foot.iter().any(|a| a.on_foot());
    let brightness = los_dimmed_ambient(base, cycle.los, on_foot_any);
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
        (
            &crate::players::Player,
            &crate::drive::DriveState,
            &PlayerLights,
            Option<&crate::vehicles::PlayerVehicle>,
        ),
        With<crate::players::Player>,
    >,
    clock: Res<TimeOfDay>,
    mount: Res<HeadlightMount>,
    mut query: Query<(&HeadlightCone, &mut Transform, &mut PointLight2d)>,
) {
    let cars: Vec<(crate::players::PlayerId, Vec2, f32, HeadlightMode, HeadlightMount)> = players
        .iter()
        .map(|(p, c, l, vehicle)| {
            // Each rig hangs its own headlight (the mount is per vehicle).
            let mount = vehicle
                .map(|vehicle| vehicle.mount)
                .unwrap_or(*mount);
            (p.id, c.pos, c.heading, l.headlight, mount)
        })
        .collect();
    for (cone, mut transform, mut light) in &mut query {
        match cars.iter().find(|(id, _, _, _, _)| *id == cone.owner) {
            None => {
                light.intensity = 0.0;
            }
            Some((_, pos, heading, mode, mount)) => {
                let origin = headlight_origin(*pos, *heading, mount);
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

// Each walker's vision omni: glued to its owner's feet, lit per the LOS
// policy (`vision_wanted`). On-foot only by design — vehicles keep their
// headlights (car LOS is future work). Slots with no live player stay dark.
fn follow_vision_light(
    players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::walk::WalkState,
        ),
        With<crate::players::Player>,
    >,
    clock: Res<TimeOfDay>,
    cycle: Res<DayNightCycle>,
    mut query: Query<(&VisionLight, &mut Transform, &mut PointLight2d)>,
) {
    let feet: Vec<(crate::players::PlayerId, Vec2, bool)> = players
        .iter()
        .map(|(p, a, w)| (p.id, w.pos, a.on_foot()))
        .collect();
    for (sight, mut transform, mut light) in &mut query {
        match feet.iter().find(|(id, _, _)| *id == sight.owner) {
            None => {
                light.intensity = 0.0;
            }
            Some((_, pos, on_foot)) => {
                transform.translation.x = pos.x;
                transform.translation.y = pos.y;
                light.intensity = if vision_wanted(cycle.los, *on_foot, clock.time_hours) {
                    VISION_INTENSITY
                } else {
                    0.0
                };
            }
        }
    }
}

// Age every standing muzzle pop, fading its light linearly
// (`pop_brightness`). Never despawns — the bridge re-kicks to
// full bright on every shot, so rapid fire re-pops instead of churning
// entities through the render pipeline. A disabled toggle pins the pop
// dark (the leftover fade never leaks a frame). Garbage `dt` is ignored
// (the pop freezes a frame rather than jumping).
fn tick_muzzle_flash(
    time: Res<Time>,
    cycle: Res<DayNightCycle>,
    mut pops: Query<(&mut MuzzleFlash, &mut PointLight2d)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    for (mut pop, mut light) in &mut pops {
        if !cycle.muzzle_flash {
            pop.age = pop.lifetime;
            light.intensity = 0.0;
            continue;
        }
        // Bounded age: past `lifetime` the pop is fully dark, so freeze
        // there instead of accumulating float error over a long session.
        pop.age = (pop.age + dt).min(pop.lifetime);
        light.intensity = pop_brightness(pop.age, pop.lifetime, pop.peak);
    }
}

// Kick the standing impact pops: every impact request snaps the next
// pool light to the hit spot and re-arms it to full brightness. A
// standing light is already extracted + visible, so the pop shows up on
// the very frame it is kicked (a freshly spawned light would not).
fn kick_impact_flashes(
    mut requests: MessageReader<ImpactFlash>,
    mut pool: ResMut<ImpactFlashPool>,
    mut pops: Query<(&mut ImpactPop, &mut Transform)>,
) {
    for request in requests.read() {
        // Round-robin over the pool: a burst of rounds re-uses the same few
        // lights instead of stacking dozens of them on one spot.
        let slot = pool.next_slot();
        for (mut pop, mut transform) in &mut pops {
            if pop.slot != slot {
                continue;
            }
            transform.translation.x = request.pos.x;
            transform.translation.y = request.pos.y;
            pop.kick();
            break;
        }
    }
}

// Age every standing impact pop, fading its light out linearly. Never
// despawns — the kick re-arms it, so rapid fire re-pops instead of
// churning entities through the render pipeline. Garbage `dt` is ignored
// (the pop freezes a frame rather than jumping).
fn tick_impact_flashes(
    time: Res<Time>,
    mut pops: Query<(&mut ImpactPop, &mut PointLight2d)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    for (mut pop, mut light) in &mut pops {
        // Bounded age: past `lifetime` the pop is fully dark, so freeze
        // there instead of accumulating float error over a long session.
        pop.age = (pop.age + dt).min(pop.lifetime);
        light.intensity = pop_brightness(pop.age, pop.lifetime, pop.peak);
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
// light), the truck gets a body-sized rectangle. Runs every frame but
// only touches entities missing the component (editor stamps new props).
// Missing catalog/kind = no shadow (decor must never break lighting).
//
// WALKERS DELIBERATELY GET NO OCCLUDER. A walker's body sat exactly
// inside their own lantern (and the line-of-sight omni), so their own
// shadow was cast by a light that was inside it: the shadow edge
// quantised against the low-resolution lightmap and the light flickered
// while walking. The truck keeps its shadow (its headlights sit well
// clear of the body).
#[allow(clippy::type_complexity)]
fn tag_occluders(
    mut commands: Commands,
    props: Query<
        (Entity, &crate::props::PropKind, &Visibility),
        (With<crate::props::PropTile>, Without<Occluder2d>),
    >,
    catalog: Option<Res<crate::props::PropCatalog>>,
    trucks: Query<Entity, (With<crate::drive::PlayerTruck>, Without<Occluder2d>)>,
) {
    for (entity, kind, vis) in &props {
        // Culled props (hidden by the view-distance culler) stay
        // shadowless — a hidden sprite with a live occluder leaves a ghost
        // blob in the dark. The culler strips the occluder when the prop
        // goes out of view; this re-arms it when the prop comes back.
        if *vis == Visibility::Hidden {
            continue;
        }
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
}

// Lighting window: clock slider, auto-cycle, light modes, darkness. The
// clock itself is `TimeOfDay` (see `crate::day_cycle`); this owns the rest.
// Runs in the egui pass (requires `EguiPlugin`).
fn lighting_ui_system(
    mut clock: ResMut<TimeOfDay>,
    mut cycle: ResMut<DayNightCycle>,
    mount: Res<HeadlightMount>,
    mut switches: Query<&mut PlayerLights, With<crate::players::Player>>,
    walkers: Query<&crate::avatar::AvatarMode, With<crate::players::Player>>,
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
            ui.separator();
            // Gunfeel: one short light pop per shot at the muzzle tip.
            ui.checkbox(&mut cycle.muzzle_flash, "muzzle flash").on_hover_text(
                "Short warm light burst at the muzzle on every shot (light only, no sprite)",
            );
            // On-foot line of sight: which dim policy the vision omni uses.
            // One world, one sky — the radio sets every couch player at once.
            ui.horizontal(|ui| {
                ui.label("line-of-sight:").on_hover_text(
                    "On-foot vision blocked by trees (like flashlight shadows, but all around you). \
                     Dim modes pull daylight to overcast so trunks hide things even at noon. \
                     Vehicles keep headlights — car LOS is future work.",
                );
                for mode in [
                    LineOfSightMode::Off,
                    LineOfSightMode::NightOnly,
                    LineOfSightMode::OnFootDim,
                    LineOfSightMode::AlwaysDim,
                ] {
                    if ui
                        .selectable_label(cycle.los == mode, mode.label())
                        .on_hover_text(match mode {
                            LineOfSightMode::Off => "Current look: no vision light, no dimming.",
                            LineOfSightMode::NightOnly => {
                                "Vision glow joins you on foot at night only; days stay bright."
                            }
                            LineOfSightMode::OnFootDim => {
                                "On foot: dim noon to overcast + vision glow (trunks hide things). Driving restores full day."
                            }
                            LineOfSightMode::AlwaysDim => {
                                "Dim whenever on, even with nobody on foot (drivers lose daylight too)."
                            }
                        })
                        .clicked()
                    {
                        cycle.los = mode;
                    }
                }
            });
            if cycle.los != LineOfSightMode::Off {
                ui.small(format!(
                    "👁 {} · vision {:.0}px · day ceiling {:.2}",
                    cycle.los.label(),
                    VISION_RADIUS,
                    LOS_DAY_DIM,
                ));
            }
            if ui.small_button("midnight (N)").clicked() {
                clock.time_hours = 0.0;
            }
            // Live readout: ambient AFTER the LOS ceiling (what you see),
            // so the dim modes are checkable without eyeballing it.
            let on_foot_any = walkers.iter().any(|a| a.on_foot());
            let live_ambient = los_dimmed_ambient(
                ambient_brightness_for(
                    clock.time_hours,
                    night_floor_for(cycle.darkness)
                ),
                cycle.los,
                on_foot_any,
            );
            ui.small(format!(
                "ambient {:.2} · moon {:.2} · cone {:.0}px · {:.0}°/{:.0}° · mount +{:.0}px",
                live_ambient,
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
    fn impact_pool_hands_out_slots_in_a_ring() {
        let mut pool = ImpactFlashPool::default();
        let mut seen = Vec::new();
        for _ in 0..IMPACT_FLASH_POOL {
            seen.push(pool.next_slot());
        }
        // Every slot used exactly once, then it starts over.
        let mut sorted = seen.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..IMPACT_FLASH_POOL).collect::<Vec<_>>());
        assert_eq!(pool.next_slot(), seen[0]);
    }

    #[test]
    fn impact_pops_start_dark_and_kick_to_bright() {
        let mut pop = ImpactPop::fresh(3);
        assert_eq!(pop.slot, 3);
        assert!(pop.age.is_infinite(), "a fresh pop must be dark");
        let light = ImpactPop::light();
        assert_eq!(light.intensity, 0.0);
        assert!((light.radius - IMPACT_FLASH_RADIUS).abs() < 1e-6);
        assert!(!light.cast_shadows, "a pop must not cast shadows");
        // Kicking re-arms the fade from zero.
        pop.kick();
        assert_eq!(pop.age, 0.0);
        assert!(pop_brightness(pop.age, pop.lifetime, pop.peak) > 0.0);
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

    #[test]
    fn new_toggles_default_to_flash_on_los_off() {
        // Requested defaults: guns pop out of the box, vision stays off
        // so the current look is unchanged until toggled.
        let cycle = DayNightCycle::default();
        assert!(cycle.muzzle_flash);
        assert_eq!(cycle.los, LineOfSightMode::Off);
    }

    #[test]
    fn muzzle_flash_fades_softly_then_dies() {
        // The fade is eased, not linear: at half the lifetime the pop is
        // already down to a quarter (a linear fade held half its
        // brightness for half its life, which read as a harsh strobe).
        let peak = MUZZLE_FLASH_INTENSITY;
        let life = MUZZLE_FLASH_LIFETIME;
        assert!((pop_brightness(0.0, life, peak) - peak).abs() < 1e-6);
        let half = pop_brightness(life * 0.5, life, peak);
        assert!((half - peak * 0.25).abs() < 1e-5, "half: {half}");
        // The tail is soft: the last quarter of the life is faint.
        let tail = pop_brightness(life * 0.75, life, peak);
        assert!(tail < peak * 0.1, "tail: {tail}");
        assert_eq!(pop_brightness(life, life, peak), 0.0);
        assert_eq!(pop_brightness(life + 1.0, life, peak), 0.0);
        // Garbage never lights (or NaNs out).
        assert_eq!(pop_brightness(f32::NAN, life, peak), 0.0);
        assert_eq!(pop_brightness(0.0, 0.0, peak), 0.0);
        assert_eq!(pop_brightness(-1.0, life, peak), 0.0);
    }

    #[test]
    fn muzzle_pop_constructor_matches_constants() {
        let pop = MuzzleFlash::fresh(crate::players::PlayerId(0));
        assert_eq!(pop.owner, crate::players::PlayerId(0));
        assert!((pop.lifetime - MUZZLE_FLASH_LIFETIME).abs() < 1e-9);
        assert!((pop.peak - MUZZLE_FLASH_INTENSITY).abs() < 1e-6);
        // Fresh pops spawn dark (kicks light them).
        assert_eq!(pop_brightness(pop.age, pop.lifetime, pop.peak), 0.0);
        let light = MuzzleFlash::light();
        assert_eq!(light.intensity, 0.0);
        assert!((light.radius - MUZZLE_FLASH_RADIUS).abs() < 1e-6);
        assert!(!light.cast_shadows);
    }

    #[test]
    fn muzzle_kick_rearms_full_bright_per_bullet() {
        // Every bullet kicks, even mid-fade — this is the 1:1 guarantee:
        // no shot can render dimmer just because the last pop lingered.
        let mut pop = MuzzleFlash::fresh(crate::players::PlayerId(1));
        pop.kick();
        assert_eq!(pop.age, 0.0);
        assert!((pop_brightness(pop.age, pop.lifetime, pop.peak) - pop.peak).abs() < 1e-6);
        // Half-faded, then another bullet lands: back to full peak.
        pop.age = pop.lifetime * 0.5;
        pop.kick();
        assert!((pop_brightness(pop.age, pop.lifetime, pop.peak) - pop.peak).abs() < 1e-6);
    }

    #[test]
    fn vision_is_always_on_foot_only() {
        // Driving never lights the omni — car LOS is future work.
        for mode in [
            LineOfSightMode::Off,
            LineOfSightMode::NightOnly,
            LineOfSightMode::OnFootDim,
            LineOfSightMode::AlwaysDim,
        ] {
            assert!(!vision_wanted(mode, false, 0.0), "{mode:?}");
            assert!(!vision_wanted(mode, false, 12.0), "{mode:?}");
        }
        // On foot: Off stays dark everywhere.
        assert!(!vision_wanted(LineOfSightMode::Off, true, 0.0));
        assert!(!vision_wanted(LineOfSightMode::Off, true, 12.0));
        // NightOnly follows the night detector.
        assert!(vision_wanted(LineOfSightMode::NightOnly, true, 0.0));
        assert!(!vision_wanted(LineOfSightMode::NightOnly, true, 12.0));
        // Dim modes light the omni day and night.
        assert!(vision_wanted(LineOfSightMode::OnFootDim, true, 12.0));
        assert!(vision_wanted(LineOfSightMode::OnFootDim, true, 0.0));
        assert!(vision_wanted(LineOfSightMode::AlwaysDim, true, 12.0));
    }

    #[test]
    fn los_dimming_ceilings_day_leaves_night() {
        let noon = 1.0;
        let night = 0.10;
        // Off + NightOnly never touch the sky.
        assert_eq!(los_dimmed_ambient(noon, LineOfSightMode::Off, true), noon);
        assert_eq!(
            los_dimmed_ambient(noon, LineOfSightMode::NightOnly, true),
            noon
        );
        // OnFootDim: noon drops to the overcast ceiling on foot, stays
        // bright behind the wheel; nights pass through either way.
        assert!((los_dimmed_ambient(noon, LineOfSightMode::OnFootDim, true) - LOS_DAY_DIM).abs() < 1e-6);
        assert_eq!(
            los_dimmed_ambient(noon, LineOfSightMode::OnFootDim, false),
            noon
        );
        assert_eq!(
            los_dimmed_ambient(night, LineOfSightMode::OnFootDim, true),
            night
        );
        // AlwaysDim ceilings even with nobody on foot.
        assert!((los_dimmed_ambient(noon, LineOfSightMode::AlwaysDim, false) - LOS_DAY_DIM).abs() < 1e-6);
        assert_eq!(
            los_dimmed_ambient(night, LineOfSightMode::AlwaysDim, false),
            night
        );
    }

    #[test]
    fn los_labels_cover_every_mode() {
        // The window radio renders these — one distinct label each.
        let mut labels = vec![
            LineOfSightMode::Off.label(),
            LineOfSightMode::NightOnly.label(),
            LineOfSightMode::OnFootDim.label(),
            LineOfSightMode::AlwaysDim.label(),
        ];
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), 4, "{labels:?}");
    }
}
