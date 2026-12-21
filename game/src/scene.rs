//! Freeroam 2D driving world (`scene`).
//!
//! [`ScenePlugin`] builds the whole visible test world: a flat-background
//! 2D camera that follows the truck, the Ram 2500 sprite (loaded from the
//! game's own `assets/` dir so Bevy's `AssetServer` stays idiomatic),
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
use crate::players::{
    Player, PlayerColor, PlayerId, PlayerInputSource, PlayersRoster, shared_center,
    shared_zoom_step, shared_zoom_target, spawn_pos,
};
use crate::walk::{PlayerWalker, WALKER_BASE_ROTATION, WALKER_SIZE, WalkState};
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
    // Launcher-selected profile whose save should be loaded and updated.
    pub profile_id: u8,
}

impl Default for RendererArgs {
    fn default() -> Self {
        RendererArgs {
            vehicle_file: DEFAULT_VEHICLE_FILE.to_string(),
            editor: false,
            profile_id: 1,
        }
    }
}

impl RendererArgs {
    // Read game and profile flags from the process args. Unrelated options
    // are ignored because Bevy and the launcher may add their own flags.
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
            } else if let Some(raw) = arg.strip_prefix("--profile=") {
                if let Ok(profile_id) = raw.parse::<u8>() {
                    if (1..=crate::engine::engine_save_manager::MAX_PROFILES).contains(&profile_id)
                    {
                        out.profile_id = profile_id;
                    }
                }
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
// nothing (the truck sprite stays invisible). Pointing the plugin at the
// absolute dir found here fixes every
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
// dots, plus the per-frame camera-follow and Escape-to-close-editor systems.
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
                sync_players_system,
                sync_player_art_system,
                follow_camera_system,
                speed_zoom_system,
                sync_avatar_visibility_system,
                handle_escape_system,
            ),
        );
    }
}

// Which rig art every player drives right now. Shared across the couch for
// now (per-player garages come later): the catalog-selected vehicle when
// ready, else the `--vehicle` file / Ram fallback.
fn rig_art(
    catalog: Option<&crate::vehicles::VehicleCatalog>,
    current: Option<&crate::vehicles::CurrentVehicle>,
    args: &RendererArgs,
) -> (String, Vec2) {
    match (catalog, current) {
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
    }
}

// Spawn one full couch body: the player entity (mode + car pose + feet +
// controller + tint) plus its truck + walker sprites. Car and feet start on
// the spawn ring; the truck stays visible while driving AND parked (on foot
// it sits where you left it), the walker hides until hop-out.
fn spawn_player_bundle(
    commands: &mut Commands,
    asset_server: &AssetServer,
    player_art: crate::config::PlayerCustomizationSettings,
    id: PlayerId,
    input: PlayerInputSource,
    home: Vec2,
    vehicle_file: String,
    sprite_size: Vec2,
) {
    // Trucks wear their real paint (no tint — nametags tell players apart);
    // walkers keep the player tint so feet read at a glance too.
    let tint = PlayerColor::of(id).0;
    commands.spawn((
        Player { id },
        input,
        PlayerColor(tint),
        crate::status::PlayerStatus::default(),
        crate::lighting::PlayerLights::default(),
        AvatarMode::Driving,
        DriveState {
            pos: home,
            ..Default::default()
        },
        WalkState {
            pos: home,
            ..Default::default()
        },
    ));
    commands.spawn((
        Sprite {
            image: asset_server.load(vehicle_file.clone()),
            color: Color::WHITE,
            custom_size: Some(sprite_size),
            ..default()
        },
        Transform::from_xyz(home.x, home.y, 2.0)
            .with_rotation(Quat::from_rotation_z(SPRITE_BASE_ROTATION)),
        PlayerTruck { owner: id },
    ));
    commands.spawn((
        Sprite {
            image: asset_server.load(player_art.art.asset_path()),
            color: tint,
            custom_size: Some(WALKER_SIZE),
            ..default()
        },
        Transform::from_xyz(home.x, home.y, 3.0)
            .with_rotation(Quat::from_rotation_z(WALKER_BASE_ROTATION)),
        Visibility::Hidden,
        PlayerWalker { owner: id },
    ));
}

// One-shot world setup: follow camera, ground dots, spawn marker + one
// body per roster entry (solo default = the historic single truck).
fn setup_scene(
    mut commands: Commands,
    args: Res<RendererArgs>,
    asset_server: Res<AssetServer>,
    player_art: Option<Res<crate::config::PlayerCustomizationSettings>>,
    roster: Option<Res<PlayersRoster>>,
    catalog: Option<Res<crate::vehicles::VehicleCatalog>>,
    current: Option<Res<crate::vehicles::CurrentVehicle>>,
) {
    let (vehicle_file, sprite_size) = rig_art(catalog.as_deref(), current.as_deref(), &args);
    // 2D camera at the origin (follow system keeps it glued to the players).
    commands.spawn((Camera2d, Transform::from_xyz(0.0, 0.0, 999.0)));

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

    // One body per roster entry (solo default = the historic single truck at
    // the origin). A missing art file logs a Bevy asset error — degraded,
    // never a crash.
    let entries: Vec<(PlayerId, PlayerInputSource)> = roster
        .as_ref()
        .map(|r| r.active.iter().map(|c| (c.id, c.input)).collect())
        .unwrap_or_else(|| vec![(PlayerId(0), PlayerInputSource::Keyboard)]);
    let n = entries.len().max(1);
    let player_art = player_art.as_deref().copied().unwrap_or_default();
    for (i, (id, input)) in entries.iter().enumerate() {
        let _ = i;
        spawn_player_bundle(
            &mut commands,
            &asset_server,
            player_art,
            *id,
            *input,
            spawn_pos(id.index(), n),
            vehicle_file.clone(),
            sprite_size,
        );
    }
}

