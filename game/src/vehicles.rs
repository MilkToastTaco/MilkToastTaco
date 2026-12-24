//! Vehicle catalog + switching (`vehicles`).
//!
//! Bridges the data-driven sim (`crate::vehicle_system`, i.e.
//! `game/src/gameplay/vehicle_system/`) and the Bevy freeroam world:
//! - [`VehicleCatalog`] lists every `data/vehicles/*/*.xml` def with its
//!   resolved arcade tuning ([`DriveParams`]) + top-down art path.
//! - [`PlayerVehicle`] is the per-player vehicle state (one per player
//!   entity): which rig they drive, how it drives, how it looks and
//!   where its headlight hangs. Every couch player owns their own —
//!   switching rigs never touches anyone else's truck.
//! - [`CurrentVehicle`] is the game-wide default (the rig a player starts
//!   with, and the fallback for a player with no [`PlayerVehicle`] yet).
//! - [`SwitchVehicle`] messages request a switch for ONE player (sent by
//!   the overlay vehicle menu, or any future shop/garage UI).
//! - [`VehiclesPlugin`] builds the catalog at startup, honours the
//!   `--vehicle <stem>` CLI override, and keeps params + sprite in sync.
//!
//! Art fallback: a vehicle with no `image="..."` — or whose file is missing
//! on disk — resolves to [`DEFAULT_VEHICLE_FILE`] (the Ram 2500 top-down),
//! so the only guaranteed top-down sprites cover every def. The overlay
//! badges fallback entries so missing art is visible, not silent.

use crate::drive::{DriveParams, DriveState, DriveVisual, HeadlightMount, PlayerTruck};
use crate::scene::{resolve_assets_dir, RendererArgs, DEFAULT_VEHICLE_FILE, TRUCK_SIZE};
use crate::vehicle_system::vehicle_arcade::{self, ArcadeSpec};
use crate::vehicle_system::vehicle_defs::{VehicleDef, VehiclePartDef};
use crate::vehicle_system::vehicle_system::{discover_data_dir, VehicleSystem};
use bevy::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

// One drivable entry: display facts + resolved arcade tuning + art.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub family: String,
    pub year: Option<i32>,
    pub description: String,
    /// Bevy asset path under root `assets/` (always loadable — falls back
    /// to [`DEFAULT_VEHICLE_FILE`] when the def states nothing usable).
    pub asset_file: String,
    /// True when [`asset_file`](VehicleEntry::asset_file) is the fallback
    /// rather than the def's own art.
    pub uses_fallback_art: bool,
    pub params: DriveParams,
    pub sprite_scale: f32,
    pub sprite_rotation_deg: f32,
    pub collision_size: Vec2,
    // Night headlight mount from the def's `<arcade headlight_*>` attrs
    // (drives the Firefly cone in `crate::lighting`).
    pub headlight: HeadlightMount,
    pub top_speed_kmh: f64,
    pub mass_kg: f64,
    /// Tracked rigs use independent left/right track commands.
    pub tracked: bool,
    pub track_turn_rate: f32,
    pub articulated_parts: Vec<VehiclePartDef>,
}

// Full showroom, sorted by (category, name) for a stable menu order.
#[derive(Resource, Debug, Clone)]
pub struct VehicleCatalog {
    pub entries: Vec<VehicleEntry>,
}

impl VehicleCatalog {
    pub fn get(&self, id: &str) -> Option<&VehicleEntry> {
        self.entries
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(id.trim()))
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.id.eq_ignore_ascii_case(id.trim()))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

// Actively-driven vehicle (the game-wide default). `generation` bumps on
// every switch so the visual-sync system can re-texture the sprite exactly
// once per change.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct CurrentVehicle {
    pub id: String,
    pub index: usize,
    pub generation: u64,
}

