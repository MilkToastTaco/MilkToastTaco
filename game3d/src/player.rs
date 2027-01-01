//! On-foot player: smoothed keyboard/gamepad walker glued to the terrain +
//! switchable first/third-person camera with mouse or gamepad look.
//!
//! Kinematic arcade movement with swept collision and acceleration:
//! velocity ramps toward the wish direction (acceleration on the ground,
//! weaker air control while jumping), gravity + jumping off the hills, and
//! terrain collision as ground-clamping — feet sample the exact same
//! `HeightSource` the mesher drew, so you always land on the visible hills
//! (even ones regrown under you with `T`). World-edge clamping keeps you on
//! the land, and facing eases toward travel (third person) or the look yaw
//! (first person).
//!
//! Cameras: `C` toggles first-person eyes (`EYE_HEIGHT` over the feet,
//! body hidden) and a smoothed third-person boom behind the head. Both are
//! steered by the same look yaw/pitch, and movement is always camera-relative,
//! so `W` means "away from me". Click captures the mouse for looking; the
//! gamepad right stick looks without capture. `Esc` releases the mouse first,
//! then closes menus before quitting, and opening the editor (`E`) always
//! releases it for the orbit rig.
//!
//! All the math helpers are pure (no Bevy) so movement stays unit-tested
//! without opening a window.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use avian3d::prelude::*;
use bevy::ecs::message::MessageReader;
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::mouse::{MouseButton, MouseMotion};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use bevy_egui::{EguiContexts, EguiPrimaryContextPass};
use serde_json::Value;

use crate::configuration::{ConfigurationMenu, GameConfiguration};
use crate::editor::EditorState;
use crate::gamepad_input;
use crate::inventory::{InventoryMenu, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::maps::TerrainHeights;
use crate::multiplayer::{MultiplayerSession, OwnedPlayerState};
use crate::notifications::NotificationCenter;
use crate::player_stats::PlayerStats;
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::sky::atmosphere_camera_components;
use crate::terrain::{HeightSource, Terrain, TerrainChunk};
use crate::tool_placement::{PlacedToolAdjustment, ToolPlacementState};
use crate::vehicle::{Driving, Vehicle, VehicleState};
use crate::vehicle_menu::VehicleMenu;
use crate::wires::WireModeState;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

// Walk speed in world units per second.
const WALK_SPEED: f32 = 6.0;
// Sprint multiplier while holding Shift.
const SPRINT_MULTIPLIER: f32 = 1.8;
// How fast horizontal velocity chases the target (per second, exponential).
const GROUND_ACCEL: f32 = 12.0;
// Weaker steering while airborne so jumps commit a little.
const AIR_ACCEL: f32 = 3.5;
// Downward pull in world units per second squared.
const GRAVITY: f32 = 22.0;
// Take-off speed when jumping.
const JUMP_SPEED: f32 = 8.5;
// How fast facing turns toward travel/look (radians per second).
const TURN_SPEED: f32 = 10.0;
// Third-person boom smoothing (higher = tighter).
const CAMERA_TIGHTNESS: f32 = 8.0;
// Eye height above the feet in first person.
const EYE_HEIGHT: f32 = 1.62;
// Third-person boom length behind the head.
const THIRD_DIST: f32 = 7.5;
// Mouse-look sensitivity (radians per pixel) + pitch clamp.
const LOOK_SENS: f32 = 0.0025;
const PITCH_LIMIT: f32 = 1.45;
const VEHICLE_ORBIT_PITCH: f32 = -0.36;
pub(crate) const PLAYER_MODEL_FILE: &str = "3D/characters/mtt_player_character1.glb";
const PLAYER_MOVEMENT_THRESHOLD: f32 = 0.15;
const WALK_ANIMATION_SPEED: f32 = 1.4;
// Player body: capsule radius 0.4, mid-section 1.0 -> 1.8 tall.
pub(crate) const BODY_RADIUS: f32 = 0.4;
pub(crate) const BODY_LENGTH: f32 = 1.0;
// Feet rest on the terrain, so the capsule centre hovers half its height.
pub(crate) const STAND_OFFSET: f32 = BODY_LENGTH * 0.5 + BODY_RADIUS;
// Keep this far from the world edge so you can't leave the land.
const EDGE_MARGIN: f32 = 1.0;

/// Marker on the walker body.
#[derive(Component)]
pub struct Player;

#[derive(Resource)]
struct PlayerCharacterAssets {
    graph: Handle<AnimationGraph>,
    idle: AnimationNodeIndex,
    walk: AnimationNodeIndex,
}

#[derive(Component, Default)]
pub(crate) struct PlayerAnimationState {
    last_translation: Option<Vec3>,
    active_gait: Option<PlayerGait>,
}

#[derive(Component)]
pub(crate) struct AnimatedCharacter;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayerGait {
    Idle,
    Walk,
}

/// Facing of the walker (radians, yaw). Eases toward travel (third
/// person) or the look yaw (first person) each frame.
#[derive(Component)]
struct PlayerHeading(f32);

/// Live velocity of the walker: `x/z` steer across the land, `y` is the
/// vertical (jump/gravity) speed. Smoothed every frame, never snapped.
#[derive(Component, Default)]
pub(crate) struct PlayerVelocity(pub(crate) Vec3);

/// Marker on the camera so follow + editor systems find it.
#[derive(Component)]
pub struct FollowCamera;

/// Which camera rides the walker. `C` toggles; first person is the
/// default because that is the fun new toy.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    #[default]
    First,
    Third,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum VehicleCameraMode {
    #[default]
    Fixed,
    Free,
}

/// Posts a short view label when camera-change notices are enabled.
fn announce_camera_mode(enabled: bool, notifications: Option<&mut NotificationCenter>, mode: &str) {
    if enabled {
        if let Some(notifications) = notifications {
            notifications.notify(format!("Camera: {mode}"));
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct UiKeyboardBlocked(pub(crate) bool);

/// Vehicle view is independent of the on-foot first/third-person choice.
#[derive(Resource)]
struct VehicleCamera {
    mode: VehicleCameraMode,
    yaw: f32,
    pitch: f32,
    vehicle: Option<Entity>,
}

impl Default for VehicleCamera {
    fn default() -> Self {
        Self {
            mode: VehicleCameraMode::Fixed,
            yaw: 0.0,
            pitch: VEHICLE_ORBIT_PITCH,
            vehicle: None,
        }
    }
}

/// Shared mouse-look angles (radians). Yaw 0 faces -z, pitch 0 is level,
/// positive pitch looks up. Both camera modes + movement read this.
#[derive(Resource, Debug, Clone, Copy)]
pub struct LookAngles {
    pub yaw: f32,
    pub pitch: f32,
}

impl Default for LookAngles {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
        }
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    let transform = world
        .get::<Transform>(player)
        .ok_or_else(|| "player has no transform".to_string())?;
    let heading = world
        .get::<PlayerHeading>(player)
        .ok_or_else(|| "player has no heading".to_string())?;
    let velocity = world
        .get::<PlayerVelocity>(player)
        .ok_or_else(|| "player has no velocity".to_string())?;
    let look = world
        .get_resource::<LookAngles>()
        .ok_or_else(|| "player look state is not initialized".to_string())?;
    let camera_mode = world
        .get_resource::<CameraMode>()
        .ok_or_else(|| "camera mode is not initialized".to_string())?;
    Ok(serde_json::json!({
        "position": [transform.translation.x, transform.translation.y, transform.translation.z],
        "heading": heading.0,
        "velocity": [velocity.0.x, velocity.0.y, velocity.0.z],
        "look_yaw": look.yaw,
        "look_pitch": look.pitch,
        "camera_mode": match camera_mode {
            CameraMode::First => "first",
            CameraMode::Third => "third",
        },
    }))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    let position = saved_vec3(state, "position")?;
    let velocity = saved_vec3(state, "velocity")?;
    let heading = state
        .get("heading")
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .ok_or_else(|| "saved player heading is invalid".to_string())?
        .rem_euclid(TAU);
    let camera_mode = match state.get("camera_mode").and_then(Value::as_str) {
        Some("first") => Some(CameraMode::First),
        Some("third") => Some(CameraMode::Third),
        Some(mode) => return Err(format!("unknown saved camera mode '{mode}'")),
        None => None,
    };
    if world.get::<Transform>(player).is_none()
        || world.get::<PlayerHeading>(player).is_none()
        || world.get::<PlayerVelocity>(player).is_none()
    {
        return Err("player is missing required movement components".to_string());
    }

    let Some(mut transform) = world.get_mut::<Transform>(player) else {
        return Err("player has no transform".to_string());
    };
    transform.translation = position;
    transform.rotation = Quat::from_rotation_y(heading);
    let Some(mut player_heading) = world.get_mut::<PlayerHeading>(player) else {
        return Err("player has no heading".to_string());
    };
    player_heading.0 = heading;
    let Some(mut player_velocity) = world.get_mut::<PlayerVelocity>(player) else {
        return Err("player has no velocity".to_string());
    };
    player_velocity.0 = velocity;

    let look_yaw = state
        .get("look_yaw")
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .unwrap_or(heading);
    let look_pitch = state
        .get("look_pitch")
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .unwrap_or_default()
        .clamp(-PITCH_LIMIT, PITCH_LIMIT);
    if let Some(mut look) = world.get_resource_mut::<LookAngles>() {
        look.yaw = look_yaw.rem_euclid(TAU);
        look.pitch = look_pitch;
    }
    if let (Some(mode), Some(mut current_mode)) =
        (camera_mode, world.get_resource_mut::<CameraMode>())
    {
        *current_mode = mode;
    }
    Ok(())
}

fn saved_vec3(state: &Value, key: &str) -> Result<Vec3, String> {
    let values = state
        .get(key)
        .and_then(Value::as_array)
        .filter(|values| values.len() == 3)
        .ok_or_else(|| format!("saved player {key} is invalid"))?;
    let mut components = [0.0; 3];
    for (index, value) in values.iter().enumerate() {
        components[index] = value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("saved player {key} is invalid"))?;
    }
    Ok(Vec3::from_array(components))
}

/// Read the WASD/arrows wish direction (x = strafe, y = forward/back).
/// Camera-relative at use time: W means away from the viewer.
/// Normalised so diagonals don't sprint for free. Pure for testability.
fn wish_dir(keys: &ButtonInput<KeyCode>, left_stick: Vec2) -> Vec2 {
    let x = (keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight)) as i8 as f32
        - (keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft)) as i8 as f32
        + left_stick.x;
    let y = (keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown)) as i8 as f32
        - (keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp)) as i8 as f32
        - left_stick.y;
    let dir = Vec2::new(x, y);
    if dir.length_squared() > 1.0 {
        dir.normalize()
    } else {
        dir
    }
}

