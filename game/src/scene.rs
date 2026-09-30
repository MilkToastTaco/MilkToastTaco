//! Freeroam 2D driving world (`scene`).
//!
//! [`ScenePlugin`] builds the whole visible test world: a flat-background
//! 2D camera that follows the truck, the Ram 2500 sprite (loaded from the
//! game's own `assets/` dir so Bevy's `AssetServer` stays idiomatic), a
//! dark base plate under the truck (doubles as the missing-art fallback —
//! if the PNG is gone you still see a truck-shaped dot driving around),
//! and a sparse field of faint world-anchored dots. The background itself
//! is one flat color (per the brief), so the dots exist purely as motion
//! reference — on a perfectly uniform field you couldn't tell you were
//! moving while the camera tracks the truck.
//!
//! Vehicle selection arrives via the [`crate::vehicles::VehicleCatalog`] +
//! [`crate::vehicles::CurrentVehicle`] resources (built at startup from
//! real `data/vehicles/` defs — art + per-vehicle `<arcade>` tuning, with
//! missing art falling back to [`DEFAULT_VEHICLE_FILE`]). The legacy
//! [`RendererArgs`] `--vehicle <stem>` flag still picks the *starting*
//! vehicle (matched against catalog ids/art); in-game switching happens
//! through the overlay vehicle menu (`V`). The overlay names the vehicle +
//! file actually loaded, so a miss is visible, not silent.

use crate::avatar::AvatarMode;
use crate::drive::{DriveParams, DriveState, PlayerTruck, SPRITE_BASE_ROTATION};
use crate::walk::{PlayerWalker, WALKER_BASE_ROTATION, WALKER_FILE, WALKER_SIZE, WalkState};
use bevy::camera::Projection;
use bevy::prelude::*;
use std::path::{Path, PathBuf};

// Asset path (under the root `assets/` dir — the single art source for
// the whole project) used when no `--vehicle` is given or the requested
// stem has no matching PNG.
pub const DEFAULT_VEHICLE_FILE: &str =
    "2D/vehicles_full/ram/ram_2500_2025_stock_topdown.png";

// Arcade display size of the truck sprite, px. The art is 1476x652
// (~2.26:1 pickup seen from above, nose at -X), so 180x80 keeps its
// proportions.
pub const TRUCK_SIZE: Vec2 = Vec2::new(180.0, 80.0);

// Flat freeroam background color: fresh grass green (`#4B983B`). This is
// only the fallback — the terrain system overwrites the window `ClearColor`
// at startup from `data/maps/default.xml` (and live while editing).
pub const GROUND_COLOR: (u8, u8, u8) = (0x4B, 0x98, 0x3B);

// Motion-reference dots: spacing + half-extent, px. 400/4000 gives a
// 21x21 field — enough that some dots are always on screen.
const DOT_SPACING: f32 = 400.0;
const DOT_EXTENT: f32 = 4000.0;

// Speed-based camera zoom: the top-down view sits at `DRIVE_ZOOM_BASE`
// (exactly today's framing) at a standstill and eases out toward
// `DRIVE_ZOOM_MAX` at top speed, so fast driving sees further ahead
// instead of out-running the screen. Larger `OrthographicProjection::scale`
// = further out. Zooming OUT is deliberately lazy (`DRIVE_ZOOM_OUT_SMOOTH`)
// so a quick tap of the throttle barely moves the view and sustained speed
// takes a few seconds to reach full zoom; zooming back IN is snappier
// (`DRIVE_ZOOM_IN_SMOOTH`) so lifting off restores detail promptly.
pub const DRIVE_ZOOM_BASE: f32 = 1.0;
pub const DRIVE_ZOOM_MAX: f32 = 1.8;
pub const DRIVE_ZOOM_OUT_SMOOTH: f32 = 0.9;
pub const DRIVE_ZOOM_IN_SMOOTH: f32 = 3.0;

// Target zoom for a given pace. Pure — unit-tested below. `speed_abs` is
// `|speed|` in px/s, `max_forward` is the vehicle's top speed (the 0..1
// factor is pace-over-top-speed so per-vehicle tuning carries over).
pub fn drive_zoom_target(speed_abs: f32, max_forward: f32) -> f32 {
    let top = max_forward.max(1.0);
    let t = (speed_abs.max(0.0) / top).clamp(0.0, 1.0);
    DRIVE_ZOOM_BASE + (DRIVE_ZOOM_MAX - DRIVE_ZOOM_BASE) * t
}

