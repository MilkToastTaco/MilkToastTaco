//! mtt_game library root.
//!
//! mtt_game library root.
//!
//! The game owns its own OS window + event loop (Bevy 2D top-down driving),
//! with a minimal MTT readout drawn *on top of* the world via `bevy_egui`.
//! The driving world (follow camera, vehicle sprite, arcade physics in
//! [`drive`]) lives in [`scene`]; the drivable roster (real
//! `data/vehicles/` defs + per-vehicle arcade tuning + art fallback) lives
//! in [`vehicles`]; the overlay lives in [`overlay`].
//!
//! Launched from the `mtt_launcher` (which passes `--mode=`/`--profile=`
//! like before — accepted and ignored for now, save wiring comes
//! later; one profile = one save, see `docs/profiles_and_saves.md`), or
//! directly via `cargo run -p mtt_game`. `--vehicle <stem>`
//! picks the starting vehicle (catalog id or art stem); `V` in-game opens
//! the vehicle switcher.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.

use bevy::asset::AssetPlugin;
use bevy::prelude::*;

pub mod avatar;
pub mod bus;
pub mod culling;
pub mod collision;
pub mod config;
pub mod day_cycle;
pub mod delivery;
pub mod downed;
pub mod drive;
pub mod input;
pub mod inventory;
pub mod lighting;
pub mod map_data;
pub mod map_editor;
pub mod overlay;
pub mod police;
pub mod players;
pub mod props;
pub mod roads;
pub mod scene;
pub mod status;
pub mod surfaces;
pub mod terrain;
pub mod usable_items;
pub mod vehicles;
pub mod walk;
pub mod wallet;

// The central event bus + save codec/registry/manager live under
// `game/systems/engine/` (pure logic, no Bevy dependency). Wired here so
// the Bevy game shares one process-wide bus: systems shout via
// `EventBus::emit`/`post`, others listen via `subscribe`, and gameplay
// sims plug their `EventSink`s in with `bus.event_sink("source")` —
// nobody imports anybody.
#[path = "../systems/engine/mod.rs"]
pub mod engine;

// The data-driven vehicle sim lives under `game/systems/` (see
// `game/systems/gameplay/vehicle_system/`). It is wired here so the Bevy
// game can list real `data/vehicles/` defs, derive per-vehicle arcade
// tuning + art, and offer in-game switching — no hardcoded truck.
#[path = "../systems/gameplay/delivery_system/mod.rs"]
pub mod delivery_system;
#[path = "../systems/gameplay/vehicle_system/mod.rs"]
pub mod vehicle_system;

// The bank/wallet sim (balances, cards, loans) lives under
// `game/systems/gameplay/bank_wallet_system/`. Wired here so the game
// can pay players for deliveries and show their balance — the sim is
// the reusable piece, `crate::wallet` is the thin Bevy bridge.
#[path = "../systems/gameplay/bank_wallet_system/mod.rs"]
pub mod bank_wallet_system;

// The data-driven inventory sim lives under
// `game/systems/gameplay/inventory_system/`. Wired here so the Bevy game
// can list real `data/items.xml` defs and offer a weight-based player sack.
#[path = "../systems/gameplay/inventory_system/mod.rs"]
pub mod inventory_system;

// The usable-item sim lives under
// `game/systems/gameplay/item_system/` (hotbar, aim, guns, projectiles).
// Wired here so the Bevy game can offer the 5-slot hotbar + mouse /
// right-stick aiming from `data/usable_items.xml`.
#[path = "../systems/gameplay/item_system/mod.rs"]
pub mod item_system;

// Re-export the pieces integrators reach for most often.
pub use avatar::{AvatarMode, AvatarPlugin};
pub use bus::{bus_sink_for, BusResource, EventBusPlugin};
pub use culling::{CullingSettings, CullingPlugin};
pub use day_cycle::{DayCyclePlugin, TimeOfDay};
pub use drive::{DriveInput, DriveParams, DriveState, HeadlightMount, PlayerTruck};
pub use input::{drive_input, enter_exit_pressed, walk_wish};
pub use inventory::{
    InventoryFocus, InventoryPlugin, InventoryUiOpen, ItemCatalog, PlayerInventory,
};
pub use lighting::{
    DayNightCycle, HeadlightMode, LightingPlugin, LineOfSightMode, MuzzleFlash, PlayerLights,
    VisionLight,
};
pub use map_editor::{EditorMode, EditorState, EditorTool, MapEditorPlugin};
pub use overlay::OverlayPlugin;
pub use players::{
    MultiplayerMenuOpen, Player, PlayerColor, PlayerConfig, PlayerId, PlayerInputSource,
    PlayersPlugin, PlayersRoster, MAX_PLAYERS, MIN_PLAYERS,
};
pub use roads::RoadsPlugin;
pub use scene::{resolve_assets_dir, RendererArgs, ScenePlugin, DEFAULT_VEHICLE_FILE};
pub use status::{PlayerStatus, MAX_HEALTH};
pub use usable_items::{
    Bullet, GunSprite, PlayerAim, PlayerGun, PlayerHotbar, UsableDefs, UsableItemsPlugin,
};
pub use vehicles::{CurrentVehicle, VehicleCatalog, VehicleEntry, VehiclesPlugin};
pub use walk::{PlayerWalker, WalkInput, WalkParams, WalkPlugin, WalkState};