// One player's own vehicle — the per-player state of the garage. A
// component on the player entity (see `crate::players`), so every couch
// player owns their rig: switching trucks never re-tunes anyone else's
// car, and the driving model, the sprite and the headlight all read
// THEIR vehicle.
//
// The game-wide [`CurrentVehicle`] is the default a player starts with
// (and the fallback for a player whose component has not been seeded
// yet).
#[derive(Component, Debug, Clone)]
pub struct PlayerVehicle {
    pub id: String,
    pub index: usize,
    /// Bumped on every switch (the sprite sync watches it).
    pub generation: u64,
    /// How this rig drives (per vehicle, not per world).
    pub params: DriveParams,
    /// How this rig looks (sprite scale + art rotation).
    pub visual: DriveVisual,
    /// Where this rig's headlight hangs.
    pub mount: HeadlightMount,
}

impl PlayerVehicle {
    // Seed a player's vehicle from the game-wide default.
    pub fn from_default(
        default: &CurrentVehicle,
        params: &DriveParams,
        visual: &DriveVisual,
        mount: &HeadlightMount,
    ) -> Self {
        PlayerVehicle {
            id: default.id.clone(),
            index: default.index,
            generation: default.generation,
            params: *params,
            visual: *visual,
            mount: *mount,
        }
    }
}

// Request a switch to another catalog entry by id (case-insensitive) for
// ONE player. Unknown ids are ignored (with a warning) — never a crash.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct SwitchVehicle {
    /// Who is switching (their own truck changes, nobody else's).
    pub owner: crate::players::PlayerId,
    /// The catalog id to switch to.
    pub id: String,
}

impl SwitchVehicle {
    pub fn new(owner: crate::players::PlayerId, id: impl Into<String>) -> Self {
        SwitchVehicle {
            owner,
            id: id.into(),
        }
    }
}

// Bevy plugin: builds the catalog, honours `--vehicle`, owns switching +
// sprite re-texturing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VehiclesPlugin;

impl Plugin for VehiclesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<SwitchVehicle>()
            .add_systems(Startup, setup_catalog)
            .add_systems(
                Update,
                (
                    ensure_player_vehicles,
                    switch_vehicle_system,
                    sync_vehicle_visual_system,
                ),
            );
    }
}

// Startup: load `data/vehicles/` (+ parts for `extends`/`part=` refs),
// resolve each def to arcade tuning + art, pick the initial vehicle.
fn setup_catalog(
    mut commands: Commands,
    args: Res<RendererArgs>,
    mut params: ResMut<DriveParams>,
    mut visual: ResMut<DriveVisual>,
    mut mount: ResMut<HeadlightMount>,
) {
    let assets_dir = active_assets_dir();
    let catalog = build_catalog(&assets_dir);
    let (index, entry) = pick_initial(&catalog, &args);
    *params = entry.params;
    visual.scale = entry.sprite_scale;
    visual.base_rotation = entry.sprite_rotation_deg.to_radians();
    visual.collision_size = entry.collision_size;
    *mount = entry.headlight;
    let id = entry.id.clone();
    commands.insert_resource(catalog);
    commands.insert_resource(CurrentVehicle {
        id,
        index,
        generation: 0,
    });
}

// Every player owns a vehicle: seed the ones that do not have one yet
// (covers startup + lobby joins — no ordering dance with the scene's
// spawner). The seed comes from the game-wide default, so a fresh player
// drives the same rig the single-player game starts with.
fn ensure_player_vehicles(
    mut commands: Commands,
    default: Option<Res<CurrentVehicle>>,
    params: Res<DriveParams>,
    visual: Res<DriveVisual>,
    mount: Res<HeadlightMount>,
    missing: Query<Entity, (With<crate::players::Player>, Without<PlayerVehicle>)>,
) {
    if missing.is_empty() {
        return;
    }
    let Some(default) = default.as_ref() else {
        return;
    };
    for entity in &missing {
        commands.entity(entity).insert(PlayerVehicle::from_default(
            default, &params, &visual, &mount,
        ));
    }
}