/// Walk speed for this frame (sprint while holding either Shift).
fn move_speed(keys: &ButtonInput<KeyCode>) -> f32 {
    if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
        WALK_SPEED * SPRINT_MULTIPLIER
    } else {
        WALK_SPEED
    }
}

/// Rotate a screen wish into world space for a look yaw (yaw 0 = -z).
/// Pure for testability.
fn camera_relative_wish(wish: Vec2, yaw: f32) -> Vec2 {
    // Camera forward/right on the ground plane.
    let forward = Vec2::new(-yaw.sin(), -yaw.cos());
    let right = Vec2::new(yaw.cos(), -yaw.sin());
    // wish.y is -1 for W (forward), so forward contribution is `-wish.y`.
    right * wish.x - forward * wish.y
}

/// Ease `current` horizontal velocity toward `target` with an exponential
/// rate (frame-rate independent). Pure for testability.
fn accelerate(current: Vec2, target: Vec2, rate: f32, dt: f32) -> Vec2 {
    current.lerp(target, damp_factor(rate, dt))
}

/// Step vertical motion under gravity, landing on `ground_centre` (the
/// capsule-centre height of standing on the terrain). Returns
/// `(new_y, new_vy, grounded)`. Snaps up when the land rises into you.
/// Pure for testability.
fn integrate_vertical(y: f32, vy: f32, ground_centre: f32, dt: f32) -> (f32, f32, bool) {
    let new_vy = vy - GRAVITY * dt;
    let new_y = y + new_vy * dt;
    if new_y <= ground_centre {
        (ground_centre, 0.0, true)
    } else {
        (new_y, new_vy, false)
    }
}

/// Fold one mouse-motion delta into look angles (mouse right = turn
/// right, mouse up = look up), wrapping yaw and clamping pitch.
/// Pure for testability.
fn apply_look(yaw: f32, pitch: f32, dx: f32, dy: f32) -> (f32, f32) {
    let yaw = (yaw - dx * LOOK_SENS).rem_euclid(TAU);
    let pitch = (pitch - dy * LOOK_SENS).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    (yaw, pitch)
}

fn apply_gamepad_look(yaw: f32, pitch: f32, stick: Vec2, delta_secs: f32) -> (f32, f32) {
    let yaw = (yaw - stick.x * gamepad_input::CAMERA_LOOK_SPEED * delta_secs).rem_euclid(TAU);
    let pitch = (pitch + stick.y * gamepad_input::CAMERA_LOOK_SPEED * delta_secs)
        .clamp(-PITCH_LIMIT, PITCH_LIMIT);
    (yaw, pitch)
}

fn camera_toggle_requested(
    keys: &ButtonInput<KeyCode>,
    in_vehicle: bool,
    gamepad_toggle: bool,
) -> bool {
    keys.just_pressed(KeyCode::KeyC) || (in_vehicle && gamepad_toggle)
}

fn jump_requested(keys: &ButtonInput<KeyCode>, gamepad_jump: bool) -> bool {
    keys.just_pressed(KeyCode::Space) || gamepad_jump
}

/// Look direction for a yaw/pitch pair (unit length). Pure for testability.
fn look_dir(yaw: f32, pitch: f32) -> Vec3 {
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    Vec3::new(-sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch)
}

/// Keep a position on the land (half-extent per axis). Pure for testability.
fn clamp_bounds(pos: Vec3, half_extent: Vec2) -> Vec3 {
    Vec3::new(
        pos.x.clamp(-half_extent.x, half_extent.x),
        pos.y,
        pos.z.clamp(-half_extent.y, half_extent.y),
    )
}

/// Yaw facing a world-space ground direction (forward = -z at yaw 0,
/// Bevy convention). Pure for testability.
fn target_heading(dir: Vec2) -> f32 {
    (-dir.x).atan2(-dir.y)
}

/// Turn `current` toward `target` by at most `max_step`, taking the short
/// way around the wrap. Pure for testability.
fn turn_towards(current: f32, target: f32, max_step: f32) -> f32 {
    let mut diff = (target - current).rem_euclid(TAU);
    if diff > PI {
        diff -= TAU;
    }
    current + diff.clamp(-max_step, max_step)
}

/// Exponential smoothing factor for `rate` over `dt` (frame-rate
/// independent lerp weight, always 0..1). Pure for testability.
fn damp_factor(rate: f32, dt: f32) -> f32 {
    1.0 - (-rate * dt).exp()
}

/// Bevy glue: spawn walker + camera, then look/move/follow each frame
/// (move before camera so every view rides the fresh position).
pub struct PlayerPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PlayerInputSet;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CameraMode>()
            .init_resource::<VehicleCamera>()
            .init_resource::<UiKeyboardBlocked>()
            .init_resource::<JobBoardMenu>()
            .init_resource::<ShopMenu>()
            .init_resource::<ToolPlacementState>()
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<LookAngles>()
            .add_systems(Startup, (spawn_player, spawn_camera))
            .add_systems(Update, update_player_animation.after(move_player))
            .add_systems(
                Update,
                (look_player, move_player, follow_camera)
                    .chain()
                    .in_set(PlayerInputSet),
            )
            .add_systems(Update, send_owned_player_state.after(move_player))
            .add_systems(Update, update_world_camera_clip);
        app.add_systems(
            EguiPrimaryContextPass,
            (
                (update_camera_keyboard, toggle_camera_mode).chain(),
                lock_cursor,
            ),
        );
    }
}

// Spawn the player with a collision capsule and an animated model attached.
fn spawn_player(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut animation_graphs: ResMut<Assets<AnimationGraph>>,
    heights: Res<TerrainHeights>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    world_chunks: Option<Res<WorldChunkNeighborhood>>,
) {
    let world_mode = world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled);
    let ground = if world_mode {
        world_chunks
            .as_ref()
            .and_then(|chunks| chunks.sample_render_height(0.0, 6.0))
            .unwrap_or_else(|| heights.height(0.0, 6.0))
    } else {
        heights.height(0.0, 6.0)
    };
    let y = ground + STAND_OFFSET;
    crate::logging::note(
        "player",
        &format!(
            "Spawned player at (0.0, {:.2}, 6.0){}",
            y,
            if world_mode {
                " in world-chunk mode"
            } else {
                ""
            }
        ),
    );
    let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(PLAYER_MODEL_FILE));
    let (graph, animation_nodes) = AnimationGraph::from_clips([
        asset_server.load(GltfAssetLabel::Animation(0).from_asset(PLAYER_MODEL_FILE)),
        asset_server.load(GltfAssetLabel::Animation(2).from_asset(PLAYER_MODEL_FILE)),
    ]);
    commands.insert_resource(PlayerCharacterAssets {
        graph: animation_graphs.add(graph),
        idle: animation_nodes[0],
        walk: animation_nodes[1],
    });

    let player = commands
        .spawn((
            Player,
            AnimatedCharacter,
            PlayerStats::default(),
            crate::temperature::PlayerTemperature::default(),
            PlayerHeading(0.0),
            PlayerVelocity::default(),
            PlayerAnimationState::default(),
            RigidBody::Kinematic,
            Collider::capsule(BODY_RADIUS, BODY_LENGTH),
            Visibility::Visible,
            Transform::from_xyz(0.0, y, 6.0),
        ))
        .id();
    commands.entity(player).with_children(|parent| {
        parent.spawn((
            WorldAssetRoot(scene),
            Transform::from_xyz(0.0, -STAND_OFFSET, 0.0),
        ));
    });
}