// One exponential chase step toward `target` (per-camera `current` scale).
// Pure — unit-tested below. Out is lazy, in is snappy (see constants).
pub fn drive_zoom_step(current: f32, target: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return current;
    }
    let rate = if target > current {
        DRIVE_ZOOM_OUT_SMOOTH
    } else {
        DRIVE_ZOOM_IN_SMOOTH
    };
    let t = 1.0 - (-rate * dt).exp();
    let next = current + (target - current) * t;
    next.clamp(
        DRIVE_ZOOM_BASE.min(DRIVE_ZOOM_MAX),
        DRIVE_ZOOM_BASE.max(DRIVE_ZOOM_MAX),
    )
}

// Parsed game launch options (one per window).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct RendererArgs {
    // Asset path under the root `assets/`, e.g. `2D/vehicles_full/<stem>.png`.
    pub vehicle_file: String,
    // Open straight into the Map Editor (`--editor`).
    pub editor: bool,
}

impl Default for RendererArgs {
    fn default() -> Self {
        RendererArgs {
            vehicle_file: DEFAULT_VEHICLE_FILE.to_string(),
            editor: false,
        }
    }
}

impl RendererArgs {
    // Read `--vehicle <stem>` / `--editor` from the process args. Anything
    // else is ignored (Bevy takes its own flags too — no strict parsing).
    pub fn from_args(args: &[String]) -> Self {
        let mut out = RendererArgs::default();
        let mut iter = args.iter().skip(1);
        while let Some(arg) = iter.next() {
            if arg == "--vehicle" {
                if let Some(stem) = iter.next() {
                    // Sanitize to a bare asset stem (letters, digits, `_`,
                    // `-` only) so the flag can never escape the root
                    // `assets/` dir no matter what is passed.
                    let clean: String = stem
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .collect();
                    if !clean.is_empty() {
                        out.vehicle_file = format!("2D/vehicles_full/{clean}.png");
                    }
                }
            } else if arg == "--editor" {
                out.editor = true;
            }
        }
        out
    }
}

// Locate the root `assets/` dir at startup (the single art source for the
// whole project — the game keeps no per-crate copy).
//
// Why this exists: Bevy resolves `AssetPlugin::file_path` relative to the
// *current working directory*, but the game is launched all kinds of ways
// — `cargo run -p mtt_game` or the launcher (CWD = workspace root), or the
// binary by hand from `target/debug/`. In every one of those cases CWD is
// *not* an `assets/` parent, so a bare `"assets"` path silently loads
// nothing (the truck sprite stays invisible — only the shadow plate
// shows). Pointing the plugin at the absolute dir found here fixes every
// launch path at once.
//
// Search order: an `assets/` dir walking up from the CWD first (covers
// cargo + launcher spawns), then walking up from the exe dir (covers
// running the binary directly), then the compile-time manifest dir's
// parent (covers dev checkouts no matter the CWD — `<root>/game` maps to
// `<root>/assets`). Last resort is that parent path even if it doesn't
// exist, so asset errors still name a real source-tree location instead of
// nowhere.
pub fn resolve_assets_dir(cwd: &Path, exe_dir: &Path, manifest_dir: &Path) -> PathBuf {
    for start in [cwd, exe_dir] {
        let mut cur = start.to_path_buf();
        loop {
            let candidate = cur.join("assets");
            if candidate.is_dir() {
                return candidate;
            }
            if !cur.pop() {
                break;
            }
        }
    }
    // Manifest fallback: `<root>/game` maps to `<root>/assets`.
    let manifest_assets = manifest_dir
        .parent()
        .map(|p| p.join("assets"))
        .unwrap_or_else(|| manifest_dir.join("assets"));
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
        .add_systems(
            Update,
            (
                follow_camera_system,
                speed_zoom_system,
                sync_avatar_visibility_system,
                quit_on_esc_system,
            ),
        );
    }
}