// Keep live bodies matching the lobby roster: spawn bundles for joined
// players (on the spawn ring), despawn everything owned by removed ones.
// Runs every frame but only touches the world on roster edits.
#[allow(clippy::too_many_arguments)]
fn sync_players_system(
    mut commands: Commands,
    roster: Option<Res<PlayersRoster>>,
    asset_server: Res<AssetServer>,
    args: Res<RendererArgs>,
    catalog: Option<Res<crate::vehicles::VehicleCatalog>>,
    current: Option<Res<crate::vehicles::CurrentVehicle>>,
    player_art: Option<Res<crate::config::PlayerCustomizationSettings>>,
    players: Query<(Entity, &Player)>,
    mut sources: Query<(&Player, &mut PlayerInputSource)>,
    trucks: Query<(Entity, &PlayerTruck)>,
    walkers: Query<(Entity, &PlayerWalker)>,
) {
    let Some(roster) = roster.as_ref() else {
        return;
    };
    if !roster.is_changed() {
        return;
    }
    // Push lobby controller edits onto the live bodies (re-pointing P2 at
    // the keyboard must take effect without a respawn).
    for (player, mut source) in &mut sources {
        if let Some(cfg) = roster.active.iter().find(|c| c.id == player.id) {
            source.set_if_neq(cfg.input);
        }
    }
    let live: Vec<PlayerId> = players.iter().map(|(_, p)| p.id).collect();
    // Despawn removed slots (player entity + both sprites).
    for (entity, player) in &players {
        if !roster.active.iter().any(|c| c.id == player.id) {
            commands.entity(entity).despawn();
        }
    }
    for (entity, truck) in &trucks {
        if !roster.active.iter().any(|c| c.id == truck.owner) {
            commands.entity(entity).despawn();
        }
    }
    for (entity, walker) in &walkers {
        if !roster.active.iter().any(|c| c.id == walker.owner) {
            commands.entity(entity).despawn();
        }
    }
    // Spawn joined slots (skip ones already live — e.g. from `setup_scene`).
    // Sprites always travel with their player entity (spawned + despawned
    // together), so the player list alone decides who still needs a bundle.
    let (vehicle_file, sprite_size) = rig_art(catalog.as_deref(), current.as_deref(), &args);
    let player_art = player_art
        .as_deref()
        .copied()
        .unwrap_or_default();
    let n = roster.count();
    for cfg in &roster.active {
        if live.contains(&cfg.id) {
            continue;
        }
        spawn_player_bundle(
            &mut commands,
            &asset_server,
            player_art,
            cfg.id,
            cfg.input,
            spawn_pos(cfg.id.index(), n),
            vehicle_file.clone(),
            sprite_size,
        );
    }
}

fn sync_player_art_system(
    asset_server: Res<AssetServer>,
    player_art: Res<crate::config::PlayerCustomizationSettings>,
    mut walkers: Query<(&PlayerWalker, &mut Sprite)>,
    mut applied_art: Local<Option<crate::config::PlayerArt>>,
) {
    if *applied_art == Some(player_art.art) {
        return;
    }
    *applied_art = Some(player_art.art);
    let image = asset_server.load(player_art.art.asset_path());
    for (_, mut sprite) in &mut walkers {
        sprite.image = image.clone();
    }
}

