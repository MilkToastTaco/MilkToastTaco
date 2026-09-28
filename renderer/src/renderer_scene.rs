//! Freeroam 2D scene (`renderer_scene`).
//!
//! [`ScenePlugin`] builds the whole visible test world: a flat-background
//! 2D camera that follows the truck, the Ram 2500 sprite (loaded from the
//! renderer's own `assets/` dir so Bevy's `AssetServer` stays idiomatic),
//! a dark base plate under the truck (doubles as the missing-art fallback —
//! if the PNG is gone you still see a truck-shaped dot driving around),
//! and a sparse field of faint world-anchored dots. The background itself
//! is one flat color (per the brief), so the dots exist purely as motion
//! reference — on a perfectly uniform field you couldn't tell you were
//! moving while the camera tracks the truck.
//!
//! Vehicle selection arrives via the [`RendererArgs`] resource (parsed from
//! `--vehicle <stem>` in [`crate::run`]): `<stem>` maps to
//! `assets/vehicles/<stem>.png`, falling back to [`DEFAULT_VEHICLE_FILE`]
//! when the flag is absent. Unknown stems fall back the same way (the
//! overlay names the file actually loaded, so a miss is visible, not
//! silent) — this is the first step of the game→renderer link described in
//! `game/systems/renderer/renderer_protocol.rs`: the game UI will pass the
//! selected vehicle's art stem here.

use crate::renderer_drive::{DriveState, PlayerTruck, SPRITE_BASE_ROTATION};
use bevy::prelude::*;
use std::path::{Path, PathBuf};

// Asset path (under `renderer/assets/`) used when no `--vehicle` is given
// or the requested stem has no matching PNG. Source of truth for the art
// is `game/assets/2D/vehicles_full/ram/` — the copy here is deliberate so
// the renderer stays runnable on its own (`cargo run -p mtt_renderer`).
pub const DEFAULT_VEHICLE_FILE: &str =
    "vehicles/ram_2500_2025_stock_topdown.png";

// Arcade display size of the truck sprite, px. The art is 1476x652
// (~2.26:1 pickup seen from above, nose at -X), so 180x80 keeps its
// proportions.
pub const TRUCK_SIZE: Vec2 = Vec2::new(180.0, 80.0);

// Flat freeroam background color (dark asphalt-lot grey-green).
pub const GROUND_COLOR: (u8, u8, u8) = (26, 30, 26);

// Motion-reference dots: spacing + half-extent, px. 400/4000 gives a
// 21x21 field — enough that some dots are always on screen.
const DOT_SPACING: f32 = 400.0;
const DOT_EXTENT: f32 = 4000.0;

// Parsed renderer launch options (one per window).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct RendererArgs {
    // Asset path under `renderer/assets/`, e.g. `vehicles/<stem>.png`.
    pub vehicle_file: String,
}

impl Default for RendererArgs {
    fn default() -> Self {
        RendererArgs {
            vehicle_file: DEFAULT_VEHICLE_FILE.to_string(),
        }
    }
}

impl RendererArgs {
    // Read `--vehicle <stem>` from the process args. Anything else is
    // ignored (Bevy takes its own flags too — no strict parsing here).
    pub fn from_args(args: &[String]) -> Self {        let mut out = RendererArgs::default();
        let mut iter = args.iter().skip(1);
        while let Some(arg) = iter.next() {
            if arg == "--vehicle" {
                if let Some(stem) = iter.next() {
                    // Sanitize to a bare asset stem (letters, digits, `_`,
                    // `-` only) so the flag can never escape
                    // `assets/vehicles/` no matter what is passed.
                    let clean: String = stem
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .collect();
                    if !clean.is_empty() {
                        out.vehicle_file = format!("vehicles/{clean}.png");
                    }
                }
            }
        }
        out
    }
}