// One-shot world setup: follow camera, ground dots, spawn marker, shadow
// plate + truck sprite. The sprite uses the catalog-selected vehicle when
// the catalog is ready (normal path — `VehiclesPlugin` runs before this),
// otherwise the `--vehicle` file / Ram fallback (headless tests, bare
// `ScenePlugin` use).
fn setup_scene(
    mut commands: Commands,
    args: Res<RendererArgs>,
    asset_server: Res<AssetServer>,
    catalog: Option<Res<crate::vehicles::VehicleCatalog>>,
    current: Option<Res<crate::vehicles::CurrentVehicle>>,
) {
    let (vehicle_file, sprite_size) = match (catalog.as_ref(), current.as_ref()) {
        (Some(catalog), Some(current)) if !catalog.is_empty() => {
            let entry = catalog
                .get(&current.id)
                .or_else(|| catalog.entries.get(current.index))
                .or_else(|| catalog.entries.first());
            match entry {
                Some(e) => (e.asset_file.clone(), TRUCK_SIZE * e.sprite_scale),
                None => (args.vehicle_file.clone(), TRUCK_SIZE),
            }
        }
        _ => (args.vehicle_file.clone(), TRUCK_SIZE),
    };
    // 2D camera at the origin (follow system keeps it glued to the truck).
    commands.spawn((Camera2d::default(), Transform::from_xyz(0.0, 0.0, 999.0)));

    // Faint world-anchored dots so motion reads against the flat ground
    // (darker grass on the green base — visible, not loud).
    let dot_color = Color::srgb_u8(56, 116, 44);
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
    // the plate visible — degraded, never a crash. (The catalog resolves
    // every entry to an on-disk file or the Ram fallback, so misses only
    // happen on the bare-`ScenePlugin` path.) The truck stays visible in
    // both avatar modes — on foot it sits parked where you left it.
    commands.spawn((
        Sprite {
            image: asset_server.load(&vehicle_file),
            color: Color::WHITE,
            custom_size: Some(sprite_size),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 2.0)
            .with_rotation(Quat::from_rotation_z(SPRITE_BASE_ROTATION)),
        PlayerTruck,
    ));

    // The on-foot walker. Hidden while driving (you're in the car), shown
    // beside it once you hop out with `E`.
    commands.spawn((
        Sprite {
            image: asset_server.load(WALKER_FILE),
            color: Color::WHITE,
            custom_size: Some(WALKER_SIZE),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 3.0)
            .with_rotation(Quat::from_rotation_z(WALKER_BASE_ROTATION)),
        Visibility::Hidden,
        PlayerWalker,
    ));
}

// Walker visible on foot, tucked away while driving (the truck always
// stays — parked cars don't vanish when you step out).
fn sync_avatar_visibility_system(
    avatar: Res<AvatarMode>,
    mut query: Query<&mut Visibility, With<PlayerWalker>>,
) {
    let want = if avatar.on_foot() {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };
    for mut vis in &mut query {
        vis.set_if_neq(want);
    }
}

// Keep the camera glued to the active avatar (truck while driving,
// walker on foot) with light smoothing (fast follow, no laggy
// rubber-banding). Paused while the Map Editor owns the camera
// (it pans/zooms freely — see `map_editor::editor_camera_system`).
#[allow(clippy::type_complexity)]
fn follow_camera_system(
    time: Res<Time>,
    car: Res<DriveState>,
    walker: Res<WalkState>,
    avatar: Option<Res<AvatarMode>>,
    mode: Option<Res<crate::map_editor::EditorMode>>,
    mut query: Query<&mut Transform, (With<Camera>, Without<PlayerTruck>, Without<PlayerWalker>)>,
) {
    if mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let target = if avatar.as_ref().is_some_and(|a| a.on_foot()) {
        walker.pos
    } else {
        car.pos
    };
    let t = 1.0 - (-8.0 * time.delta_secs()).exp();
    for mut transform in &mut query {
        transform.translation.x += (target.x - transform.translation.x) * t;
        transform.translation.y += (target.y - transform.translation.y) * t;
    }
}

// Ease the camera zoom with driving pace (see `drive_zoom_target`): slow
// driving keeps today's framing, fast driving sees further ahead, capped
// at `DRIVE_ZOOM_MAX`. On foot the view relaxes back to base. Paused while
// the Map Editor owns the camera (it zooms freely + restores scale 1 on
// exit — see `map_editor::editor_camera_system`).
#[allow(clippy::type_complexity)]
fn speed_zoom_system(
    time: Res<Time>,
    car: Res<DriveState>,
    params: Res<DriveParams>,
    avatar: Option<Res<AvatarMode>>,
    mode: Option<Res<crate::map_editor::EditorMode>>,
    mut query: Query<&mut Projection, (With<Camera>, Without<PlayerTruck>, Without<PlayerWalker>)>,
) {
    if mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let target = if avatar.as_ref().is_some_and(|a| a.on_foot()) {
        DRIVE_ZOOM_BASE
    } else {
        drive_zoom_target(car.speed.abs(), params.max_forward)
    };
    let dt = time.delta_secs();
    for mut projection in &mut query {
        let Projection::Orthographic(proj) = projection.as_mut() else {
            continue;
        };
        proj.scale = drive_zoom_step(proj.scale, target, dt);
    }
}