// One-shot: the eye camera (positioned properly on its first follow tick).
fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        FollowCamera,
        Camera3d::default(),
        atmosphere_camera_components(),
        Transform::from_xyz(0.0, 10.0, 16.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

// Follow horizontal player motion with the authored idle and walk cycles.
fn update_player_animation(
    time: Res<Time>,
    animations: Res<PlayerCharacterAssets>,
    mut commands: Commands,
    children: Query<&Children>,
    mut players: Query<(Entity, &Transform, &mut PlayerAnimationState), With<AnimatedCharacter>>,
    mut animation_players: Query<(
        Entity,
        &mut AnimationPlayer,
        Option<&mut AnimationTransitions>,
    )>,
) {
    let dt = time.delta_secs();
    for (entity, transform, mut state) in &mut players {
        let gait = state.last_translation.map_or(PlayerGait::Idle, |previous| {
            if player_is_moving(previous, transform.translation, dt) {
                PlayerGait::Walk
            } else {
                PlayerGait::Idle
            }
        });
        state.last_translation = Some(transform.translation);
        if state.active_gait == Some(gait) {
            continue;
        }

        let animation = match gait {
            PlayerGait::Idle => animations.idle,
            PlayerGait::Walk => animations.walk,
        };
        let speed = player_animation_speed(gait);
        for descendant in children.iter_descendants(entity) {
            let Ok((animation_entity, mut player, transitions)) =
                animation_players.get_mut(descendant)
            else {
                continue;
            };

            if let Some(mut transitions) = transitions {
                transitions
                    .play(&mut player, animation, Duration::from_millis(150))
                    .repeat()
                    .set_speed(speed);
            } else {
                let mut transitions = AnimationTransitions::new();
                transitions
                    .play(&mut player, animation, Duration::ZERO)
                    .repeat()
                    .set_speed(speed);
                commands
                    .entity(animation_entity)
                    .insert((AnimationGraphHandle(animations.graph.clone()), transitions));
            }
            state.active_gait = Some(gait);
            break;
        }
    }
}

fn player_is_moving(previous: Vec3, current: Vec3, delta_secs: f32) -> bool {
    if !delta_secs.is_finite() || delta_secs <= 0.0 || !previous.is_finite() || !current.is_finite()
    {
        return false;
    }

    let horizontal_delta = Vec2::new(current.x - previous.x, current.z - previous.z);
    horizontal_delta.length() / delta_secs > PLAYER_MOVEMENT_THRESHOLD
}

fn player_animation_speed(gait: PlayerGait) -> f32 {
    match gait {
        PlayerGait::Idle => 1.0,
        PlayerGait::Walk => WALK_ANIMATION_SPEED,
    }
}

fn update_world_camera_clip(
    settings: Option<Res<WorldTerrainSettings>>,
    configuration: Option<Res<crate::configuration::GameConfiguration>>,
    mut cameras: Query<&mut Projection, With<FollowCamera>>,
) {
    let (Some(settings), Some(configuration)) = (settings, configuration) else {
        return;
    };
    if !settings.enabled {
        return;
    }
    let radius = if settings.radius_override {
        settings.radius
    } else {
        configuration.render_distance
    };
    let far = (radius as f32 + 2.0) * 1_500.0;
    for mut projection in &mut cameras {
        if matches!(&*projection, Projection::Perspective(perspective) if perspective.far != far) {
            if let Projection::Perspective(perspective) = &mut *projection {
                perspective.far = far;
            }
        }
    }
}

#[derive(SystemParam)]
struct PlayerMovementBlockers<'w> {
    placement: Res<'w, ToolPlacementState>,
    head_adjustment: Res<'w, PlacedToolAdjustment>,
    drone_flight: Option<Res<'w, crate::drone::DroneFlightState>>,
    depot_terminal: Option<Res<'w, crate::depots::DepotTerminalMenu>>,
}

#[derive(SystemParam)]
struct PlayerInputState<'w, 's> {
    gamepads: Query<'w, 's, &'static Gamepad>,
    keyboard_blocked: Res<'w, UiKeyboardBlocked>,
}

#[derive(SystemParam)]
struct CameraNotificationState<'w> {
    keyboard_blocked: Res<'w, UiKeyboardBlocked>,
    depot_terminal: Option<Res<'w, crate::depots::DepotTerminalMenu>>,
    configuration: Option<Res<'w, GameConfiguration>>,
    notifications: Option<ResMut<'w, NotificationCenter>>,
}

fn update_camera_keyboard(
    mut contexts: EguiContexts,
    mut blocked: ResMut<UiKeyboardBlocked>,
    vehicle_menu: Res<VehicleMenu>,
    job_board: Res<JobBoardMenu>,
    shop: Res<ShopMenu>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    movement_blockers: PlayerMovementBlockers,
) {
    blocked.0 = vehicle_menu.open
        || job_board.open
        || shop.open
        || walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        || movement_blockers
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
        || movement_blockers
            .drone_flight
            .as_ref()
            .is_some_and(|flight| flight.active)
        || movement_blockers.placement.blocks_player_movement()
        || movement_blockers.head_adjustment.active
        || contexts
            .ctx_mut()
            .map(|ctx| ctx.egui_wants_keyboard_input())
            .unwrap_or(true);
}

// `C` changes the view for the current context without changing the other.
#[allow(clippy::too_many_arguments)]
fn toggle_camera_mode(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    editor: Res<EditorState>,
    driving: Res<Driving>,
    mut camera_notifications: CameraNotificationState,
    vehicle_menu: Res<VehicleMenu>,
    radial: Res<RadialMenu>,
    job_board: Res<JobBoardMenu>,
    shop: Res<ShopMenu>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    placement: Res<ToolPlacementState>,
    wire_mode: Option<Res<WireModeState>>,
    head_adjustment: Res<PlacedToolAdjustment>,
    mut mode: ResMut<CameraMode>,
    mut vehicle_camera: ResMut<VehicleCamera>,
    vehicles: Query<&Transform, With<Vehicle>>,
) {
    if editor.open
        || radial.open
        || vehicle_menu.open
        || job_board.open
        || shop.open
        || walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        || camera_notifications
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
        || placement.active
        || wire_mode.as_ref().is_some_and(|state| state.active)
        || head_adjustment.active
        || camera_notifications.keyboard_blocked.0
        || !camera_toggle_requested(
            &keys,
            driving.vehicle.is_some(),
            gamepad_input::button_just_pressed(&gamepads, GamepadButton::North),
        )
    {
        return;
    }
    if let Some(vehicle) = driving.vehicle {
        vehicle_camera.mode = match vehicle_camera.mode {
            VehicleCameraMode::Fixed => {
                if let Ok(transform) = vehicles.get(vehicle) {
                    vehicle_camera.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
                    vehicle_camera.pitch = VEHICLE_ORBIT_PITCH;
                }
                VehicleCameraMode::Free
            }
            VehicleCameraMode::Free => VehicleCameraMode::Fixed,
        };
        crate::logging::note(
            "player",
            &format!("Vehicle camera changed to {:?}", vehicle_camera.mode),
        );
        announce_camera_mode(
            camera_notifications
                .configuration
                .as_deref()
                .is_none_or(|configuration| configuration.camera_change_notifications_enabled),
            camera_notifications.notifications.as_deref_mut(),
            match vehicle_camera.mode {
                VehicleCameraMode::Fixed => "Fixed Follow",
                VehicleCameraMode::Free => "Free Follow",
            },
        );
        return;
    }
    *mode = match *mode {
        CameraMode::First => CameraMode::Third,
        CameraMode::Third => CameraMode::First,
    };
    crate::logging::note("player", &format!("Camera mode changed to {:?}", *mode));
    announce_camera_mode(
        camera_notifications
            .configuration
            .as_deref()
            .is_none_or(|configuration| configuration.camera_change_notifications_enabled),
        camera_notifications.notifications.as_deref_mut(),
        match *mode {
            CameraMode::First => "First Person",
            CameraMode::Third => "Third Person",
        },
    );
}