// Locate the renderer's `assets/` dir at startup.
//
// Why this exists: Bevy resolves `AssetPlugin::file_path` relative to the
// *current working directory*, but the renderer is spawned all kinds of
// ways — `cargo run -p mtt_renderer` (CWD = workspace root), detached from
// the game UI (CWD = game root), or double-clicked from `target/debug/`.
// In every one of those cases CWD is *not* `renderer/`, so a bare
// `"assets"` path silently loads nothing (the truck sprite stays
// invisible — only the shadow plate shows). Pointing the plugin at the
// absolute dir found here fixes every launch path at once.
//
// Search order: `renderer/assets` walking up from the CWD first (covers
// cargo + game-UI launches), then walking up from the exe dir (covers
// running the binary directly), then the compile-time manifest dir
// (covers dev checkouts no matter the CWD). Last resort is the manifest
// path even if it doesn't exist, so asset errors still name a real
// source-tree location instead of nowhere.
pub fn resolve_assets_dir(cwd: &Path, exe_dir: &Path, manifest_dir: &Path) -> PathBuf {
    for start in [cwd, exe_dir] {
        let mut cur = start.to_path_buf();
        loop {
            let candidate = cur.join("renderer").join("assets");
            if candidate.is_dir() {
                return candidate;
            }
            // Also accept being *inside* `renderer/` already (CWD or exe
            // placed there directly): `assets` sitting right here wins.
            let direct = cur.join("assets");
            if cur.ends_with("renderer") && direct.is_dir() {
                return direct;
            }
            if !cur.pop() {
                break;
            }
        }
    }
    let manifest_assets = manifest_dir.join("assets");
    if manifest_assets.is_dir() {
        return manifest_assets;
    }
    manifest_assets
}

// Bevy plugin that owns the 2D world: background color, camera, truck,
// dots, plus the per-frame camera-follow and Esc-to-quit systems.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ClearColor(Color::srgb_u8(
            GROUND_COLOR.0,
            GROUND_COLOR.1,
            GROUND_COLOR.2,
        )))
        .add_systems(Startup, setup_scene)
        .add_systems(Update, (follow_camera_system, quit_on_esc_system));
    }
}

// One-shot world setup: follow camera, ground dots, spawn marker, shadow
// plate + truck sprite.
fn setup_scene(
    mut commands: Commands,
    args: Res<RendererArgs>,
    asset_server: Res<AssetServer>,
) {
    // 2D camera at the origin (follow system keeps it glued to the truck).
    commands.spawn((Camera2d::default(), Transform::from_xyz(0.0, 0.0, 999.0)));

    // Faint world-anchored dots so motion reads against the flat ground.
    let dot_color = Color::srgb_u8(58, 64, 58);
    let mut x = -DOT_EXTENT;
    while x <= DOT_EXTENT {
        let mut y = -DOT_EXTENT;
        while y <= DOT_EXTENT {
            commands.spawn((
                Sprite {
                    color: dot_color,
                    custom_size: Some(Vec2::splat(8.0)),
                    ..default()
                },
                Transform::from_xyz(x, y, 0.0),
            ));
            y += DOT_SPACING;
        }
        x += DOT_SPACING;
    }

    // MTT-orange spawn marker at the origin (where R resets you to).
    commands.spawn((
        Sprite {
            color: Color::srgb_u8(255, 180, 50),
            custom_size: Some(Vec2::splat(14.0)),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 0.5),
    ));

    // Dark base plate under the truck: soft "shadow" in normal operation,
    // truck-shaped fallback dot if the PNG fails to load.
    commands.spawn((
        Sprite {
            color: Color::srgb_u8(12, 13, 12),
            custom_size: Some(TRUCK_SIZE + Vec2::new(10.0, 10.0)),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 1.0),
    ));

    // The truck itself. A missing file logs a Bevy asset error and leaves
    // the plate visible — degraded, never a crash.
    commands.spawn((
        Sprite {
            image: asset_server.load(&args.vehicle_file),
            color: Color::WHITE,
            custom_size: Some(TRUCK_SIZE),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 2.0)
            .with_rotation(Quat::from_rotation_z(SPRITE_BASE_ROTATION)),
        PlayerTruck,
    ));
}