// Each walker visible on foot, tucked away while driving (trucks always
// stay — parked cars don't vanish when you step out). Per owner, so couch
// players hop independently.
//
// (Walkers cast no shadow of their own — their body sat inside their own
// light and made it flicker. See `crate::lighting`.)
fn sync_avatar_visibility_system(
    players: Query<(&Player, &AvatarMode)>,
    mut query: Query<(&PlayerWalker, &mut Visibility)>,
) {
    let modes: Vec<(PlayerId, bool)> = players.iter().map(|(p, a)| (p.id, a.on_foot())).collect();
    for (walker, mut vis) in &mut query {
        let want = if modes
            .iter()
            .any(|(id, foot)| *id == walker.owner && *foot)
        {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        vis.set_if_neq(want);
    }
}

// Avatar positions for the shared camera: each player's car pos while
// driving, walker pos on foot.
fn avatar_positions(
    players: &Query<(&Player, &AvatarMode, &DriveState, &WalkState)>,
) -> Vec<Vec2> {
    players
        .iter()
        .map(|(_, mode, car, walker)| {
            if mode.on_foot() {
                walker.pos
            } else {
                car.pos
            }
        })
        .collect()
}

// Keep the camera glued to the couch: solo follows the one avatar exactly
// like before; 2–4 center on the middle of all avatars with light smoothing
// (fast follow, no laggy rubber-banding). Paused while the Map Editor owns
// the camera (it pans/zooms freely — see `map_editor::editor_camera_system`).
#[allow(clippy::type_complexity)]
fn follow_camera_system(
    time: Res<Time>,
    players: Query<(&Player, &AvatarMode, &DriveState, &WalkState)>,
    mode: Option<Res<crate::map_editor::EditorMode>>,
    mut query: Query<&mut Transform, (With<Camera>, Without<PlayerTruck>, Without<PlayerWalker>)>,
) {
    if mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let target = shared_center(&avatar_positions(&players));
    let t = 1.0 - (-8.0 * time.delta_secs()).exp();
    for mut transform in &mut query {
        transform.translation.x += (target.x - transform.translation.x) * t;
        transform.translation.y += (target.y - transform.translation.y) * t;
    }
}

// Ease the camera zoom. Solo keeps today's feel exactly (pace-based zoom:
// slow driving holds the framing, fast driving sees further ahead, capped
// at `DRIVE_ZOOM_MAX`; on foot the view relaxes to base). With 2–4 players
// the zoom instead fits the whole couch (see `shared_zoom_target`), easing
// out as players split up and back in as they regroup. Paused while the Map
// Editor owns the camera (it zooms freely + restores scale 1 on exit — see
// `map_editor::editor_camera_system`).
#[allow(clippy::type_complexity)]
fn speed_zoom_system(
    time: Res<Time>,
    params: Res<DriveParams>,
    players: Query<(&Player, &AvatarMode, &DriveState, &WalkState)>,
    mode: Option<Res<crate::map_editor::EditorMode>>,
    mut query: Query<&mut Projection, (With<Camera>, Without<PlayerTruck>, Without<PlayerWalker>)>,
) {
    if mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let bodies: Vec<(&AvatarMode, &DriveState)> =
        players.iter().map(|(_, m, c, _)| (m, c)).collect();
    let dt = time.delta_secs();
    if bodies.len() < 2 {
        let target = match bodies.first() {
            None => DRIVE_ZOOM_BASE,
            Some((avatar, car)) if avatar.on_foot() => DRIVE_ZOOM_BASE,
            Some((_, car)) => drive_zoom_target(car.speed.abs(), params.max_forward),
        };
        for mut projection in &mut query {
            let Projection::Orthographic(proj) = projection.as_mut() else {
                continue;
            };
            proj.scale = drive_zoom_step(proj.scale, target, dt);
        }
        return;
    }
    let target = shared_zoom_target(&avatar_positions(&players));
    for mut projection in &mut query {
        let Projection::Orthographic(proj) = projection.as_mut() else {
            continue;
        };
        proj.scale = shared_zoom_step(proj.scale, target, dt);
    }
}

// Escape clears the current Map Editor selection/drag first, then closes the
// editor. It never exits the game; use the window close button to quit.
fn handle_escape_system(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Option<ResMut<crate::map_editor::EditorMode>>,
    editor: Option<ResMut<crate::map_editor::EditorState>>,
) {
    if !keys.just_pressed(KeyCode::Escape) {
        return;
    }
    if let Some(mut mode) = mode {
        if mode.active {
            if let Some(mut editor) = editor {
                if editor.selected_point.is_some()
                    || editor.selected_prop.is_some()
                    || editor.dragging
                {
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
        }
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;

    #[test]
    fn escape_does_not_request_app_exit() {
        let mut app = App::new();
        app.init_resource::<ButtonInput<KeyCode>>()
            .add_message::<AppExit>()
            .add_systems(Update, handle_escape_system);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);

        app.update();

        assert!(app.world().resource::<Messages<AppExit>>().is_empty());
    }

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
        // will look — otherwise the sprite is silently invisible. The root
        // `assets/` dir is the single art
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
    fn default_truck_art_resolves_to_a_real_png() {
        // The runtime path (minus the window): resolve the assets dir
        // exactly like `run()` does and check the file the asset server
        // would read. If this fails, the in-game sprite is invisible.
        //
        // The file is checked directly instead of through Bevy's async
        // asset server: the server reads on a background task, and a
        // headless test that never gets a window would race it (the
        // asset would still be "Loading" when the assertion runs). What
        // the game can actually break is the DIR (wrong base path) and
        // the FILE (missing, or not a PNG the loader can decode) — both
        // are checked here, deterministically.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().expect("game/ has a parent");
        let assets_dir =
            resolve_assets_dir(root, &root.join("target").join("debug"), manifest);
        let art = assets_dir.join(DEFAULT_VEHICLE_FILE);
        assert!(
            art.is_file(),
            "default truck art missing: {} (base {})",
            art.display(),
            assets_dir.display()
        );
        let bytes = std::fs::read(&art).expect("read the truck art");
        assert!(
            bytes.len() > 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n",
            "default truck art is not a PNG: {}",
            art.display()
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