// Click captures the mouse for looking (hidden + locked); opening the
// editor always releases it for the orbit rig. `Esc` releasing is handled
// by the shared quit system (unlock first, quit on the next press).
#[allow(clippy::too_many_arguments)]
fn lock_cursor(
    mouse: Res<ButtonInput<MouseButton>>,
    editor: Res<EditorState>,
    configuration: Option<Res<ConfigurationMenu>>,
    inventory: Res<InventoryMenu>,
    radial: Res<RadialMenu>,
    vehicle_menu: Res<VehicleMenu>,
    job_board: Res<JobBoardMenu>,
    shop: Res<ShopMenu>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    depot_terminal: Option<Res<crate::depots::DepotTerminalMenu>>,
    placement: Res<ToolPlacementState>,
    wire_mode: Option<Res<WireModeState>>,
    head_adjustment: Res<PlacedToolAdjustment>,
    mut contexts: EguiContexts,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let Ok(mut cursor) = cursors.single_mut() else {
        return;
    };
    if placement.active || wire_mode.as_ref().is_some_and(|state| state.active) {
        cursor.grab_mode = CursorGrabMode::Locked;
        cursor.visible = false;
        return;
    }
    if configuration.as_ref().is_some_and(|menu| menu.open)
        || editor.open
        || inventory.open
        || radial.open
        || vehicle_menu.open
        || job_board.open
        || shop.open
        || walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        || depot_terminal.as_ref().is_some_and(|menu| menu.is_open())
        || head_adjustment.active
    {
        cursor.grab_mode = CursorGrabMode::None;
        cursor.visible = true;
        return;
    }
    let pointer_busy = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_pointer_input())
        .unwrap_or(true);
    if (mouse.just_pressed(MouseButton::Left) || mouse.just_pressed(MouseButton::Right))
        && !pointer_busy
    {
        cursor.grab_mode = CursorGrabMode::Locked;
        cursor.visible = false;
    }
}

pub(crate) fn handle_client_escape(
    keys: Res<ButtonInput<KeyCode>>,
    mut configuration: ResMut<ConfigurationMenu>,
    mut depot_terminal: Option<ResMut<crate::depots::DepotTerminalMenu>>,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if !keys.just_pressed(KeyCode::Escape) {
        return;
    }
    if let Some(menu) = depot_terminal.as_deref_mut() {
        if menu.is_open() {
            menu.number = None;
            return;
        }
    }
    if let Ok(mut cursor) = cursors.single_mut() {
        if cursor.grab_mode != CursorGrabMode::None {
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
            return;
        }
    }
    configuration.open = false;
}

// Mouse look requires capture; vehicle recentering also works without it.
#[allow(clippy::too_many_arguments)]
fn look_player(
    time: Res<Time>,
    gamepads: Query<&Gamepad>,
    hold_control: LookHoldControl,
    mut camera_notifications: CameraNotificationState,
    mut motion: MessageReader<MouseMotion>,
    editor: Res<EditorState>,
    radial: Res<RadialMenu>,
    vehicle_menu: Res<VehicleMenu>,
    job_board: Res<JobBoardMenu>,
    shop: Res<ShopMenu>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    driving: Res<Driving>,
    cursors: Query<&CursorOptions, With<PrimaryWindow>>,
    mut look: ResMut<LookAngles>,
    mut vehicle_camera: ResMut<VehicleCamera>,
    vehicles: Query<(&Transform, &LinearVelocity), With<Vehicle>>,
) {
    if editor.open
        || radial.open
        || vehicle_menu.open
        || job_board.open
        || shop.open
        || walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        || camera_notifications
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
    {
        for _ in motion.read() {}
        return;
    }
    if vehicle_camera.vehicle != driving.vehicle {
        vehicle_camera.vehicle = driving.vehicle;
        if let Some(entity) = driving.vehicle {
            if let Ok((transform, _)) = vehicles.get(entity) {
                vehicle_camera.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
                vehicle_camera.pitch = VEHICLE_ORBIT_PITCH;
            }
        }
    }
    let locked = cursors
        .single()
        .is_ok_and(|c| c.grab_mode == CursorGrabMode::Locked);
    let rotating_held_object = hold_control
        .held_object
        .as_ref()
        .is_some_and(|held| held.entity.is_some())
        && (hold_control.keys.pressed(KeyCode::ControlLeft)
            || hold_control.keys.pressed(KeyCode::ControlRight));
    let dragging_openable = hold_control
        .openable_drag
        .as_deref()
        .is_some_and(|interaction| interaction.suppress_mouse_look);
    let mut moved = false;
    for event in motion.read() {
        if !locked || rotating_held_object || dragging_openable {
            continue;
        }
        if driving.vehicle.is_some() {
            if vehicle_camera.mode == VehicleCameraMode::Free {
                (vehicle_camera.yaw, vehicle_camera.pitch) = apply_look(
                    vehicle_camera.yaw,
                    vehicle_camera.pitch,
                    event.delta.x,
                    event.delta.y,
                );
                moved |= event.delta != Vec2::ZERO;
            }
        } else {
            (look.yaw, look.pitch) = apply_look(look.yaw, look.pitch, event.delta.x, event.delta.y);
        }
    }
    let right_stick = gamepad_input::right_stick(&gamepads);
    let manipulating_with_stick =
        gamepad_input::button_pressed(&gamepads, bevy::input::gamepad::GamepadButton::LeftTrigger2)
            && (hold_control
                .held_object
                .as_ref()
                .is_some_and(|held| held.entity.is_some() && held.gamepad_controlled)
                || dragging_openable);
    if right_stick != Vec2::ZERO
        && !camera_notifications.keyboard_blocked.0
        && !manipulating_with_stick
    {
        if let Some(vehicle) = driving.vehicle {
            if vehicle_camera.mode == VehicleCameraMode::Fixed {
                vehicle_camera.mode = VehicleCameraMode::Free;
                if let Ok((transform, _)) = vehicles.get(vehicle) {
                    vehicle_camera.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
                    vehicle_camera.pitch = VEHICLE_ORBIT_PITCH;
                }
                announce_camera_mode(
                    camera_notifications
                        .configuration
                        .as_deref()
                        .is_none_or(|configuration| {
                            configuration.camera_change_notifications_enabled
                        }),
                    camera_notifications.notifications.as_deref_mut(),
                    "Free Follow",
                );
            }
            (vehicle_camera.yaw, vehicle_camera.pitch) = apply_gamepad_look(
                vehicle_camera.yaw,
                vehicle_camera.pitch,
                right_stick,
                time.delta_secs(),
            );
            moved = true;
        } else {
            (look.yaw, look.pitch) =
                apply_gamepad_look(look.yaw, look.pitch, right_stick, time.delta_secs());
            moved = true;
        }
    }
    if let Some(vehicle) = driving.vehicle {
        if vehicle_camera.mode == VehicleCameraMode::Free && !moved {
            if let Ok((transform, velocity)) = vehicles.get(vehicle) {
                let speed = Vec2::new(velocity.x, velocity.z).length();
                if speed > 0.5 {
                    let heading = transform.rotation.to_euler(EulerRot::YXZ).0;
                    let difference = (heading - vehicle_camera.yaw + PI).rem_euclid(TAU) - PI;
                    vehicle_camera.yaw = (vehicle_camera.yaw
                        + difference * damp_factor(0.8, time.delta_secs()))
                    .rem_euclid(TAU);
                }
            }
        }
    }
}

#[derive(SystemParam)]
struct LookHoldControl<'w> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    held_object: Option<Res<'w, crate::world_interaction::HeldObject>>,
    openable_drag: Option<Res<'w, crate::world_interaction::OpenableInteractionState>>,
}

// Sweep the walker's capsule against props, vehicles, and boundary walls.
// Terrain remains handled by the heightfield sampler.
type TerrainColliderFilter = Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>;

fn sweep_player(
    spatial: &SpatialQuery,
    terrain: &Query<Entity, TerrainColliderFilter>,
    entity: Entity,
    start: Vec3,
    displacement: Vec3,
) -> Vec3 {
    let collider = Collider::capsule(BODY_RADIUS, BODY_LENGTH);
    let filter = SpatialQueryFilter::from_excluded_entities([entity]);
    let mut position = start;
    let mut remaining = displacement;
    for _ in 0..3 {
        let distance = remaining.length();
        let Ok(direction) = Dir3::new(remaining) else {
            break;
        };
        let mut config = ShapeCastConfig::from_max_distance(distance);
        config.ignore_origin_penetration = true;
        let hit = spatial.cast_shape_predicate(
            &collider,
            position,
            Quat::IDENTITY,
            direction,
            &config,
            &filter,
            &|other| terrain.get(other).is_err(),
        );
        let Some(hit) = hit else {
            position += remaining;
            break;
        };
        let travelled = (hit.distance - 0.01).clamp(0.0, distance);
        position += *direction * travelled;
        remaining -= *direction * travelled;
        let into_surface = remaining.dot(hit.normal1);
        if into_surface < 0.0 {
            remaining -= hit.normal1 * into_surface;
        } else {
            break;
        }
    }
    position
}

// Per-frame walker: camera-relative wish -> smoothed velocity -> clamp to
// land -> gravity/jump -> glue to the hills when below them -> face
// travel (third) or the look yaw (first). Frozen while UI captures the keyboard.
#[derive(SystemParam)]
struct PlayerMovementUi<'w> {
    editor: Res<'w, EditorState>,
    inventory: Res<'w, InventoryMenu>,
    radial: Res<'w, RadialMenu>,
    depot_terminal: Option<Res<'w, crate::depots::DepotTerminalMenu>>,
}