// Switch requests from the overlay menu: the requesting player's rig
// changes (params + visual + headlight mount follow the new entry) and
// their speed is zeroed (pos/heading kept) so a hauler never inherits a
// hatchback's velocity. Nobody else's truck is touched.
fn switch_vehicle_system(
    mut messages: MessageReader<SwitchVehicle>,
    catalog: Option<Res<VehicleCatalog>>,
    mut players: Query<(&crate::players::Player, &mut PlayerVehicle, &mut DriveState)>,
) {
    let Some(catalog) = catalog.as_ref() else {
        for _ in messages.read() {}
        return;
    };
    for msg in messages.read() {
        let want = msg.id.trim();
        if want.is_empty() {
            continue;
        }
        let Some(index) = catalog.index_of(want) else {
            bevy::log::warn!("SwitchVehicle: unknown vehicle '{want}' ignored");
            continue;
        };
        let entry = &catalog.entries[index];
        let mut switched = false;
        for (player, mut vehicle, mut state) in &mut players {
            if player.id != msg.owner || vehicle.id == entry.id {
                continue;
            }
            vehicle.id = entry.id.clone();
            vehicle.index = index;
            vehicle.generation = vehicle.generation.wrapping_add(1);
            vehicle.params = entry.params;
            vehicle.visual.scale = entry.sprite_scale;
            vehicle.visual.base_rotation = entry.sprite_rotation_deg.to_radians();
            vehicle.visual.collision_size = entry.collision_size;
            vehicle.mount = entry.headlight;
            // A different rig under you = no inherited velocity.
            state.speed = 0.0;
            state.vel = bevy::prelude::Vec2::ZERO;
            switched = true;
            bevy::log::info!(
                "Player {} switched to vehicle '{}' ({})",
                player.id.index() + 1,
                entry.name,
                entry.id
            );
        }
        let _ = switched;
    }
}

// Re-texture + resize a player's truck sprite when THEIR vehicle
// generation bumps (i.e. exactly once per switch). Runs every frame but
// early-outs cheaply.
fn sync_vehicle_visual_system(
    catalog: Option<Res<VehicleCatalog>>,
    asset_server: Res<AssetServer>,
    vehicles: Query<(&crate::players::Player, &PlayerVehicle)>,
    mut sprites: Query<(&PlayerTruck, &mut Sprite, &mut Transform)>,
    mut last_seen: Local<HashMap<crate::players::PlayerId, u64>>,
) {
    let Some(catalog) = catalog.as_ref() else {
        return;
    };
    for (player, vehicle) in &vehicles {
        let seen = last_seen.entry(player.id).or_insert(vehicle.generation);
        if *seen == vehicle.generation {
            continue;
        }
        *seen = vehicle.generation;
        let Some(entry) = catalog.get(&vehicle.id) else {
            continue;
        };
        let handle: Handle<Image> = asset_server.load(entry.asset_file.clone());
        for (truck, mut sprite, _transform) in &mut sprites {
            if truck.owner != player.id {
                continue;
            }
            sprite.image = handle.clone();
            sprite.custom_size = Some(TRUCK_SIZE * entry.sprite_scale);
        }
    }
}

// --- catalog construction (pure-ish, unit-tested) ---------------------------

// Locate the root `assets/` dir exactly like `run()` does.
fn active_assets_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    resolve_assets_dir(
        &cwd,
        &exe_dir,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
}

// Load every def and resolve it to a menu-ready entry. Never empty: when
// `data/` is missing (bad checkout, hand-run binary) a single Ram
// fallback entry keeps the game driving.
fn build_catalog(assets_dir: &std::path::Path) -> VehicleCatalog {
    let warn: Arc<dyn Fn(String) + Send + Sync> =
        Arc::new(|msg: String| bevy::log::warn!("vehicle catalog: {msg}"));
    let events: Arc<dyn Fn(&str, serde_json::Value) + Send + Sync> = Arc::new(|_, _| {});
    let vehicles_dir = discover_data_dir("vehicles");
    let parts_dir = discover_data_dir("vehicle_parts");
    let sys = VehicleSystem::with_dirs(vehicles_dir, parts_dir, warn, events);
    let mut entries: Vec<VehicleEntry> = sys
        .list_defs(None, None)
        .iter()
        .filter_map(|v| v.get("id")?.as_str().map(|s| s.to_string()))
        .filter_map(|id| sys.def(&id).cloned())
        .map(|def| entry_from_def(&def, assets_dir))
        .collect();
    entries.sort_by(|a, b| {
        (a.category.clone(), a.name.clone(), a.id.clone()).cmp(&(
            b.category.clone(),
            b.name.clone(),
            b.id.clone(),
        ))
    });
    if entries.is_empty() {
        entries.push(fallback_entry());
    }
    VehicleCatalog { entries }
}