// Esc quits the renderer window (same as the overlay ❌ Close button) —
// unless the Map Editor is open, where the first press only drops the
// current selection/drag (cheap undo for a misclick) and the second press
// closes the editor. Unsaved work is kept in memory either way.
fn quit_on_esc_system(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Option<ResMut<crate::map_editor::EditorMode>>,
    editor: Option<ResMut<crate::map_editor::EditorState>>,
    mut exit: MessageWriter<AppExit>,
) {
    if !keys.just_pressed(KeyCode::Escape) {
        return;
    }
    if let Some(mut mode) = mode {
        if mode.active {
            if let Some(mut editor) = editor {
                if editor.selected_point.is_some() || editor.selected_prop.is_some() || editor.dragging {
                    editor.selected_point = None;
                    editor.selected_prop = None;
                    editor.dragging = false;
                    return;
                }
                if editor.selected_road.is_some() {
                    editor.selected_road = None;
                    return;
                }
            }
            mode.active = false;
            return;
        }
    }
    exit.write(AppExit::Success);
}

#[cfg(test)]
mod scene_tests {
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
            "mtt_game".to_string(),
            "--vehicle".to_string(),
            "ram_2500_2025_stock_topdown".to_string(),
        ];
        assert_eq!(
            RendererArgs::from_args(&args).vehicle_file,
            "2D/vehicles_full/ram_2500_2025_stock_topdown.png"
        );
    }

    #[test]
    fn missing_flag_value_keeps_default() {
        let args = vec!["mtt_game".to_string(), "--vehicle".to_string()];
        assert_eq!(
            RendererArgs::from_args(&args),
            RendererArgs::default()
        );
    }

    #[test]
    fn editor_flag_opens_in_editor() {
        let args = vec!["mtt_game".to_string(), "--editor".to_string()];
        let parsed = RendererArgs::from_args(&args);
        assert!(parsed.editor);
        assert_eq!(parsed.vehicle_file, DEFAULT_VEHICLE_FILE);
        assert!(!RendererArgs::default().editor);
    }

    #[test]
    fn unrelated_flags_are_ignored() {
        let args = vec![
            "mtt_game".to_string(),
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
        // Guards `cargo run -p mtt_game -- --vehicle ../../secret`
        // style escapes: the stem can never leave `assets/2D/vehicles_full/`.
        let args = vec![
            "mtt_game".to_string(),
            "--vehicle".to_string(),
            "../secret".to_string(),
        ];
        let got = RendererArgs::from_args(&args).vehicle_file;
        assert!(got.starts_with("2D/vehicles_full/"));
        assert!(!got.contains(".."));
        assert_eq!(got.chars().filter(|c| *c == '/').count(), 2);
    }

    #[test]
    fn default_art_file_exists_in_root_assets() {
        // The default truck must actually be on disk where the AssetServer
        // will look — otherwise the sprite is silently invisible (only the
        // shadow plate shows). The root `assets/` dir is the single art
        // source, so this fails the moment it goes missing.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        let path = root.join("assets").join(DEFAULT_VEHICLE_FILE);
        assert!(path.is_file(), "missing truck art: {}", path.display());
    }

    #[test]
    fn resolves_root_assets_from_workspace_root() {
        // `cargo run -p mtt_game` / launcher spawns: CWD is the workspace
        // root, exe sits in target/debug — both must find root assets/.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("game/ has a parent");
        let exe_dir = root.join("target").join("debug");
        assert_eq!(
            resolve_assets_dir(root, &exe_dir, manifest),
            root.join("assets")
        );
    }

    #[test]
    fn resolves_assets_from_inside_game_dir() {
        // Hand-run with CWD = game/ itself: walk-up finds root assets/.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("game/ has a parent");
        assert_eq!(
            resolve_assets_dir(manifest, manifest, manifest),
            root.join("assets")
        );
    }

    #[test]
    fn default_truck_loads_through_asset_server_headless() {
        // End-to-end of the runtime path (minus the window): resolve the
        // dir exactly like `run()` does, boot a headless App with that
        // `AssetPlugin` base, and load the default truck. If this fails,
        // the in-game sprite is invisible — and the assertion + Bevy's
        // error log say exactly why (wrong base dir vs. missing loader).
        use bevy::asset::{AssetPlugin, LoadState};
        use bevy::image::ImagePlugin;
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("game/ has a parent");
        let assets_dir =
            resolve_assets_dir(root, &root.join("target").join("debug"), manifest);
        let mut app = App::new();
        app.add_plugins((
            bevy::MinimalPlugins,
            AssetPlugin {
                file_path: assets_dir.to_string_lossy().into_owned(),
                ..default()
            },
            ImagePlugin::default(),
        ));
        let server = app.world().resource::<AssetServer>().clone();
        let handle: Handle<Image> = server.load(DEFAULT_VEHICLE_FILE);
        for _ in 0..240 {
            app.update();
            if matches!(server.load_state(&handle), LoadState::Loaded) {
                break;
            }
        }
        assert!(
            matches!(server.load_state(&handle), LoadState::Loaded),
            "default truck failed to load (state {:?}) from base {}",
            server.load_state(&handle),
            assets_dir.display()
        );
    }

    #[test]
    fn falls_back_to_manifest_dir_when_nothing_found() {        // Unknown layout: still return the manifest-adjacent path so asset
        // errors name a real source-tree location instead of nowhere.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let nowhere = Path::new("/definitely/not/a/game/root");
        let expect = manifest
            .parent()
            .map(|p| p.join("assets"))
            .unwrap_or_else(|| manifest.join("assets"));
        assert_eq!(resolve_assets_dir(nowhere, nowhere, manifest), expect);
    }

    #[test]
    fn zoom_sits_at_base_when_stopped() {
        assert!((drive_zoom_target(0.0, 460.0) - DRIVE_ZOOM_BASE).abs() < 1e-6);
    }

    #[test]
    fn zoom_hits_max_at_top_speed_and_clamps_beyond() {
        assert!((drive_zoom_target(460.0, 460.0) - DRIVE_ZOOM_MAX).abs() < 1e-6);
        assert!((drive_zoom_target(9999.0, 460.0) - DRIVE_ZOOM_MAX).abs() < 1e-6);
    }

    #[test]
    fn zoom_grows_gradually_with_pace() {
        let slow = drive_zoom_target(115.0, 460.0);
        let mid = drive_zoom_target(230.0, 460.0);
        let fast = drive_zoom_target(345.0, 460.0);
        assert!(slow > DRIVE_ZOOM_BASE && mid > slow && fast > mid && fast < DRIVE_ZOOM_MAX);
        let expect = DRIVE_ZOOM_BASE + (DRIVE_ZOOM_MAX - DRIVE_ZOOM_BASE) * 0.5;
        assert!((mid - expect).abs() < 1e-6);
    }

    #[test]
    fn zoom_step_eases_instead_of_snapping() {
        // One frame toward max only covers a fraction of the gap — a quick
        // throttle tap barely moves the view.
        let next = drive_zoom_step(DRIVE_ZOOM_BASE, DRIVE_ZOOM_MAX, 1.0 / 60.0);
        assert!(next > DRIVE_ZOOM_BASE, "never started: {next}");
        assert!(
            next < DRIVE_ZOOM_BASE + (DRIVE_ZOOM_MAX - DRIVE_ZOOM_BASE) * 0.1,
            "snapped out too fast: {next}"
        );
    }

    #[test]
    fn zooming_out_is_lazier_than_zooming_in() {
        // Same gap, same frame: easing out covers less ground than easing
        // back in, so holding speed creeps out but lifting off recovers fast.
        let gap = 0.4;
        let out = drive_zoom_step(DRIVE_ZOOM_BASE, DRIVE_ZOOM_BASE + gap, 1.0 / 60.0);
        let back =
            drive_zoom_step(DRIVE_ZOOM_BASE + gap, DRIVE_ZOOM_BASE, 1.0 / 60.0);
        let out_moved = out - DRIVE_ZOOM_BASE;
        let in_moved = (DRIVE_ZOOM_BASE + gap) - back;
        assert!(out_moved > 0.0 && in_moved > 0.0);
        assert!(
            out_moved < in_moved,
            "out {out_moved} should lag in {in_moved}"
        );
    }
}