#[allow(clippy::too_many_arguments)]
fn move_player(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    input: PlayerInputState,
    terrain: Query<&Terrain>,
    heights: Res<TerrainHeights>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    world_chunks: Option<Res<WorldChunkNeighborhood>>,
    ui: PlayerMovementUi,
    look: Res<LookAngles>,
    driving: Res<Driving>,
    mode: Res<CameraMode>,
    spatial: SpatialQuery,
    terrain_colliders: Query<Entity, TerrainColliderFilter>,
    mut players: Query<
        (
            Entity,
            &mut Transform,
            &mut PlayerHeading,
            &mut PlayerVelocity,
        ),
        With<Player>,
    >,
) {
    // Freeze gameplay input while a text field or another modal UI owns it.
    if ui.editor.open
        || ui.inventory.open
        || ui.radial.open
        || ui
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
        || input.keyboard_blocked.0
        || driving.vehicle.is_some()
    {
        return;
    }
    let world_mode = world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled);
    let half_extent = if world_mode {
        Vec2::splat(f32::MAX)
    } else {
        let Some(land) = terrain.iter().next() else {
            return;
        };
        Vec2::new(land.config.size.x, land.config.size.y) * 0.5 - Vec2::splat(EDGE_MARGIN)
    };
    let ground_height = |x: f32, z: f32| {
        if world_mode {
            world_chunks
                .as_ref()
                .and_then(|chunks| chunks.sample_render_height(x, z))
                .unwrap_or_else(|| heights.as_source().height(x, z))
        } else {
            heights.as_source().height(x, z)
        }
    };
    let dt = time.delta_secs();
    let wish = wish_dir(&keys, gamepad_input::left_stick(&input.gamepads));
    let world_wish = camera_relative_wish(wish, look.yaw);
    let speed = move_speed(&keys);

    for (entity, mut transform, mut heading, mut velocity) in players.iter_mut() {
        if world_mode
            && world_chunks
                .as_ref()
                .and_then(|chunks| {
                    chunks.sample_render_height(transform.translation.x, transform.translation.z)
                })
                .is_none()
        {
            continue;
        }
        let ground_centre =
            ground_height(transform.translation.x, transform.translation.z) + STAND_OFFSET;
        let below = sweep_player(
            &spatial,
            &terrain_colliders,
            entity,
            transform.translation,
            Vec3::NEG_Y * 0.05,
        );
        let grounded = transform.translation.y <= ground_centre + 0.05
            || below.y > transform.translation.y - 0.049;

        // Jump off the ground (Space). Checked before integration so the
        // take-off speed survives this frame's gravity.
        if grounded
            && jump_requested(
                &keys,
                gamepad_input::button_just_pressed(&input.gamepads, GamepadButton::South),
            )
        {
            velocity.0.y = JUMP_SPEED;
            crate::logging::note("player", "Player jumped");
        }

        // Horizontal: chase the wish velocity, gently in the air.
        let target = world_wish * speed;
        let rate = if grounded { GROUND_ACCEL } else { AIR_ACCEL };
        let flat = accelerate(Vec2::new(velocity.0.x, velocity.0.z), target, rate, dt);
        velocity.0.x = flat.x;
        velocity.0.z = flat.y;

        // Integrate, then stay on the land.
        let stepped = Vec3::new(
            transform.translation.x + velocity.0.x * dt,
            transform.translation.y,
            transform.translation.z + velocity.0.z * dt,
        );
        let stepped = sweep_player(
            &spatial,
            &terrain_colliders,
            entity,
            transform.translation,
            stepped - transform.translation,
        );
        let mut bounded = clamp_bounds(stepped, half_extent);
        if world_mode
            && world_chunks
                .as_ref()
                .and_then(|chunks| chunks.sample_render_height(bounded.x, bounded.z))
                .is_none()
        {
            bounded.x = transform.translation.x;
            bounded.z = transform.translation.z;
            velocity.0.x = 0.0;
            velocity.0.z = 0.0;
        }
        transform.translation.x = bounded.x;
        transform.translation.z = bounded.z;

        // Vertical: fall / land (feet never sink — that sampling IS the
        // terrain collision, and rising land steps you up for free).
        let ground_now =
            ground_height(transform.translation.x, transform.translation.z) + STAND_OFFSET;
        let (new_y, new_vy, _) =
            integrate_vertical(transform.translation.y, velocity.0.y, ground_now, dt);
        let start = transform.translation;
        let resolved = sweep_player(
            &spatial,
            &terrain_colliders,
            entity,
            start,
            Vec3::Y * (new_y - start.y),
        );
        transform.translation.y = resolved.y;
        velocity.0.y = if (resolved.y - new_y).abs() > 0.001 {
            0.0
        } else {
            new_vy
        };

        // Face travel in third person; ride the look yaw in first.
        let goal = match *mode {
            CameraMode::First => look.yaw,
            CameraMode::Third if world_wish != Vec2::ZERO => target_heading(world_wish),
            CameraMode::Third => heading.0,
        };
        heading.0 = turn_towards(heading.0, goal, TURN_SPEED * dt);
        transform.rotation = Quat::from_rotation_y(heading.0);
    }
}

fn send_owned_player_state(
    time: Res<Time>,
    players: Query<&Transform, With<Player>>,
    session: Option<Res<MultiplayerSession>>,
    mut send_timer: Local<f32>,
    mut last_error: Local<Option<String>>,
) {
    let Some(session) = session else {
        return;
    };
    if !session.is_client() {
        *send_timer = 0.0;
        *last_error = None;
        return;
    }
    *send_timer += time.delta_secs().max(0.0);
    if *send_timer < crate::multiplayer::PLAYER_STATE_SYNC_INTERVAL_SECONDS {
        return;
    }
    *send_timer = 0.0;

    let Ok(transform) = players.single() else {
        return;
    };
    let state = OwnedPlayerState {
        position: transform.translation.to_array(),
        yaw: transform.rotation.to_euler(EulerRot::YXZ).0,
    };
    match session.send_to_host(crate::multiplayer::PLAYER_STATE_TOPIC, &state) {
        Ok(()) => *last_error = None,
        Err(error) if last_error.as_deref() != Some(&error) => {
            crate::logging::warning(
                "multiplayer",
                &format!("Could not send player state: {error}"),
            );
            *last_error = Some(error);
        }
        Err(_) => {}
    }
}