// Pick the startup vehicle: `--vehicle <stem>` wins when it names a
// catalog id or its art file; otherwise the Ram 2500 when present
// (the historic default truck); otherwise the first entry.
fn pick_initial(catalog: &VehicleCatalog, args: &RendererArgs) -> (usize, VehicleEntry) {
    debug_assert!(!catalog.entries.is_empty());
    if args.vehicle_file != DEFAULT_VEHICLE_FILE {
        let stem = args
            .vehicle_file
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".png"))
            .unwrap_or("")
            .to_lowercase();
        if !stem.is_empty() {
            if let Some(i) = catalog.entries.iter().position(|e| {
                e.id.eq_ignore_ascii_case(&stem)
                    || e.asset_file
                        .rsplit('/')
                        .next()
                        .map(|f| f.eq_ignore_ascii_case(&format!("{stem}.png")))
                        .unwrap_or(false)
            }) {
                return (i, catalog.entries[i].clone());
            }
        }
    }
    if let Some(i) = catalog
        .entries
        .iter()
        .position(|e| e.id.eq_ignore_ascii_case("dodge_ram_2500"))
    {
        return (i, catalog.entries[i].clone());
    }
    (0, catalog.entries[0].clone())
}

// How heavy a vehicle feels in the corners: the yaw response (1/s) from
// its mass. A 1000 kg runabout snaps around (10/s), a 9000 kg hauler
// takes a moment (3/s). Pure — unit-tested below.
pub fn yaw_response_for_mass(mass_kg: f64) -> f32 {
    let mass = if mass_kg.is_finite() && mass_kg > 0.0 {
        mass_kg
    } else {
        1500.0
    };
    (10_000.0 / mass).clamp(3.0, 12.0) as f32
}

// Load transfer under braking (0..1). Roughly a real 60/40 car at 1 g.
pub const DEFAULT_LOAD_TRANSFER: f32 = 0.3;

// Convert one sim def into a menu entry (arcade tuning + art fallback).
fn entry_from_def(def: &VehicleDef, assets_dir: &std::path::Path) -> VehicleEntry {
    let spec: ArcadeSpec = vehicle_arcade::arcade_spec(def);
    let asset_file = vehicle_arcade::resolve_asset_file(def, assets_dir);
    let uses_fallback_art = asset_file == vehicle_arcade::DEFAULT_TOPDOWN_ART
        && vehicle_arcade::arcade_image_file(def) != vehicle_arcade::DEFAULT_TOPDOWN_ART;
    let phys = def.block("physics");
    let arcade = def.block("arcade");
    let num = |k: &str, d: f64| phys.get(k).map(|v| v.as_f64(d)).unwrap_or(d);
    // `top_speed_kmh` mirrors the sim def (informational); the arcade pace
    // is `spec.max_forward` (px/s). Both show in the menu.
    let top_speed_kmh = num("top_speed_kmh", 150.0);
    let mass_kg = num("mass_kg", 1500.0);
    VehicleEntry {
        id: def.id.clone(),
        name: if def.name.is_empty() {
            def.id.clone()
        } else {
            def.name.clone()
        },
        category: if def.category.is_empty() {
            "misc".to_string()
        } else {
            def.category.clone()
        },
        family: def.family.clone(),
        year: def.year,
        description: def.description.clone(),
        asset_file,
        uses_fallback_art,
        params: DriveParams {
            max_forward: spec.max_forward,
            max_reverse: spec.max_reverse,
            accel: spec.accel,
            brake: spec.brake,
            rolling_drag: spec.rolling_drag,
            speed_drag: spec.speed_drag,
            wheelbase: spec.wheelbase,
            lateral_grip: spec.lateral_grip,
            steer_deadband: spec.steer_deadband,
            grip_ramp: spec.grip_ramp,
            high_speed_fade: spec.high_speed_fade,
            max_steer_angle: spec.max_steer_angle,
            steer_speed: spec.steer_speed,
            steer_return_speed: spec.steer_return_speed,
            // How heavy the vehicle feels: a loaded truck takes longer to
            // swap ends than a runabout (mass → yaw time constant).
            yaw_response: yaw_response_for_mass(mass_kg),
            load_transfer: DEFAULT_LOAD_TRANSFER,
        },
        sprite_scale: spec.sprite_scale,
        sprite_rotation_deg: spec.sprite_rotation_deg,
        collision_size: Vec2::new(spec.collision_width_px, spec.collision_height_px),
        headlight: HeadlightMount {
            forward_px: spec.headlight_forward,
            side_px: spec.headlight_side,
            radius_px: spec.headlight_radius,
            inner_deg: spec.headlight_inner_deg,
            outer_deg: spec.headlight_outer_deg,
        },
        top_speed_kmh,
        mass_kg,
        tracked: arcade
            .get("drive_mode")
            .map(|value| value.as_str().eq_ignore_ascii_case("tracked"))
            .unwrap_or(false),
        track_turn_rate: arcade
            .get("track_turn_rate")
            .map(|value| value.as_f64(1.0).clamp(0.1, 4.0) as f32)
            .unwrap_or(1.0),
        articulated_parts: def.articulated_parts.clone(),
    }
}