// Keep the camera glued to the truck with light smoothing (fast follow,
// no laggy rubber-banding).
fn follow_camera_system(
    time: Res<Time>,
    state: Res<DriveState>,
    mut query: Query<&mut Transform, (With<Camera>, Without<PlayerTruck>)>,
) {
    let t = 1.0 - (-8.0 * time.delta_secs()).exp();
    for mut transform in &mut query {
        transform.translation.x += (state.pos.x - transform.translation.x) * t;
        transform.translation.y += (state.pos.y - transform.translation.y) * t;
    }
}

// Esc quits the renderer window (same as the overlay ❌ Close button).
fn quit_on_esc_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut exit: MessageWriter<AppExit>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
    }
}

#[cfg(test)]
mod renderer_scene_tests {
    use super::*;

    #[test]
    fn default_args_point_at_ram_topdown() {
        assert_eq!(
            RendererArgs::default().vehicle_file,
            DEFAULT_VEHICLE_FILE
        );
    }

    #[test]
    fn vehicle_flag_maps_stem_to_asset_path() {
        let args = vec![
            "mtt_renderer".to_string(),
            "--vehicle".to_string(),
            "ram_2500_2025_stock_topdown".to_string(),
        ];
        assert_eq!(
            RendererArgs::from_args(&args).vehicle_file,
            "vehicles/ram_2500_2025_stock_topdown.png"
        );
    }

    #[test]
    fn missing_flag_value_keeps_default() {
        let args = vec!["mtt_renderer".to_string(), "--vehicle".to_string()];
        assert_eq!(
            RendererArgs::from_args(&args),
            RendererArgs::default()
        );
    }

    #[test]
    fn unrelated_flags_are_ignored() {
        let args = vec![
            "mtt_renderer".to_string(),
            "--mesh".to_string(),
            "cube".to_string(),
        ];
        assert_eq!(
            RendererArgs::from_args(&args),
            RendererArgs::default()
        );
    }

    #[test]
    fn path_separators_are_stripped_from_stem() {
        // Guards `cargo run -p mtt_renderer -- --vehicle ../../secret`
        // style escapes: the stem can never leave `assets/vehicles/`.
        let args = vec![
            "mtt_renderer".to_string(),
            "--vehicle".to_string(),
            "../secret".to_string(),
        ];
        let got = RendererArgs::from_args(&args).vehicle_file;
        assert!(got.starts_with("vehicles/"));
        assert!(!got.contains(".."));
        assert_eq!(got.chars().filter(|c| *c == '/').count(), 1);
    }

    #[test]
    fn default_art_file_exists_in_manifest_assets() {
        // The default truck must actually be on disk where the AssetServer
        // will look — otherwise the sprite is silently invisible (only the
        // shadow plate shows). Catches the `game/assets/` source copy and
        // the `renderer/assets/` runtime copy drifting apart.
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(DEFAULT_VEHICLE_FILE);
        assert!(
            path.is_file(),
            "missing truck art: {} (re-copy from game/assets/2D/vehicles_full/ram/)",
            path.display()
        );
    }

    #[test]
    fn resolves_renderer_assets_from_workspace_root() {
        // `cargo run -p mtt_renderer` / game-UI launches: CWD is the game
        // root, exe sits in target/debug — both must find renderer/assets.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("renderer/ has a parent");
        let exe_dir = root.join("target").join("debug");
        assert_eq!(
            resolve_assets_dir(root, &exe_dir, manifest),
            manifest.join("assets")
        );
    }

    #[test]
    fn resolves_assets_from_inside_renderer_dir() {
        // Hand-run with CWD = renderer/ itself.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            resolve_assets_dir(manifest, manifest, manifest),
            manifest.join("assets")
        );
    }

    #[test]
    fn falls_back_to_manifest_dir_when_nothing_found() {
        // Unknown layout: still return the manifest path so asset errors
        // name a real source-tree location instead of nowhere.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let nowhere = Path::new("/definitely/not/a/game/root");
        assert_eq!(
            resolve_assets_dir(nowhere, nowhere, manifest),
            manifest.join("assets")
        );
    }
}