// Per-frame camera: first-person eyes ride the head exactly (no smoothing
// — FPS views must be tight), third-person booms trail behind the look
// direction with exponential damping. The body hides in first person so
// you never stare at the inside of your own head.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn follow_camera(
    time: Res<Time>,
    players: Query<&Transform, With<Player>>,
    drone_flight: Option<Res<crate::drone::DroneFlightState>>,
    editor: Res<EditorState>,
    mode: Res<CameraMode>,
    look: Res<LookAngles>,
    driving: Res<Driving>,
    vehicle_camera: Res<VehicleCamera>,
    vehicles: Query<
        (&Transform, &VehicleState),
        (With<Vehicle>, Without<Player>, Without<FollowCamera>),
    >,
    mut cameras: Query<&mut Transform, (With<FollowCamera>, Without<Player>)>,
    mut bodies: Query<&mut Visibility, With<Player>>,
) {
    if drone_flight.as_ref().is_some_and(|flight| flight.active) {
        return;
    }
    // Yields to the editor's orbit rig while open.
    if editor.open {
        return;
    }
    if let Some(vehicle) = driving.vehicle {
        for mut visibility in bodies.iter_mut() {
            *visibility = Visibility::Hidden;
        }
        if let Ok((body, state)) = vehicles.get(vehicle) {
            let forward = Quat::from_rotation_y(state.yaw) * Vec3::NEG_Z;
            let (goal, target) = match vehicle_camera.mode {
                VehicleCameraMode::Fixed => (
                    body.translation - forward * 8.0 + Vec3::Y * 4.0,
                    body.translation + forward * 2.0 + Vec3::Y,
                ),
                VehicleCameraMode::Free => {
                    let target = body.translation + Vec3::Y;
                    let direction = look_dir(vehicle_camera.yaw, vehicle_camera.pitch);
                    (target - direction * 8.55, target)
                }
            };
            let weight = damp_factor(5.0, time.delta_secs());
            for mut cam in cameras.iter_mut() {
                cam.translation = cam.translation.lerp(goal, weight);
                let desired =
                    Transform::from_translation(cam.translation).looking_at(target, Vec3::Y);
                cam.rotation = cam.rotation.slerp(desired.rotation, weight);
            }
        }
        return;
    }
    let Some(body) = players.iter().next() else {
        return;
    };
    // Head = feet + eye height (body translation is the capsule centre).
    let head = body.translation + Vec3::Y * (EYE_HEIGHT - STAND_OFFSET);
    let forward = look_dir(look.yaw, look.pitch);

    // Body only reads in third person.
    for mut visibility in bodies.iter_mut() {
        *visibility = match *mode {
            CameraMode::First => Visibility::Hidden,
            CameraMode::Third => Visibility::Visible,
        };
    }

    match *mode {
        CameraMode::First => {
            for mut cam in cameras.iter_mut() {
                cam.translation = head + forward * 0.25;
                cam.rotation = Quat::from_euler(EulerRot::YXZ, look.yaw, look.pitch, 0.0);
            }
        }
        CameraMode::Third => {
            let weight = damp_factor(CAMERA_TIGHTNESS, time.delta_secs());
            let goal = head - forward * THIRD_DIST + Vec3::Y;
            let gaze = head + forward * 4.0;
            for mut cam in cameras.iter_mut() {
                cam.translation = cam.translation.lerp(goal, weight);
                cam.look_at(gaze, Vec3::Y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    #[test]
    fn walking_animation_uses_horizontal_motion_and_ignores_jumping() {
        assert!(player_is_moving(
            Vec3::ZERO,
            Vec3::new(0.1, 0.0, 0.0),
            1.0 / 60.0
        ));
        assert!(!player_is_moving(
            Vec3::ZERO,
            Vec3::new(0.0, 0.2, 0.0),
            1.0 / 60.0
        ));
        assert!(!player_is_moving(
            Vec3::ZERO,
            Vec3::new(0.001, 0.0, 0.0),
            1.0 / 60.0
        ));
    }

    #[test]
    fn walk_animation_plays_40_percent_faster_than_idle() {
        assert_eq!(player_animation_speed(PlayerGait::Idle), 1.0);
        assert_eq!(player_animation_speed(PlayerGait::Walk), 1.4);
    }

    #[test]
    fn world_camera_far_plane_tracks_render_distance() {
        let mut app = App::new();
        app.insert_resource(WorldTerrainSettings {
            enabled: true,
            ..default()
        })
        .insert_resource(crate::configuration::GameConfiguration::default())
        .add_systems(Update, update_world_camera_clip);
        let camera = app
            .world_mut()
            .spawn((FollowCamera, Projection::default()))
            .id();
        app.update();
        let Projection::Perspective(projection) = app.world().get::<Projection>(camera).unwrap()
        else {
            panic!("expected perspective camera");
        };
        assert_eq!(projection.far, 4_500.0);
        app.world_mut()
            .resource_mut::<crate::configuration::GameConfiguration>()
            .render_distance = 4;
        app.update();
        let Projection::Perspective(projection) = app.world().get::<Projection>(camera).unwrap()
        else {
            panic!("expected perspective camera");
        };
        assert_eq!(projection.far, 9_000.0);
        app.world_mut()
            .resource_mut::<crate::configuration::GameConfiguration>()
            .render_distance = 15;
        app.update();
        let Projection::Perspective(projection) = app.world().get::<Projection>(camera).unwrap()
        else {
            panic!("expected perspective camera");
        };
        assert_eq!(projection.far, 25_500.0);
    }

    fn camera_input_app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
                0.1,
            )))
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<EditorState>()
            .init_resource::<Driving>()
            .init_resource::<GameConfiguration>()
            .init_resource::<NotificationCenter>()
            .init_resource::<CameraMode>()
            .init_resource::<VehicleCamera>()
            .init_resource::<UiKeyboardBlocked>()
            .init_resource::<JobBoardMenu>()
            .init_resource::<ShopMenu>()
            .init_resource::<ToolPlacementState>()
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<LookAngles>()
            .init_resource::<RadialMenu>()
            .init_resource::<VehicleMenu>()
            .add_message::<MouseMotion>()
            .add_systems(Update, (toggle_camera_mode, look_player).chain());
        app.world_mut().spawn((
            PrimaryWindow,
            CursorOptions {
                grab_mode: CursorGrabMode::Locked,
                ..default()
            },
        ));
        app
    }

    #[test]
    fn open_configuration_menu_releases_cursor() {
        let mut app = App::new();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<EditorState>()
            .init_resource::<ConfigurationMenu>()
            .init_resource::<InventoryMenu>()
            .init_resource::<RadialMenu>()
            .init_resource::<VehicleMenu>()
            .init_resource::<JobBoardMenu>()
            .init_resource::<ShopMenu>()
            .init_resource::<ToolPlacementState>()
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<bevy_egui::EguiUserTextures>()
            .add_systems(Update, lock_cursor);
        let window = app
            .world_mut()
            .spawn((
                PrimaryWindow,
                CursorOptions {
                    grab_mode: CursorGrabMode::Locked,
                    visible: false,
                    ..default()
                },
            ))
            .id();
        app.world_mut().resource_mut::<ConfigurationMenu>().open = true;

        app.update();

        let cursor = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(cursor.grab_mode, CursorGrabMode::None);
        assert!(cursor.visible);
    }

    #[test]
    fn client_escape_unlocks_cursor_before_closing_the_configuration_menu() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ConfigurationMenu>()
            .add_systems(Update, handle_client_escape);
        let window = app
            .world_mut()
            .spawn((
                PrimaryWindow,
                CursorOptions {
                    grab_mode: CursorGrabMode::Locked,
                    visible: false,
                    ..default()
                },
            ))
            .id();
        app.world_mut().resource_mut::<ConfigurationMenu>().open = true;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);

        app.update();

        let cursor = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(cursor.grab_mode, CursorGrabMode::None);
        assert!(cursor.visible);
        assert!(app.world().resource::<ConfigurationMenu>().open);

        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::Escape);
        }
        app.update();

        assert!(!app.world().resource::<ConfigurationMenu>().open);
    }

    fn press_camera_key(app: &mut App, key: KeyCode) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(key);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
    }

    #[test]
    fn player_save_round_trip_restores_position_motion_and_camera() {
        let mut world = World::new();
        world.insert_resource(LookAngles {
            yaw: 1.2,
            pitch: 0.3,
        });
        world.insert_resource(CameraMode::Third);
        let player = world
            .spawn((
                Player,
                Transform::from_xyz(3.0, 4.0, 5.0),
                PlayerHeading(0.7),
                PlayerVelocity(Vec3::new(1.0, 2.0, 3.0)),
            ))
            .id();
        let saved = save_state(&world).unwrap();

        world.get_mut::<Transform>(player).unwrap().translation = Vec3::ZERO;
        world.get_mut::<PlayerVelocity>(player).unwrap().0 = Vec3::ZERO;
        world.insert_resource(CameraMode::First);
        load_state(&mut world, &saved).unwrap();

        assert_eq!(
            world.get::<Transform>(player).unwrap().translation,
            Vec3::new(3.0, 4.0, 5.0)
        );
        assert_eq!(
            world.get::<PlayerVelocity>(player).unwrap().0,
            Vec3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(*world.resource::<CameraMode>(), CameraMode::Third);
    }

    #[test]
    fn camera_key_switches_only_the_current_context() {
        let mut app = camera_input_app();
        press_camera_key(&mut app, KeyCode::KeyV);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::First);
        app.world_mut().resource_mut::<UiKeyboardBlocked>().0 = true;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::First);
        app.world_mut().resource_mut::<UiKeyboardBlocked>().0 = false;
        app.world_mut().resource_mut::<VehicleMenu>().open = true;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::First);
        app.world_mut().resource_mut::<VehicleMenu>().open = false;
        app.world_mut().resource_mut::<RadialMenu>().open = true;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::First);
        app.world_mut().resource_mut::<RadialMenu>().open = false;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);

        app.world_mut().resource_mut::<EditorState>().open = true;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
        app.world_mut().resource_mut::<EditorState>().open = false;
        app.world_mut().resource_mut::<JobBoardMenu>().open = true;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
        app.world_mut().resource_mut::<JobBoardMenu>().open = false;

        let vehicle = app
            .world_mut()
            .spawn((
                Vehicle,
                Transform::from_rotation(Quat::from_rotation_y(1.0)),
                LinearVelocity::default(),
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(vehicle);
        press_camera_key(&mut app, KeyCode::KeyC);
        let camera = app.world().resource::<VehicleCamera>();
        assert_eq!(camera.mode, VehicleCameraMode::Free);
        assert!((camera.yaw - 1.0).abs() < 1e-5);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(
            app.world().resource::<VehicleCamera>().mode,
            VehicleCameraMode::Fixed
        );
        app.world_mut().resource_mut::<Driving>().vehicle = None;
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
    }

    #[test]
    fn camera_mode_changes_post_configurable_view_notifications() {
        let mut app = camera_input_app();
        press_camera_key(&mut app, KeyCode::KeyC);
        assert!(
            app.world()
                .resource::<NotificationCenter>()
                .contains_message("Camera: Third Person")
        );

        let vehicle = app
            .world_mut()
            .spawn((
                Vehicle,
                Transform::from_rotation(Quat::from_rotation_y(1.0)),
                LinearVelocity::default(),
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(vehicle);
        press_camera_key(&mut app, KeyCode::KeyC);
        assert!(
            app.world()
                .resource::<NotificationCenter>()
                .contains_message("Camera: Free Follow")
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .camera_change_notifications_enabled = false;
        press_camera_key(&mut app, KeyCode::KeyC);
        assert_eq!(
            app.world()
                .resource::<NotificationCenter>()
                .message_count("Camera: Fixed Follow"),
            0
        );
    }

    #[test]
    fn gamepad_camera_toggle_is_vehicle_only() {
        let keys = ButtonInput::default();
        assert!(camera_toggle_requested(&keys, true, true));
        assert!(!camera_toggle_requested(&keys, false, true));
        assert!(!camera_toggle_requested(&keys, false, false));
    }

    #[test]
    fn gamepad_jump_shares_the_keyboard_grounded_jump_path() {
        let keys = ButtonInput::default();
        assert!(jump_requested(&keys, true));
        assert!(!jump_requested(&keys, false));
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::Space);
        assert!(jump_requested(&keys, false));
    }

    #[test]
    fn free_vehicle_look_holds_when_stopped_and_preserves_walking_look() {
        let mut app = camera_input_app();
        let vehicle = app
            .world_mut()
            .spawn((Vehicle, Transform::default(), LinearVelocity::default()))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(vehicle);
        press_camera_key(&mut app, KeyCode::KeyC);
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(-200.0, 100.0),
        });
        app.update();
        let camera = app.world().resource::<VehicleCamera>();
        assert!((camera.yaw - 0.5).abs() < 1e-5);
        assert!((camera.pitch + 0.61).abs() < 1e-5);
        assert_eq!(app.world().resource::<LookAngles>().yaw, 0.0);
        for _ in 0..20 {
            app.update();
        }
        assert!((app.world().resource::<VehicleCamera>().yaw - 0.5).abs() < 1e-5);

        let cursor = app
            .world_mut()
            .query_filtered::<&mut CursorOptions, With<PrimaryWindow>>()
            .single_mut(app.world_mut())
            .unwrap();
        cursor.into_inner().grab_mode = CursorGrabMode::None;
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(100.0, 0.0),
        });
        app.update();
        assert!((app.world().resource::<VehicleCamera>().yaw - 0.5).abs() < 1e-5);

        let cursor = app
            .world_mut()
            .query_filtered::<&mut CursorOptions, With<PrimaryWindow>>()
            .single_mut(app.world_mut())
            .unwrap();
        cursor.into_inner().grab_mode = CursorGrabMode::Locked;
        app.world_mut().resource_mut::<EditorState>().open = true;
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(100.0, 0.0),
        });
        app.update();
        assert!((app.world().resource::<VehicleCamera>().yaw - 0.5).abs() < 1e-5);
    }

    #[test]
    fn ctrl_mouse_motion_rotates_a_held_object_without_turning_the_camera() {
        let mut app = camera_input_app();
        app.insert_resource(crate::world_interaction::HeldObject::default());
        app.world_mut()
            .resource_mut::<crate::world_interaction::HeldObject>()
            .entity = Some(Entity::PLACEHOLDER);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(100.0, 50.0),
        });

        app.update();

        assert_eq!(app.world().resource::<LookAngles>().yaw, 0.0);
        assert_eq!(app.world().resource::<LookAngles>().pitch, 0.0);
    }

    #[test]
    fn free_vehicle_look_recentres_for_both_directions_across_yaw_wrap() {
        for speed in [-5.0, 5.0] {
            let mut app = camera_input_app();
            let vehicle = app
                .world_mut()
                .spawn((
                    Vehicle,
                    Transform::from_rotation(Quat::from_rotation_y(0.1)),
                    LinearVelocity(Vec3::new(0.0, 0.0, speed)),
                ))
                .id();
            app.world_mut().resource_mut::<Driving>().vehicle = Some(vehicle);
            press_camera_key(&mut app, KeyCode::KeyC);
            app.world_mut().resource_mut::<VehicleCamera>().yaw = TAU - 0.1;
            app.world_mut().write_message(MouseMotion {
                delta: Vec2::new(-40.0, 0.0),
            });
            app.update();
            assert!(app.world().resource::<VehicleCamera>().yaw.abs() < 1e-5);
            app.world_mut().resource_mut::<VehicleCamera>().yaw = TAU - 0.1;
            app.update();
            let yaw = app.world().resource::<VehicleCamera>().yaw;
            assert!(yaw > TAU - 0.1 || yaw < 0.1, "wrong direction: {yaw}");
            for _ in 0..100 {
                app.update();
            }
            let yaw = app.world().resource::<VehicleCamera>().yaw;
            let error = (yaw - 0.1 + PI).rem_euclid(TAU) - PI;
            assert!(error.abs() < 0.001, "speed {speed}, yaw {yaw}");
        }
    }

    #[derive(Resource)]
    struct SweepProbe {
        entity: Entity,
        start: Vec3,
        displacement: Vec3,
        result: Vec3,
    }

    fn run_sweep_probe(
        spatial: SpatialQuery,
        terrain: Query<Entity, TerrainColliderFilter>,
        mut probe: ResMut<SweepProbe>,
    ) {
        probe.result = sweep_player(
            &spatial,
            &terrain,
            probe.entity,
            probe.start,
            probe.displacement,
        );
    }

    #[test]
    fn capsule_sweep_stops_at_props_and_vehicles_but_slides_along_them() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
        let player = app
            .world_mut()
            .spawn((
                RigidBody::Kinematic,
                Collider::capsule(BODY_RADIUS, BODY_LENGTH),
                Transform::from_xyz(0.0, 0.9, 0.0),
            ))
            .id();
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(0.2, 4.0, 20.0),
            Transform::from_xyz(2.0, 1.0, 0.0),
        ));
        app.world_mut().spawn((
            Vehicle,
            RigidBody::Dynamic,
            Collider::cuboid(2.0, 2.0, 2.0),
            Transform::from_xyz(-4.0, 2.0, 0.0),
        ));
        app.world_mut().insert_resource(SweepProbe {
            entity: player,
            start: Vec3::new(0.0, 0.9, 0.0),
            displacement: Vec3::new(8.0, 0.0, 3.0),
            result: Vec3::ZERO,
        });
        app.add_systems(Update, run_sweep_probe);
        app.finish();
        app.cleanup();
        for _ in 0..10 {
            app.update();
        }
        let probe = app.world().resource::<SweepProbe>();
        assert!(
            probe.result.x > 1.3 && probe.result.x < 1.51,
            "{:?}",
            probe.result
        );
        assert!(probe.result.z > 2.8, "{:?}", probe.result);
        {
            let mut probe = app.world_mut().resource_mut::<SweepProbe>();
            probe.displacement = Vec3::new(-8.0, 0.0, 0.0);
        }
        app.update();
        let result = app.world().resource::<SweepProbe>().result;
        assert!(result.x < -2.0 && result.x > -2.7, "{result:?}");
    }

    #[test]
    fn walker_movement_stops_at_a_prop_and_editor_freezes_it() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<EditorState>()
        .init_resource::<InventoryMenu>()
        .init_resource::<RadialMenu>()
        .init_resource::<UiKeyboardBlocked>()
        .init_resource::<ShopMenu>()
        .init_resource::<ToolPlacementState>()
        .init_resource::<PlacedToolAdjustment>()
        .init_resource::<LookAngles>()
        .init_resource::<Driving>()
        .init_resource::<CameraMode>()
        .insert_resource(TerrainHeights {
            kind: crate::maps::HeightsKind::Noise(crate::terrain::NoiseHeightSource {
                height_scale: 0.0,
                seed: 1,
                octaves: 1,
            }),
        })
        .add_systems(Update, move_player);
        app.world_mut().spawn(Terrain {
            config: Default::default(),
        });
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(0.2, 4.0, 20.0),
            Transform::from_xyz(2.0, 1.0, 0.0),
        ));
        let player = app
            .world_mut()
            .spawn((
                Player,
                PlayerHeading(0.0),
                PlayerVelocity::default(),
                RigidBody::Kinematic,
                Collider::capsule(BODY_RADIUS, BODY_LENGTH),
                Transform::from_xyz(0.0, STAND_OFFSET, 0.0),
            ))
            .id();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyD);
        app.finish();
        app.cleanup();
        for _ in 0..120 {
            app.update();
        }
        let before = app.world().get::<Transform>(player).unwrap().translation;
        assert!(before.x > 1.2 && before.x < 1.52, "{before:?}");
        app.world_mut().resource_mut::<EditorState>().open = true;
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(player).unwrap().translation,
            before
        );
        app.world_mut().resource_mut::<EditorState>().open = false;
        app.world_mut().resource_mut::<InventoryMenu>().open = true;
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(player).unwrap().translation,
            before
        );
        app.world_mut().resource_mut::<InventoryMenu>().open = false;
        app.world_mut().resource_mut::<RadialMenu>().open = true;
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(player).unwrap().translation,
            before
        );
        app.world_mut().resource_mut::<RadialMenu>().open = false;
        app.world_mut().resource_mut::<UiKeyboardBlocked>().0 = true;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Space);
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(player).unwrap().translation,
            before
        );
        app.world_mut().resource_mut::<UiKeyboardBlocked>().0 = true;
        app.world_mut()
            .resource_mut::<PlacedToolAdjustment>()
            .active = true;
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(player).unwrap().translation,
            before
        );
    }

    #[test]
    fn player_collider_blocks_a_vehicle_until_disabled() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(Gravity(Vec3::ZERO))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
        let player = app
            .world_mut()
            .spawn((
                Player,
                RigidBody::Kinematic,
                Collider::capsule(BODY_RADIUS, BODY_LENGTH),
                Transform::default(),
            ))
            .id();
        let vehicle = app
            .world_mut()
            .spawn((
                Vehicle,
                RigidBody::Dynamic,
                Collider::cuboid(1.0, 1.0, 1.0),
                LinearVelocity(Vec3::X * 5.0),
                Transform::from_xyz(-3.0, 0.0, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..90 {
            app.update();
        }
        let stopped = app.world().get::<Transform>(vehicle).unwrap().translation.x;
        assert!(stopped < -0.75, "vehicle passed through player: {stopped}");
        app.world_mut().entity_mut(player).insert(ColliderDisabled);
        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::X * 5.0;
        for _ in 0..60 {
            app.update();
        }
        let passed = app.world().get::<Transform>(vehicle).unwrap().translation.x;
        assert!(
            passed > 0.8,
            "vehicle did not pass disabled collider: {passed}"
        );
    }

    // Helper: fresh input state with exactly these keys held.
    fn held(keys: &[KeyCode]) -> ButtonInput<KeyCode> {
        let mut input = ButtonInput::default();
        for key in keys {
            input.press(*key);
        }
        input
    }

    // W is up-screen (-z), D is +x; diagonals come out normalised.
    #[test]
    fn wish_dir_maps_keys() {
        assert_eq!(
            wish_dir(&held(&[KeyCode::KeyW]), Vec2::ZERO),
            Vec2::new(0.0, -1.0)
        );
        assert_eq!(
            wish_dir(&held(&[KeyCode::KeyS]), Vec2::ZERO),
            Vec2::new(0.0, 1.0)
        );
        assert_eq!(
            wish_dir(&held(&[KeyCode::KeyA]), Vec2::ZERO),
            Vec2::new(-1.0, 0.0)
        );
        assert_eq!(
            wish_dir(&held(&[KeyCode::KeyD]), Vec2::ZERO),
            Vec2::new(1.0, 0.0)
        );
        assert_eq!(wish_dir(&held(&[]), Vec2::ZERO), Vec2::ZERO);
        let diag = wish_dir(&held(&[KeyCode::KeyW, KeyCode::KeyD]), Vec2::ZERO);
        assert!((diag.length() - 1.0).abs() < 1e-6, "diag {:?}", diag);
        assert_eq!(
            wish_dir(&held(&[]), Vec2::new(0.0, 1.0)),
            Vec2::new(0.0, -1.0)
        );
        assert_eq!(
            wish_dir(&held(&[]), Vec2::new(1.0, 0.0)),
            Vec2::new(1.0, 0.0)
        );
    }

    // Arrows mirror WASD.
    #[test]
    fn arrows_mirror_wasd() {
        assert_eq!(
            wish_dir(&held(&[KeyCode::ArrowUp]), Vec2::ZERO),
            wish_dir(&held(&[KeyCode::KeyW]), Vec2::ZERO)
        );
        assert_eq!(
            wish_dir(&held(&[KeyCode::ArrowLeft]), Vec2::ZERO),
            wish_dir(&held(&[KeyCode::KeyA]), Vec2::ZERO)
        );
    }

    // Shift sprints, anything else walks.
    #[test]
    fn shift_sprints() {
        assert_eq!(move_speed(&held(&[])), WALK_SPEED);
        assert_eq!(
            move_speed(&held(&[KeyCode::ShiftLeft])),
            WALK_SPEED * SPRINT_MULTIPLIER
        );
        assert_eq!(
            move_speed(&held(&[KeyCode::ShiftRight])),
            WALK_SPEED * SPRINT_MULTIPLIER
        );
    }

    // Camera-relative: with no yaw, screen wish == world wish; turning
    // the look 180 degrees flips forward/back.
    #[test]
    fn relative_wish_follows_yaw() {
        assert_eq!(
            camera_relative_wish(Vec2::new(0.0, -1.0), 0.0),
            Vec2::new(0.0, -1.0)
        );
        let flipped = camera_relative_wish(Vec2::new(0.0, -1.0), PI);
        assert!((flipped - Vec2::new(0.0, 1.0)).length() < 1e-6);
        // Looking right (+90 deg yaw takes -z to ... ): W walks +x... check
        // the general contract instead: output stays unit length.
        let turned = camera_relative_wish(Vec2::new(0.0, -1.0), PI * 0.5);
        assert!((turned.length() - 1.0).abs() < 1e-6);
    }

    // Acceleration eases toward the target (never snaps, never overshoots).
    #[test]
    fn accel_eases_without_overshoot() {
        let start = Vec2::ZERO;
        let target = Vec2::new(6.0, 0.0);
        let one = accelerate(start, target, GROUND_ACCEL, 0.016);
        assert!(one.x > 0.0 && one.x < target.x, "got {:?}", one);
        let stopped = accelerate(Vec2::new(6.0, 0.0), Vec2::ZERO, GROUND_ACCEL, 0.016);
        assert!(stopped.x > 0.0 && stopped.x < 6.0, "got {:?}", stopped);
        // Zero dt never moves.
        assert_eq!(accelerate(start, target, GROUND_ACCEL, 0.0), start);
    }

    // Gravity pulls down; the ground catches you exactly (grounded).
    #[test]
    fn vertical_falls_and_lands() {
        let (y, vy, grounded) = integrate_vertical(10.0, 0.0, 5.0, 0.1);
        assert!(!grounded);
        assert!(y < 10.0 && vy < 0.0);
        let (y, vy, grounded) = integrate_vertical(5.1, -5.0, 5.0, 0.5);
        assert!(grounded);
        assert_eq!(y, 5.0);
        assert_eq!(vy, 0.0);
    }

    // Mouse right turns right (yaw drops), mouse up looks up.
    #[test]
    fn look_signs_and_clamps() {
        let (yaw, _) = apply_look(0.0, 0.0, 100.0, 0.0);
        assert!(yaw > PI, "yaw {} should wrap near TAU", yaw);
        let (_, pitch) = apply_look(0.0, 0.0, 0.0, -100.0);
        assert!(pitch > 0.0);
        let (_, pitch) = apply_look(0.0, 0.0, 0.0, -100_000.0);
        assert!((pitch - PITCH_LIMIT).abs() < 1e-6);
    }

    #[test]
    fn gamepad_look_applies_direct_radian_deltas() {
        let (yaw, pitch) = apply_gamepad_look(0.0, 0.0, Vec2::ONE, 0.1);
        assert!((yaw - (TAU - 0.28)).abs() < 1e-5);
        assert!((pitch - 0.28).abs() < 1e-5);
    }

    // Look direction is unit length and level at pitch 0.
    #[test]
    fn look_dir_is_unit_and_level() {
        let d = look_dir(0.0, 0.0);
        assert!((d.length() - 1.0).abs() < 1e-6);
        assert_eq!(d, Vec3::new(0.0, 0.0, -1.0));
    }

    // Bounds clamp each axis independently.
    #[test]
    fn bounds_clamp_per_axis() {
        let clamped = clamp_bounds(Vec3::new(99.0, 5.0, -99.0), Vec2::new(10.0, 10.0));
        assert_eq!(clamped, Vec3::new(10.0, 5.0, -10.0));
    }

    // Facing pins: W faces away (-z, yaw 0), S faces the camera (yaw PI).
    #[test]
    fn headings_face_travel() {
        assert!((target_heading(Vec2::new(0.0, -1.0))).abs() < 1e-6);
        assert!((target_heading(Vec2::new(0.0, 1.0)).abs() - PI) < 1e-6);
        assert!((target_heading(Vec2::new(1.0, 0.0)) + PI * 0.5).abs() < 1e-6);
        assert!((target_heading(Vec2::new(-1.0, 0.0)) - PI * 0.5).abs() < 1e-6);
    }

    // Turning takes the short way around the wrap (3.1 -> -3.1 is a tiny
    // nudge, not a full spin).
    #[test]
    fn turning_takes_short_way() {
        let turned = turn_towards(3.1, -3.1, 10.0);
        let wrapped = turned.rem_euclid(TAU);
        let target = (-3.1f32).rem_euclid(TAU);
        assert!((wrapped - target).abs() < 1e-4, "got {}", turned);
    }

    // Turning respects the per-frame step budget.
    #[test]
    fn turning_respects_step_budget() {
        assert_eq!(turn_towards(0.0, PI, 0.1), 0.1);
        assert_eq!(turn_towards(0.0, -0.5, 0.1), -0.1);
    }

    // Smoothing weight is always a valid lerp factor.
    #[test]
    fn damp_factor_stays_unit() {
        for dt in [0.0, 0.008, 0.016, 0.05, 1.0] {
            let w = damp_factor(CAMERA_TIGHTNESS, dt);
            assert!((0.0..=1.0).contains(&w), "dt {} -> {}", dt, w);
        }
        assert!(damp_factor(5.0, 0.016) > damp_factor(5.0, 0.008));
    }
}