// Last-resort entry when `data/` cannot be found: historic Ram defaults.
fn fallback_entry() -> VehicleEntry {
    VehicleEntry {
        id: "dodge_ram_2500".to_string(),
        name: "Dodge Ram 2500".to_string(),
        category: "trucks".to_string(),
        family: "dodge_ram_2500".to_string(),
        year: Some(2018),
        description: "Heavy-duty pickup (built-in fallback — data/ not found).".to_string(),
        asset_file: DEFAULT_VEHICLE_FILE.to_string(),
        uses_fallback_art: false,
        params: DriveParams::default(),
        sprite_scale: 1.0,
        sprite_rotation_deg: -180.0,
        collision_size: Vec2::ZERO,
        headlight: HeadlightMount::default(),
        top_speed_kmh: 160.0,
        mass_kg: 3200.0,
        tracked: false,
        track_turn_rate: 1.0,
        articulated_parts: Vec::new(),
    }
}

#[cfg(test)]
mod vehicles_tests {
    use super::*;

    fn test_assets_dir() -> PathBuf {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("game/ has a parent");
        root.join("assets")
    }

    #[test]
    fn catalog_loads_real_data_with_ram_default() {
        let catalog = build_catalog(&test_assets_dir());
        assert!(
            catalog.len() >= 8,
            "expected real data defs, got {}",
            catalog.len()
        );
        // Historic default truck must be present.
        assert!(
            catalog.get("dodge_ram_2500").is_some(),
            "missing dodge_ram_2500"
        );
        let ram = catalog.get("dodge_ram_2500").expect("Ram 2500");
        let displayed_cap = ram.params.max_forward * crate::drive::PX_S_TO_KMH;
        assert!(
            (displayed_cap - 147.3).abs() < 0.1,
            "Ram arcade cap should match the tuned 160 km/h spec, got {displayed_cap}"
        );
        let tractor = catalog.get("sim_tractor").expect("tractor");
        let tractor_cap = tractor.params.max_forward * crate::drive::PX_S_TO_KMH;
        assert!(
            (tractor_cap - 42.0).abs() < 0.1,
            "tractor cap should remain near its 42 km/h spec, got {tractor_cap}"
        );
        let gmc = catalog
            .get("2025_gmc_sierra_denali_3500_hd")
            .expect("gmc denali");
        assert_eq!(
            gmc.asset_file,
            "2D/vehicles_full/gmc/gmc_sierra_denali_3500_hd_2025_dually_stock1.png"
        );
        assert!(!gmc.uses_fallback_art);

        let mack = catalog.get("2018_mack_anthem").expect("mack anthem");
        assert_eq!(
            mack.asset_file,
            "2D/vehicles_full/mack/mack_anthem_truck_sleeper_cab_2018_stock_top_down1.png"
        );
        assert!(!mack.uses_fallback_art);
        let tank = catalog.get("t14_armata").expect("T-14 Armata");
        assert!(tank.tracked);
        assert_eq!(tank.articulated_parts.len(), 1);
        assert_eq!(tank.articulated_parts[0].id, "turret");
        assert_eq!(
            tank.asset_file,
            "2D/vehicle_parts/military/t14_armata_tank_body_chassis_base_no_turret1.png"
        );
        // Every entry must resolve to a loadable-looking asset path, and
        // entries without their own art must flag the Ram fallback.
        for e in &catalog.entries {
            assert!(
                e.asset_file.starts_with("2D/"),
                "{} bad asset {}",
                e.id,
                e.asset_file
            );
            assert!(e.params.max_forward > 0.0);
            assert!((60.0..=300.0).contains(&e.params.wheelbase));
            assert!((1.0..=30.0).contains(&e.params.lateral_grip));
        }
    }