// Entry point shared by the binary: 2D Bevy window (titled as the game) +
// frame-time diagnostics (feeds the overlay FPS readout) + driving world +
// minimal egui overlay. Blocking — `main` is the only caller.
pub fn run() {
    // `--vehicle <stem>` selects the truck art; everything else on the
    // command line is the launcher's business (or ignored).
    let args = RendererArgs::from_args(&std::env::args().collect::<Vec<_>>());
    // The `assets/` dir is resolved to an absolute path (see
    // `resolve_assets_dir`): a bare relative path would silently miss from
    // every CWD the game actually launches with (workspace root via cargo
    // or the launcher, `target/debug/` by hand) and leave the truck
    // invisible.
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    let assets_dir = resolve_assets_dir(
        &cwd,
        &exe_dir,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Milk Toast Taco".to_string(),
                        ..default()
                    }),
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: assets_dir.to_string_lossy().into_owned(),
                    ..default()
                }),
        )
        .add_plugins(bevy::diagnostic::FrameTimeDiagnosticsPlugin::default())
        .insert_resource(args)
        // Couch roster (player bodies + `M` lobby). Separate call: Bevy
        // tuples cap at 15 plugins, and the scene reads the roster at
        // startup either way (resources exist before `Startup` runs).
        .add_plugins(PlayersPlugin)
        // Persistent HUD preferences and the `C` configuration menu.
        .add_plugins(config::ConfigPlugin)
        // 5-slot hotbar + mouse / right-stick gun aim + visual bullets from
        // `data/usable_items.xml` (on foot only, infinite ammo). Separate
        // call: the tuple below is already at the 15-plugin cap.
        .add_plugins(usable_items::UsableItemsPlugin)
        // Central event bus: one shared instance (`BusResource`) + a
        // per-frame deferred-queue drain. Gameplay sims plug their
        // `EventSink`s in with `bus_sink_for(&bus.0, "source")` — nobody
        // imports anybody. Separate call: same 15-plugin tuple cap.
        .add_plugins(bus::EventBusPlugin)
        .add_plugins((
            drive::DrivePlugin,
            walk::WalkPlugin,
            // Avatar toggle + walker/drive steps all live in `Update`;
            // system order across plugins is ambiguous, so a mode flip
            // can take effect a frame late — harmless (worst case the
            // car coasts one extra frame after `E`).
            avatar::AvatarPlugin,
            // Catalog before the scene so the truck sprite spawns with the
            // selected vehicle's art + scale on frame one.
            VehiclesPlugin,
            // Placeholder spline roads (decor only — missing texture just
            // means no roads, never a broken game). Stamps
            // `data/maps/default.xml` when present, else the demo oval.
            RoadsPlugin,
            // Painted terrain dabs + ground base color from the same file
            // (missing file = default green, never a broken game).
            terrain::TerrainPlugin,
            // Static decor props (trees, bushes, cones, gardens) from
            // `data/props.xml` + the same map file (missing art = skipped
            // props, never a broken game).
            props::PropsPlugin,
            // Push-out blocking: props vs. vehicle/walker + parked car vs.
            // walker (rebuilt every time the base prop layer restamps).
            collision::CollisionPlugin,
            ScenePlugin,
            // Day clock (ticks hours; lighting + future sims read it).
            day_cycle::DayCyclePlugin,
            // Night lighting + shadows (Firefly): headlight cone, walker
            // lantern + flashlight, moon fill, prop/truck occluders.
            // After the scene (needs the camera) + egui (owns a UI window).
            lighting::LightingPlugin,
            // Weight-based player sack from `data/items.xml` (Tab window).
            // (Per-player sacks ride on the player entities next — see
            // `docs/multiplayer.md`.)
            InventoryPlugin,
            // `EguiPlugin` must come before the overlay that uses it.
            bevy_egui::EguiPlugin::default(),
            // In-game Map Editor (`P` toggles — driving/walking/camera/Esc
            // all yield while it is open). After `EguiPlugin` (its panel lives
            // in the egui pass), before the overlay so the top bar can
            // offer the entry button.
            MapEditorPlugin,
            OverlayPlugin,
        ))
        .add_plugins(delivery::DeliveryPlugin)
        // The wallet: the one place in the game that moves money
        // (delivery payouts land here, the HUD shows the balance).
        .add_plugins(wallet::WalletPlugin)
        // Knockdowns: what happens when a player runs out of health.
        .add_plugins(downed::DownedPlugin)
        // Wanted levels, officer pursuit, and police gunfire.
        .add_plugins(police::PolicePlugin)
        // View-distance culling: world objects past the LOD radius stop
        // drawing (the camera still follows the players normally). Separate
        // call: the plugin tuple above is already at the 15-plugin cap.
        .add_plugins(culling::CullingPlugin)
        // Surfaces: what the tyres stand on (grip + rolling resistance
        // from `data/surfaces.xml`, baked per map road).
        .add_plugins(surfaces::SurfacePlugin)
        .run();
}