    #[test]
    fn missing_art_falls_back_to_ram() {
        let mut def = VehicleDef::default();
        def.id = "ghost_car".to_string();
        def.name = "Ghost".to_string();
        def.image = "nope/missing_ghost.png".to_string();
        let entry = entry_from_def(&def, &test_assets_dir());
        assert_eq!(entry.asset_file, DEFAULT_VEHICLE_FILE);
        assert!(entry.uses_fallback_art);
    }

    // --- per-player garage -------------------------------------------------

    // A hand-made catalog with two rigs, so the switch test does not need
    // the real data files.
    fn two_rig_catalog() -> VehicleCatalog {
        let mut params = DriveParams::default();
        params.max_forward = 400.0;
        let mut other = params;
        other.max_forward = 300.0;
        VehicleCatalog {
            entries: vec![
                VehicleEntry {
                    id: "rig_a".to_string(),
                    name: "Rig A".to_string(),
                    category: "test".to_string(),
                    family: "rig".to_string(),
                    year: None,
                    description: String::new(),
                    asset_file: DEFAULT_VEHICLE_FILE.to_string(),
                    uses_fallback_art: false,
                    params,
                    sprite_scale: 1.0,
                    sprite_rotation_deg: -180.0,
                    collision_size: Vec2::ZERO,
                    headlight: HeadlightMount::default(),
                    top_speed_kmh: 120.0,
                    mass_kg: 1500.0,
                    tracked: false,
                    track_turn_rate: 1.0,
                    articulated_parts: Vec::new(),
                },
                VehicleEntry {
                    id: "rig_b".to_string(),
                    name: "Rig B".to_string(),
                    category: "test".to_string(),
                    family: "rig".to_string(),
                    year: None,
                    description: String::new(),
                    asset_file: DEFAULT_VEHICLE_FILE.to_string(),
                    uses_fallback_art: false,
                    params: other,
                    sprite_scale: 1.2,
                    sprite_rotation_deg: -180.0,
                    collision_size: Vec2::ZERO,
                    headlight: HeadlightMount::default(),
                    top_speed_kmh: 90.0,
                    mass_kg: 2500.0,
                    tracked: false,
                    track_turn_rate: 1.0,
                    articulated_parts: Vec::new(),
                },
            ],
        }
    }

    fn rig_a_vehicle() -> PlayerVehicle {
        PlayerVehicle {
            id: "rig_a".to_string(),
            index: 0,
            generation: 0,
            params: DriveParams::default(),
            visual: DriveVisual::default(),
            mount: HeadlightMount::default(),
        }
    }

    #[test]
    fn switching_one_player_leaves_the_others_rig_alone() {
        // The couch garage: two players, two rigs. Switching one player's
        // truck must not re-tune or re-skin anybody else's.
        use crate::players::{Player, PlayerId};
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_message::<SwitchVehicle>();
        app.add_systems(Update, switch_vehicle_system);
        app.insert_resource(two_rig_catalog());
        let p1 = app
            .world_mut()
            .spawn((
                Player { id: PlayerId(0) },
                rig_a_vehicle(),
                DriveState {
                    speed: 120.0,
                    ..Default::default()
                },
            ))
            .id();
        let p2 = app
            .world_mut()
            .spawn((
                Player { id: PlayerId(1) },
                rig_a_vehicle(),
                DriveState::default(),
            ))
            .id();

        app.world_mut()
            .write_message(SwitchVehicle::new(PlayerId(0), "rig_b"));
        app.update();

        let first = app.world().get::<PlayerVehicle>(p1).expect("p1 vehicle");
        let second = app.world().get::<PlayerVehicle>(p2).expect("p2 vehicle");
        assert_eq!(first.id, "rig_b", "the switching player changed rig");
        assert_eq!(second.id, "rig_a", "the other player kept their rig");
        // The new rig's tuning came with the switch.
        assert!((first.params.max_forward - 300.0).abs() < 1e-4);
        // And the switch stopped the switching player's car (no inherited
        // velocity into a different rig).
        assert_eq!(
            app.world().get::<DriveState>(p1).expect("p1 state").speed,
            0.0
        );
        // The other player never even moved.
        assert_eq!(
            app.world().get::<DriveState>(p2).expect("p2 state").speed,
            0.0
        );
    }

    #[test]
    fn an_unknown_rig_is_ignored() {
        use crate::players::{Player, PlayerId};
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_message::<SwitchVehicle>();
        app.add_systems(Update, switch_vehicle_system);
        app.insert_resource(two_rig_catalog());
        let p1 = app
            .world_mut()
            .spawn((
                Player { id: PlayerId(0) },
                rig_a_vehicle(),
                DriveState::default(),
            ))
            .id();
        app.world_mut()
            .write_message(SwitchVehicle::new(PlayerId(0), "no_such_rig"));
        app.update();
        assert_eq!(
            app.world().get::<PlayerVehicle>(p1).expect("p1 vehicle").id,
            "rig_a"
        );
    }

    #[test]
    fn stated_art_that_exists_is_kept() {
        let mut def = VehicleDef::default();
        def.id = "suzuki".to_string();
        def.name = "Suzuki".to_string();
        def.image = "suzuki/suzuki_carry_stock_1993.png".to_string();
        let entry = entry_from_def(&def, &test_assets_dir());
        assert_eq!(
            entry.asset_file,
            "2D/vehicles_full/suzuki/suzuki_carry_stock_1993.png"
        );
        assert!(!entry.uses_fallback_art);
    }

    #[test]
    fn explicit_arcade_reaches_drive_params() {
        let mut def = VehicleDef::default();
        def.id = "tuned".to_string();
        def.name = "Tuned".to_string();
        let doc = roxmltree::Document::parse(
            "<vehicle><arcade max_forward=\"600\" wheelbase_px=\"140\" lateral_grip=\"7\" sprite_scale=\"1.2\" headlight_forward_px=\"180\" headlight_radius_px=\"1400\" /></vehicle>",
        )
        .expect("parses");
        let el = doc
            .root_element()
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "arcade")
            .expect("arcade el");
        def.blocks.insert(
            "arcade".to_string(),
            crate::vehicle_system::vehicle_spec::parse_spec_element(el, &[]),
        );
        let entry = entry_from_def(&def, &test_assets_dir());
        assert_eq!(entry.params.max_forward, 600.0);
        assert_eq!(entry.params.wheelbase, 140.0);
        assert_eq!(entry.params.lateral_grip, 7.0);
        assert_eq!(entry.sprite_scale, 1.2);
        // Headlight mount rides along from the same block.
        assert_eq!(entry.headlight.forward_px, 180.0);
        assert_eq!(entry.headlight.radius_px, 1400.0);
    }

    #[test]
    fn cli_stem_selects_matching_entry() {
        let catalog = build_catalog(&test_assets_dir());
        let args = RendererArgs {
            vehicle_file: "2D/vehicles_full/suzuki_carry_stock_1993.png".to_string(),
            ..RendererArgs::default()
        };
        let (i, entry) = pick_initial(&catalog, &args);
        assert_eq!(catalog.entries[i].id, entry.id);
        // Unknown stems fall back to the Ram default, never panic.
        let missing = RendererArgs {
            vehicle_file: "2D/vehicles_full/does_not_exist.png".to_string(),
            ..RendererArgs::default()
        };
        let (_, fallback) = pick_initial(&catalog, &missing);
        assert_eq!(fallback.id, "dodge_ram_2500");
    }
}
