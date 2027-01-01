//! Generic first-person placement previews for item-defined world models.

use bevy::gltf::GltfAssetLabel;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use uuid::Uuid;

use crate::electrical::{CarBattery, SolarPanel};
use crate::inventory::{
    InventoryMenu, ItemCatalog, ItemRadialActionSelected, PlacedToolAdjustmentSelected,
    PlacedToolPickupSelected, PlayerInventory,
};
use crate::liquids::LiquidContainer;
use crate::maps::TerrainHeights;
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::player::{CameraMode, FollowCamera, Player};
use crate::storage::StorageContainerInventory;
use crate::terrain::HeightSource;
use crate::wires::WireNetwork;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_interaction::NetworkObjectId;
use crate::world_terrain::WorldTerrainSettings;

const FALLBACK_PLACEMENT_DISTANCE: f32 = 3.5;
const MAX_PLACEMENT_RAY_DISTANCE: f32 = 16.0;
const PLACEMENT_RAY_STEP: f32 = 0.25;
const PLACEMENT_ROTATION_STEP_DEGREES: f32 = 15.0;
const AUTOLEVEL_SAMPLE_RADIUS_METERS: f32 = 1.0;
const AUTOLEVEL_GROUND_CLEARANCE_METERS: f32 = 0.02;
pub(crate) const PLACED_TOOL_PICKUP_RANGE: f32 = 3.0;
pub(crate) const STATION_AUTO_AIM_TOLERANCE_METERS: f32 = 1.0;
const HEAD_ANGLE_STEP_DEGREES: f32 = 0.25;
const FRAME_ROTATION_STEP_DEGREES: f32 = 0.25;
const FRAME_ROTATION_SCROLL_STEP_DEGREES: f32 = 5.0;
const HEAD_ANGLE_SCROLL_STEP_DEGREES: f32 = 1.0;
const PRISM_POLE_HEIGHT_SCROLL_STEP_METERS: f32 = 0.05;
const FULL_ROTATION_DEGREES: f32 = 360.0;

#[derive(Resource, Default)]
pub(crate) struct ToolPlacementState {
    pub(crate) active: bool,
    pub(crate) allow_player_movement: bool,
    repeat_placement: bool,
    placement_autolevel: bool,
    model_path: Option<String>,
    item_id: Option<i32>,
    player: Option<Entity>,
    active_slot: Option<usize>,
    preview_entity: Option<Entity>,
    preview_position: Option<Vec3>,
    rotation_offset_degrees: f32,
    preview_rotation_degrees: Option<f32>,
    previous_camera_mode: Option<CameraMode>,
}

impl ToolPlacementState {
    pub(crate) fn blocks_player_movement(&self) -> bool {
        self.active && !self.allow_player_movement
    }
}

struct TotalStationAdjustmentState {
    prop: Entity,
    frame: Entity,
    head: Entity,
    frame_base_transform: Transform,
    head_base_transform: Transform,
    pivot: Vec3,
    rotation_degrees: f32,
    angle_degrees: f32,
    max_tilt_degrees: f32,
}

struct PrismPoleHeightAdjustmentState {
    prop: Entity,
    base_transform: Transform,
    starting_height_meters: f32,
    height_meters: f32,
    min_height_meters: f32,
    max_height_meters: f32,
    step_meters: f32,
    rotation_degrees: f32,
    action_label: String,
}

enum PlacedToolAdjustmentMode {
    TotalStation(TotalStationAdjustmentState),
    PrismPoleHeight(PrismPoleHeightAdjustmentState),
}

#[derive(Resource, Default)]
pub(crate) struct PlacedToolAdjustment {
    pub(crate) active: bool,
    mode: Option<PlacedToolAdjustmentMode>,
}

#[derive(Resource, Default)]
pub(crate) struct StationAimTarget {
    pub(crate) station: Option<Entity>,
    pub(crate) position: Option<Vec3>,
}

#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub(crate) struct TotalStationAnglesSet {
    pub(crate) station: Entity,
    pub(crate) rotation_degrees: f32,
    pub(crate) tilt_degrees: f32,
}

impl PlacedToolAdjustment {
    pub(crate) fn finish(&mut self) {
        self.active = false;
        self.mode = None;
    }

    pub(crate) fn station_angles(&self, station: Entity) -> Option<(f32, f32, f32)> {
        let Some(PlacedToolAdjustmentMode::TotalStation(state)) = self.mode.as_ref() else {
            return None;
        };
        (state.prop == station).then_some((
            state.rotation_degrees,
            state.angle_degrees,
            state.max_tilt_degrees,
        ))
    }
}

/// Finish the active adjustment and confirm successful Total Station tuning.
pub(crate) fn finish_adjustment_with_notification(
    adjustment: &mut PlacedToolAdjustment,
    notifications: Option<&mut NotificationCenter>,
) {
    let completed_total_station = matches!(
        adjustment.mode.as_ref(),
        Some(PlacedToolAdjustmentMode::TotalStation(_))
    );
    adjustment.finish();
    if completed_total_station {
        if let Some(notifications) = notifications {
            notifications.notify_with_level(
                NotificationLevel::Success,
                "Total Station adjustment complete.",
            );
        }
    }
}

#[derive(Component)]
struct PlacementPreview;

#[derive(Component)]
pub(crate) struct PlacedToolProp {
    pub(crate) item_id: i32,
    pub(crate) owner: Entity,
    pub(crate) rotation_degrees: f32,
    pub(crate) head_angle_degrees: f32,
}

#[derive(Component)]
struct NewlyPlacedToolProp;

#[derive(Component)]
struct PreviewMaterial(Handle<StandardMaterial>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToolPlacementPlugin;

impl Plugin for ToolPlacementPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ToolPlacementState>()
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<StationAimTarget>()
            .add_message::<TotalStationAnglesSet>()
            .add_systems(
                Update,
                (
                    begin_item_placement,
                    begin_total_station_head_adjustment,
                    begin_prism_pole_height_adjustment,
                    update_total_station_head_adjustment,
                    set_total_station_angles,
                    update_prism_pole_height_adjustment,
                    pick_up_placed_tool,
                    update_preview_transform,
                    apply_preview_materials,
                    confirm_placement,
                    restore_placed_materials,
                )
                    .chain(),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (
                    placement_controls,
                    total_station_head_adjustment_ui,
                    prism_pole_height_adjustment_ui,
                )
                    .chain(),
            );
    }
}

fn begin_item_placement(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    catalog: Option<Res<ItemCatalog>>,
    players: Query<&PlayerInventory, With<Player>>,
    mut actions: MessageReader<ItemRadialActionSelected>,
    mut state: ResMut<ToolPlacementState>,
    mut camera_mode: ResMut<CameraMode>,
) {
    if state.active {
        return;
    }
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for action in actions.read() {
        if action.action_id != "place" {
            continue;
        }
        let Ok(inventory) = players.get(action.player) else {
            continue;
        };
        let slot_has_item = inventory
            .active_slots()
            .get(action.active_slot)
            .and_then(Option::as_ref)
            .is_some_and(|stack| stack.item_id == action.item_id && stack.quantity > 0);
        let Some(item) = catalog.get(action.item_id).filter(|_| slot_has_item) else {
            continue;
        };
        let Some(model_path) = item.placement_model.as_deref() else {
            continue;
        };

        state.active = true;
        state.allow_player_movement = item.placement_allow_movement;
        state.repeat_placement = item.placement_repeat;
        state.placement_autolevel = item.placement_autolevel;
        state.model_path = Some(model_path.to_string());
        state.item_id = Some(action.item_id);
        state.player = Some(action.player);
        state.active_slot = Some(action.active_slot);
        state.preview_position = None;
        state.rotation_offset_degrees = 0.0;
        state.preview_rotation_degrees = None;
        state.previous_camera_mode = Some(*camera_mode);
        *camera_mode = CameraMode::First;
        state.preview_entity = Some(
            commands
                .spawn((
                    WorldAssetRoot(
                        asset_server
                            .load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string())),
                    ),
                    Transform::default(),
                    PlacementPreview,
                ))
                .id(),
        );
        crate::logging::note(
            "tool_placement",
            &format!("Placement preview started for item {}", action.item_id),
        );
        break;
    }
}

/// Read the terrain surface used by both model placement and wire rendering.
pub(crate) fn terrain_height(
    heights: &TerrainHeights,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
    x: f32,
    z: f32,
) -> Option<f32> {
    if settings.is_some_and(|settings| settings.enabled) {
        chunks?.sample_render_height(x, z)
    } else {
        Some(heights.height(x, z))
    }
}

/// Find the camera's ground aim point, falling back a short distance ahead.
pub(crate) fn find_placement_point(
    camera: &Transform,
    heights: &TerrainHeights,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
) -> Option<Vec3> {
    let direction = camera.forward().as_vec3();
    let mut previous: Option<(f32, f32)> = None;
    let ray_steps = (MAX_PLACEMENT_RAY_DISTANCE / PLACEMENT_RAY_STEP) as usize;
    for step in 1..=ray_steps {
        let distance = step as f32 * PLACEMENT_RAY_STEP;
        let point = camera.translation + direction * distance;
        let Some(ground) = terrain_height(heights, chunks, settings, point.x, point.z) else {
            previous = None;
            continue;
        };
        let clearance = point.y - ground;
        if let Some((previous_distance, previous_clearance)) = previous {
            if previous_clearance >= 0.0 && clearance <= 0.0 {
                let fraction = previous_clearance / (previous_clearance - clearance);
                let hit_distance = previous_distance + (distance - previous_distance) * fraction;
                let hit = camera.translation + direction * hit_distance;
                let ground = terrain_height(heights, chunks, settings, hit.x, hit.z)?;
                return Some(Vec3::new(hit.x, ground, hit.z));
            }
        }
        previous = Some((distance, clearance));
    }

    let horizontal = Vec2::new(direction.x, direction.z).normalize_or_zero();
    let horizontal = if horizontal.length_squared() > 0.0 {
        horizontal
    } else {
        Vec2::NEG_Y
    };
    let x = camera.translation.x + horizontal.x * FALLBACK_PLACEMENT_DISTANCE;
    let z = camera.translation.z + horizontal.y * FALLBACK_PLACEMENT_DISTANCE;
    let ground = terrain_height(heights, chunks, settings, x, z)?;
    Some(Vec3::new(x, ground, z))
}

fn update_preview_transform(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<ToolPlacementState>,
    cameras: Query<&Transform, With<FollowCamera>>,
    heights: Option<Res<TerrainHeights>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
    mut previews: Query<&mut Transform, (With<PlacementPreview>, Without<FollowCamera>)>,
) {
    if !state.active {
        return;
    }
    let Some(entity) = state.preview_entity else {
        state.preview_position = None;
        state.preview_rotation_degrees = None;
        return;
    };
    state.rotation_offset_degrees = next_placement_rotation(state.rotation_offset_degrees, &keys);
    let (Ok(camera), Some(heights), Ok(mut preview)) =
        (cameras.single(), heights, previews.get_mut(entity))
    else {
        state.preview_position = None;
        state.preview_rotation_degrees = None;
        return;
    };
    let point = find_placement_point(camera, &heights, chunks.as_deref(), settings.as_deref());
    state.preview_position = point;
    if let Some(point) = point {
        let yaw =
            camera.rotation.to_euler(EulerRot::YXZ).0 + state.rotation_offset_degrees.to_radians();
        let rotation_degrees = yaw.to_degrees().rem_euclid(FULL_ROTATION_DEGREES);
        state.preview_rotation_degrees = Some(rotation_degrees);
        let yaw = rotation_degrees.to_radians();
        if state.placement_autolevel {
            if let Some((translation, rotation)) =
                autolevel_placement_transform(point, yaw, |x, z| {
                    terrain_height(&heights, chunks.as_deref(), settings.as_deref(), x, z)
                })
            {
                preview.translation = translation;
                preview.rotation = rotation;
            } else {
                preview.translation = point;
                preview.rotation = Quat::from_rotation_y(yaw);
            }
        } else {
            preview.translation = point;
            preview.rotation = Quat::from_rotation_y(yaw);
        }
    } else {
        state.preview_rotation_degrees = None;
    }
}

fn autolevel_placement_transform<F>(
    point: Vec3,
    yaw: f32,
    mut sample_height: F,
) -> Option<(Vec3, Quat)>
where
    F: FnMut(f32, f32) -> Option<f32>,
{
    let radius = AUTOLEVEL_SAMPLE_RADIUS_METERS;
    let left = sample_height(point.x - radius, point.z)?;
    let right = sample_height(point.x + radius, point.z)?;
    let near = sample_height(point.x, point.z - radius)?;
    let far = sample_height(point.x, point.z + radius)?;
    if [left, right, near, far]
        .iter()
        .any(|height| !height.is_finite())
    {
        return None;
    }

    let normal = Vec3::new(left - right, 2.0 * radius, near - far).normalize();
    let rotation = Quat::from_rotation_arc(Vec3::Y, normal) * Quat::from_rotation_y(yaw);
    let mut clearance = 0.0_f32;
    for step in 0..8 {
        let angle = step as f32 * std::f32::consts::TAU / 8.0;
        let local_offset = Vec3::new(angle.cos() * radius, 0.0, angle.sin() * radius);
        let rotated_offset = rotation * local_offset;
        let ground = sample_height(point.x + rotated_offset.x, point.z + rotated_offset.z)?;
        if !ground.is_finite() {
            return None;
        }
        clearance = clearance.max(ground - point.y - rotated_offset.y);
    }

    Some((
        point + Vec3::Y * (clearance + AUTOLEVEL_GROUND_CLEARANCE_METERS),
        rotation,
    ))
}

fn next_placement_rotation(current: f32, keys: &ButtonInput<KeyCode>) -> f32 {
    let delta = if keys.just_pressed(KeyCode::KeyQ) {
        -PLACEMENT_ROTATION_STEP_DEGREES
    } else if keys.just_pressed(KeyCode::KeyE) {
        PLACEMENT_ROTATION_STEP_DEGREES
    } else {
        0.0
    };
    next_frame_rotation(current, delta)
}

fn apply_preview_materials(
    mut commands: Commands,
    roots: Query<&Children, With<PlacementPreview>>,
    children: Query<&Children>,
    mut meshes: Query<(Entity, &mut MeshMaterial3d<StandardMaterial>), Without<PreviewMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for root_children in &roots {
        let mut pending = root_children.iter().collect::<Vec<_>>();
        while let Some(entity) = pending.pop() {
            if let Ok((entity, mut material_handle)) = meshes.get_mut(entity) {
                let original_handle = material_handle.0.clone();
                if let Some(mut ghost_material) = materials.get(&original_handle).cloned() {
                    ghost_material.base_color = Color::srgba(0.12, 0.78, 1.0, 0.32);
                    ghost_material.alpha_mode = AlphaMode::Blend;
                    ghost_material.emissive = LinearRgba::new(0.12, 0.78, 1.0, 1.0);
                    ghost_material.unlit = true;
                    material_handle.0 = materials.add(ghost_material);
                    commands
                        .entity(entity)
                        .insert(PreviewMaterial(original_handle));
                }
            }
            if let Ok(descendants) = children.get(entity) {
                pending.extend(descendants.iter());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn confirm_placement(
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    catalog: Option<Res<ItemCatalog>>,
    mut players: Query<&mut PlayerInventory, With<Player>>,
    mut state: ResMut<ToolPlacementState>,
    mut camera_mode: ResMut<CameraMode>,
) {
    if !state.active {
        return;
    }
    if state.repeat_placement
        && (keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter))
    {
        cancel_tool_placement(&mut commands, &mut state, &mut camera_mode);
        return;
    }
    if !buttons.just_pressed(MouseButton::Right) || state.preview_position.is_none() {
        return;
    }
    let Some(rotation_degrees) = state.preview_rotation_degrees else {
        return;
    };
    let (Some(player), Some(active_slot), Some(item_id)) =
        (state.player, state.active_slot, state.item_id)
    else {
        return;
    };
    let Some(preview_entity) = state.preview_entity else {
        return;
    };
    let Ok(mut inventory) = players.get_mut(player) else {
        crate::logging::warning(
            "tool_placement",
            "Could not find the player inventory to place the tool.",
        );
        return;
    };
    if let Err(error) = inventory.place_from_active(active_slot, item_id) {
        crate::logging::warning(
            "tool_placement",
            &format!("Could not place item {item_id}: {error}"),
        );
        return;
    }
    let mut placed_entity = commands.entity(preview_entity);
    placed_entity.remove::<PlacementPreview>().insert((
        PlacedToolProp {
            item_id,
            owner: player,
            rotation_degrees,
            head_angle_degrees: 0.0,
        },
        NetworkObjectId(Uuid::new_v4()),
        NewlyPlacedToolProp,
    ));
    if let Some(capacity_ah) = catalog
        .as_deref()
        .and_then(|catalog| catalog.get(item_id))
        .and_then(|item| item.battery_capacity_ah)
    {
        match CarBattery::new(capacity_ah) {
            Ok(battery) => {
                placed_entity.insert(battery);
            }
            Err(error) => {
                crate::logging::error(
                    "tool_placement",
                    &format!("Could not initialize battery item {item_id}: {error}"),
                );
            }
        }
    }
    if let Some(output_ah_per_game_hour) = catalog
        .as_deref()
        .and_then(|catalog| catalog.get(item_id))
        .and_then(|item| item.solar_output_ah_per_game_hour)
    {
        match SolarPanel::new(output_ah_per_game_hour) {
            Ok(panel) => {
                placed_entity.insert(panel);
            }
            Err(error) => {
                crate::logging::error(
                    "tool_placement",
                    &format!("Could not initialize solar-panel item {item_id}: {error}"),
                );
            }
        }
    }
    crate::logging::note("tool_placement", "Placed a static tool model");
    let remaining_stack = inventory
        .active_slots()
        .get(active_slot)
        .and_then(Option::as_ref)
        .is_some_and(|stack| stack.item_id == item_id && stack.quantity > 0);
    // Keep a fresh hologram alive while the active slot still holds more items.
    if state.repeat_placement && remaining_stack {
        let Some(model_path) = state.model_path.as_deref() else {
            crate::logging::warning(
                "tool_placement",
                "Repeated placement has no model path; ending placement mode.",
            );
            cancel_tool_placement(&mut commands, &mut state, &mut camera_mode);
            return;
        };
        state.preview_entity = Some(
            commands
                .spawn((
                    WorldAssetRoot(
                        asset_server
                            .load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string())),
                    ),
                    Transform::default(),
                    PlacementPreview,
                ))
                .id(),
        );
        state.preview_position = None;
        state.preview_rotation_degrees = None;
        crate::logging::note(
            "tool_placement",
            &format!("Placement preview continued for item {item_id}"),
        );
        return;
    }
    if state.allow_player_movement {
        if let Some(previous_camera_mode) = state.previous_camera_mode.take() {
            *camera_mode = previous_camera_mode;
        }
    }
    state.active = false;
    state.allow_player_movement = false;
    state.repeat_placement = false;
    state.placement_autolevel = false;
    state.model_path = None;
    state.item_id = None;
    state.player = None;
    state.active_slot = None;
    state.preview_entity = None;
    state.preview_position = None;
    state.rotation_offset_degrees = 0.0;
    state.preview_rotation_degrees = None;
    state.previous_camera_mode = None;
}

#[allow(clippy::too_many_arguments)]
fn begin_total_station_head_adjustment(
    catalog: Option<Res<ItemCatalog>>,
    mut actions: MessageReader<PlacedToolAdjustmentSelected>,
    players: Query<&Transform, With<Player>>,
    placed_tools: Query<(&Transform, &PlacedToolProp)>,
    root_children: Query<&Children>,
    nodes: Query<(Option<&Name>, Option<&Children>, Option<&Transform>)>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
    mut inventory_menu: ResMut<InventoryMenu>,
) {
    if adjustment.active {
        return;
    }
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for action in actions.read() {
        let Ok(player_transform) = players.get(action.player) else {
            continue;
        };
        let Ok((prop_transform, prop)) = placed_tools.get(action.target_entity) else {
            continue;
        };
        if prop.owner != action.player
            || prop.item_id != action.item_id
            || player_transform
                .translation
                .distance_squared(prop_transform.translation)
                > PLACED_TOOL_PICKUP_RANGE.powi(2)
        {
            continue;
        }
        let Some(item) = catalog.get(action.item_id) else {
            continue;
        };
        let (Some(head_node_name), Some(frame_node_name), Some(max_tilt_degrees)) = (
            item.placement_adjustable_node.as_deref(),
            item.placement_rotating_node.as_deref(),
            item.placement_max_tilt_degrees,
        ) else {
            continue;
        };
        let Some((frame, frame_transform)) = find_named_node(
            action.target_entity,
            frame_node_name,
            &root_children,
            &nodes,
        ) else {
            inventory_menu.status = Some(format!(
                "Could not find the rotating frame of {}.",
                item.name
            ));
            crate::logging::warning(
                "tool_placement",
                &format!(
                    "Could not find node {frame_node_name:?} on placed item {}",
                    action.item_id
                ),
            );
            continue;
        };
        let Some((head, head_transform)) =
            find_named_node(action.target_entity, head_node_name, &root_children, &nodes)
        else {
            inventory_menu.status = Some(format!(
                "Could not find the adjustable part of {}.",
                item.name
            ));
            crate::logging::warning(
                "tool_placement",
                &format!(
                    "Could not find node {head_node_name:?} on placed item {}",
                    action.item_id
                ),
            );
            continue;
        };
        if frame == head {
            crate::logging::warning(
                "tool_placement",
                &format!(
                    "Rotating and adjustable nodes must be distinct for item {}",
                    action.item_id
                ),
            );
            continue;
        }
        let rotation_degrees = prop.rotation_degrees.rem_euclid(FULL_ROTATION_DEGREES);
        let angle_degrees = prop
            .head_angle_degrees
            .clamp(-max_tilt_degrees, max_tilt_degrees);
        let frame_rotation = Quat::from_rotation_y(rotation_degrees.to_radians());
        let head_tilt = Quat::from_rotation_x(angle_degrees.to_radians());
        let pivot = frame_transform.translation;
        let mut frame_base_transform = frame_transform;
        frame_base_transform.rotation = frame_rotation.inverse() * frame_base_transform.rotation;
        let mut head_base_transform = head_transform;
        head_base_transform.translation =
            pivot + frame_rotation.inverse() * (head_base_transform.translation - pivot);
        head_base_transform.rotation =
            frame_rotation.inverse() * head_base_transform.rotation * head_tilt.inverse();
        adjustment.active = true;
        adjustment.mode = Some(PlacedToolAdjustmentMode::TotalStation(
            TotalStationAdjustmentState {
                prop: action.target_entity,
                frame,
                head,
                frame_base_transform,
                head_base_transform,
                pivot,
                rotation_degrees,
                angle_degrees,
                max_tilt_degrees,
            },
        ));
        break;
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_prism_pole_height_adjustment(
    catalog: Option<Res<ItemCatalog>>,
    mut actions: MessageReader<PlacedToolAdjustmentSelected>,
    players: Query<&Transform, With<Player>>,
    placed_tools: Query<(&Transform, &PlacedToolProp)>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
) {
    if adjustment.active {
        return;
    }
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for action in actions.read() {
        let Ok(player_transform) = players.get(action.player) else {
            continue;
        };
        let Ok((prop_transform, prop)) = placed_tools.get(action.target_entity) else {
            continue;
        };
        if prop.owner != action.player
            || prop.item_id != action.item_id
            || player_transform
                .translation
                .distance_squared(prop_transform.translation)
                > PLACED_TOOL_PICKUP_RANGE.powi(2)
        {
            continue;
        }
        let Some(item) = catalog.get(action.item_id) else {
            continue;
        };
        let (
            Some(default_height_meters),
            Some(min_height_meters),
            Some(max_height_meters),
            Some(step_meters),
            Some(action_label),
        ) = (
            item.placement_height_default_meters,
            item.placement_height_min_meters,
            item.placement_height_max_meters,
            item.placement_height_step_meters,
            item.placement_height_action_label.as_deref(),
        )
        else {
            continue;
        };
        let starting_height_meters = default_height_meters * prop_transform.scale.y;
        if !starting_height_meters.is_finite() || starting_height_meters <= 0.0 {
            crate::logging::warning(
                "tool_placement",
                &format!("Invalid placed height for item {}", action.item_id),
            );
            continue;
        }
        let rotation_degrees = prop.rotation_degrees.rem_euclid(FULL_ROTATION_DEGREES);
        let mut base_transform = *prop_transform;
        base_transform.rotation =
            Quat::from_rotation_y(-rotation_degrees.to_radians()) * base_transform.rotation;
        adjustment.active = true;
        adjustment.mode = Some(PlacedToolAdjustmentMode::PrismPoleHeight(
            PrismPoleHeightAdjustmentState {
                prop: action.target_entity,
                base_transform,
                starting_height_meters,
                height_meters: starting_height_meters.clamp(min_height_meters, max_height_meters),
                min_height_meters,
                max_height_meters,
                step_meters,
                rotation_degrees,
                action_label: action_label.to_string(),
            },
        ));
        break;
    }
}

fn find_named_node(
    root: Entity,
    node_name: &str,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&Transform>)>,
) -> Option<(Entity, Transform)> {
    let mut pending = root_children.get(root).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, children, transform)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == node_name) {
            return Some((entity, *transform?));
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    None
}

fn next_head_angle(current: f32, delta: f32, max_tilt_degrees: f32) -> f32 {
    (current + delta).clamp(-max_tilt_degrees, max_tilt_degrees)
}

fn next_frame_rotation(current: f32, delta: f32) -> f32 {
    (current + delta).rem_euclid(FULL_ROTATION_DEGREES)
}

fn next_height_meters(current: f32, delta: f32, min: f32, max: f32, step: f32) -> f32 {
    let next = (current + delta).clamp(min, max);
    let boundary_tolerance = (step * 0.001).min(0.0001);
    if next - min <= boundary_tolerance {
        min
    } else if max - next <= boundary_tolerance {
        max
    } else {
        next
    }
}

fn scroll_steps(event: &MouseWheel) -> f32 {
    let steps = match event.unit {
        MouseScrollUnit::Line => event.y,
        MouseScrollUnit::Pixel => event.y / 100.0,
    };
    if steps.is_finite() { steps } else { 0.0 }
}

#[allow(clippy::too_many_arguments)]
fn update_total_station_head_adjustment(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    aim_target: Option<Res<StationAimTarget>>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
    mut notifications: Option<ResMut<NotificationCenter>>,
    global_transforms: Query<&GlobalTransform>,
    mut transforms: Query<&mut Transform>,
    mut props: Query<&mut PlacedToolProp>,
) {
    if !adjustment.active
        || !matches!(
            adjustment.mode.as_ref(),
            Some(PlacedToolAdjustmentMode::TotalStation(_))
        )
    {
        for _ in wheel.read() {}
        return;
    }
    let wheel_steps = wheel.read().map(scroll_steps).sum::<f32>();
    let aimed_at_adjusted_station = aim_target
        .as_deref()
        .and_then(|target| target.station)
        .and_then(|station| adjustment.station_angles(station))
        .is_some();
    if (keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter))
        && !aimed_at_adjusted_station
    {
        finish_adjustment_with_notification(&mut adjustment, notifications.as_deref_mut());
        return;
    }
    let Some(PlacedToolAdjustmentMode::TotalStation(mut state)) = adjustment.mode.take() else {
        return;
    };
    let Ok([mut frame, mut head]) = transforms.get_many_mut([state.frame, state.head]) else {
        adjustment.finish();
        return;
    };
    let Ok(mut prop) = props.get_mut(state.prop) else {
        adjustment.finish();
        return;
    };

    let mut tilt_delta = if keys.just_pressed(KeyCode::ArrowUp) {
        HEAD_ANGLE_STEP_DEGREES
    } else if keys.just_pressed(KeyCode::ArrowDown) {
        -HEAD_ANGLE_STEP_DEGREES
    } else {
        0.0
    };
    let mut rotation_delta = if keys.just_pressed(KeyCode::ArrowRight) {
        FRAME_ROTATION_STEP_DEGREES
    } else if keys.just_pressed(KeyCode::ArrowLeft) {
        -FRAME_ROTATION_STEP_DEGREES
    } else {
        0.0
    };
    if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
        tilt_delta += wheel_steps * HEAD_ANGLE_SCROLL_STEP_DEGREES;
    } else {
        rotation_delta += wheel_steps * FRAME_ROTATION_SCROLL_STEP_DEGREES;
    }

    let mut changed = tilt_delta != 0.0 || rotation_delta != 0.0;
    if changed {
        state.angle_degrees =
            next_head_angle(state.angle_degrees, tilt_delta, state.max_tilt_degrees);
        state.rotation_degrees = next_frame_rotation(state.rotation_degrees, rotation_delta);
    } else if let Some(aim_target) = aim_target
        .as_deref()
        .filter(|target| target.station == Some(state.prop))
    {
        if let (Some(target), Ok(sensor)) = (aim_target.position, global_transforms.get(state.head))
        {
            let forward = -sensor.forward().as_vec3().normalize_or_zero();
            let toward = target - sensor.translation();
            let along = toward.dot(forward);
            let miss = (toward - forward * along).length();
            if along > 0.0 && along <= 500.0 && miss <= STATION_AUTO_AIM_TOLERANCE_METERS {
                if let Some((rotation_delta, tilt_delta)) = station_aim_deltas(forward, toward) {
                    state.rotation_degrees =
                        next_frame_rotation(state.rotation_degrees, rotation_delta);
                    state.angle_degrees =
                        next_head_angle(state.angle_degrees, tilt_delta, state.max_tilt_degrees);
                    changed = true;
                }
            }
        }
    }

    if changed {
        apply_total_station_pose(&state, &mut frame, &mut head, &mut prop);
    }
    adjustment.mode = Some(PlacedToolAdjustmentMode::TotalStation(state));
}

fn station_aim_deltas(forward: Vec3, toward: Vec3) -> Option<(f32, f32)> {
    let forward = forward.normalize_or_zero();
    let toward = toward.normalize_or_zero();
    if forward == Vec3::ZERO || toward == Vec3::ZERO {
        return None;
    }
    let heading = |direction: Vec3| (-direction.x).atan2(-direction.z).to_degrees();
    let pitch = |direction: Vec3| {
        direction
            .y
            .atan2(Vec2::new(direction.x, direction.z).length())
            .to_degrees()
    };
    let heading_delta =
        (heading(toward) - heading(forward) + 180.0).rem_euclid(FULL_ROTATION_DEGREES) - 180.0;
    Some((heading_delta, pitch(toward) - pitch(forward)))
}

fn apply_total_station_pose(
    state: &TotalStationAdjustmentState,
    frame: &mut Transform,
    head: &mut Transform,
    prop: &mut PlacedToolProp,
) {
    let frame_rotation = Quat::from_rotation_y(state.rotation_degrees.to_radians());
    *frame = state.frame_base_transform;
    frame.rotation = frame_rotation * state.frame_base_transform.rotation;
    *head = state.head_base_transform;
    head.translation =
        state.pivot + frame_rotation * (state.head_base_transform.translation - state.pivot);
    head.rotation = frame_rotation
        * state.head_base_transform.rotation
        * Quat::from_rotation_x(state.angle_degrees.to_radians());
    prop.rotation_degrees = state.rotation_degrees;
    prop.head_angle_degrees = state.angle_degrees;
}

fn set_total_station_angles(
    mut requests: MessageReader<TotalStationAnglesSet>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
    mut transforms: Query<&mut Transform>,
    mut props: Query<&mut PlacedToolProp>,
) {
    for request in requests.read() {
        if !request.rotation_degrees.is_finite() || !request.tilt_degrees.is_finite() {
            continue;
        }
        let Some(mode) = adjustment.mode.take() else {
            continue;
        };
        let mut state = match mode {
            PlacedToolAdjustmentMode::TotalStation(state) => state,
            other => {
                adjustment.mode = Some(other);
                continue;
            }
        };
        if state.prop != request.station {
            adjustment.mode = Some(PlacedToolAdjustmentMode::TotalStation(state));
            continue;
        }
        let Ok([mut frame, mut head]) = transforms.get_many_mut([state.frame, state.head]) else {
            adjustment.finish();
            continue;
        };
        let Ok(mut prop) = props.get_mut(state.prop) else {
            adjustment.finish();
            continue;
        };
        state.rotation_degrees = next_frame_rotation(request.rotation_degrees, 0.0);
        state.angle_degrees = request
            .tilt_degrees
            .clamp(-state.max_tilt_degrees, state.max_tilt_degrees);
        apply_total_station_pose(&state, &mut frame, &mut head, &mut prop);
        adjustment.mode = Some(PlacedToolAdjustmentMode::TotalStation(state));
    }
}

fn update_prism_pole_height_adjustment(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
    mut props: Query<(&mut Transform, &mut PlacedToolProp)>,
) {
    if !adjustment.active
        || !matches!(
            adjustment.mode.as_ref(),
            Some(PlacedToolAdjustmentMode::PrismPoleHeight(_))
        )
    {
        for _ in wheel.read() {}
        return;
    }
    let Some(PlacedToolAdjustmentMode::PrismPoleHeight(mut state)) = adjustment.mode.take() else {
        return;
    };
    let Ok((mut prop_transform, mut prop)) = props.get_mut(state.prop) else {
        adjustment.finish();
        return;
    };

    let mut height_delta = if keys.just_pressed(KeyCode::ArrowUp) {
        state.step_meters
    } else if keys.just_pressed(KeyCode::ArrowDown) {
        -state.step_meters
    } else {
        0.0
    };
    let mut rotation_delta = if keys.just_pressed(KeyCode::ArrowRight) {
        FRAME_ROTATION_STEP_DEGREES
    } else if keys.just_pressed(KeyCode::ArrowLeft) {
        -FRAME_ROTATION_STEP_DEGREES
    } else {
        0.0
    };
    let wheel_steps = wheel.read().map(scroll_steps).sum::<f32>();
    let shift_pressed = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    if shift_pressed {
        rotation_delta += wheel_steps * FRAME_ROTATION_SCROLL_STEP_DEGREES;
    } else {
        height_delta += wheel_steps * PRISM_POLE_HEIGHT_SCROLL_STEP_METERS;
    }

    state.height_meters = next_height_meters(
        state.height_meters,
        height_delta,
        state.min_height_meters,
        state.max_height_meters,
        state.step_meters,
    );
    state.rotation_degrees = next_frame_rotation(state.rotation_degrees, rotation_delta);
    if height_delta != 0.0 {
        // Scale about the placement origin so the pole's buried base stays put.
        prop_transform.scale.y =
            state.base_transform.scale.y * (state.height_meters / state.starting_height_meters);
    }
    if rotation_delta != 0.0 {
        prop_transform.rotation = Quat::from_rotation_y(state.rotation_degrees.to_radians())
            * state.base_transform.rotation;
        prop.rotation_degrees = state.rotation_degrees;
    }

    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        adjustment.finish();
    } else {
        adjustment.mode = Some(PlacedToolAdjustmentMode::PrismPoleHeight(state));
    }
}

type PlacedToolsForPickup<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Transform,
        &'static PlacedToolProp,
        Option<&'static StorageContainerInventory>,
        Option<&'static LiquidContainer>,
        Option<&'static CarBattery>,
        Option<&'static SolarPanel>,
    ),
>;

#[allow(clippy::too_many_arguments)]
fn pick_up_placed_tool(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    mut actions: MessageReader<PlacedToolPickupSelected>,
    mut players: Query<(&Transform, &mut PlayerInventory), With<Player>>,
    placed_tools: PlacedToolsForPickup<'_, '_>,
    wires: Option<Res<WireNetwork>>,
    mut inventory_menu: ResMut<InventoryMenu>,
    mut notifications: Option<ResMut<NotificationCenter>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for action in actions.read() {
        let target = action.target_entity;
        let Ok((player_transform, mut inventory)) = players.get_mut(action.player) else {
            continue;
        };
        let Ok((entity, transform, placed, storage, liquids, battery, solar_panel)) =
            placed_tools.get(target)
        else {
            continue;
        };
        if entity != target
            || placed.owner != action.player
            || placed.item_id != action.item_id
            || player_transform
                .translation
                .distance_squared(transform.translation)
                > PLACED_TOOL_PICKUP_RANGE.powi(2)
        {
            continue;
        }
        if storage.is_some_and(|storage| !storage.is_empty()) {
            let message = "You cannot pick up a storage container with items in it.";
            inventory_menu.status = Some(message.to_string());
            if let Some(notifications) = notifications.as_deref_mut() {
                notifications.notify_with_level(NotificationLevel::Warning, message);
            }
            continue;
        }
        if liquids.is_some_and(|container| !container.is_empty()) {
            let message = "Empty the liquid container before picking it up.";
            inventory_menu.status = Some(message.to_string());
            if let Some(notifications) = notifications.as_deref_mut() {
                notifications.notify_with_level(NotificationLevel::Warning, message);
            }
            continue;
        }
        let electrical_id = battery
            .map(CarBattery::id)
            .or_else(|| solar_panel.map(SolarPanel::id));
        if electrical_id.is_some_and(|equipment_id| {
            wires
                .as_deref()
                .is_some_and(|wires| wires.has_attached_cable(equipment_id))
        }) {
            let message = "Disconnect the cables before picking up this electrical item.";
            inventory_menu.status = Some(message.to_string());
            if let Some(notifications) = notifications.as_deref_mut() {
                notifications.notify_with_level(NotificationLevel::Warning, message);
            }
            continue;
        }
        match inventory.pick_up_placed(catalog, placed.item_id) {
            Ok(()) => {
                commands.entity(target).despawn();
                inventory_menu.status = Some(format!(
                    "Picked up {}.",
                    catalog
                        .get(placed.item_id)
                        .map_or("the placed tool", |item| item.name.as_str())
                ));
                crate::logging::note(
                    "tool_placement",
                    &format!("Picked up placed item {}", placed.item_id),
                );
            }
            Err(error) => {
                inventory_menu.status = Some(format!("Could not pick up the placed tool: {error}"));
                crate::logging::warning(
                    "tool_placement",
                    &format!("Could not pick up placed item {}: {error}", placed.item_id),
                );
            }
        }
    }
}

pub(crate) fn cancel_tool_placement(
    commands: &mut Commands,
    state: &mut ToolPlacementState,
    camera_mode: &mut CameraMode,
) {
    if let Some(entity) = state.preview_entity.take() {
        commands.entity(entity).despawn();
    }
    if let Some(previous_mode) = state.previous_camera_mode.take() {
        *camera_mode = previous_mode;
    }
    state.active = false;
    state.allow_player_movement = false;
    state.repeat_placement = false;
    state.placement_autolevel = false;
    state.model_path = None;
    state.item_id = None;
    state.player = None;
    state.active_slot = None;
    state.preview_position = None;
    state.preview_rotation_degrees = None;
    state.rotation_offset_degrees = 0.0;
}

fn restore_placed_materials(
    mut commands: Commands,
    roots: Query<(Entity, &Children), Added<NewlyPlacedToolProp>>,
    children: Query<&Children>,
    mut meshes: Query<(
        Entity,
        &mut MeshMaterial3d<StandardMaterial>,
        &PreviewMaterial,
    )>,
) {
    for (root, root_children) in &roots {
        let mut pending = root_children.iter().collect::<Vec<_>>();
        while let Some(entity) = pending.pop() {
            if let Ok((entity, mut material_handle, original)) = meshes.get_mut(entity) {
                material_handle.0 = original.0.clone();
                commands.entity(entity).remove::<PreviewMaterial>();
            }
            if let Ok(descendants) = children.get(entity) {
                pending.extend(descendants.iter());
            }
        }
        commands.entity(root).remove::<NewlyPlacedToolProp>();
    }
}

fn placement_controls(
    mut contexts: EguiContexts,
    state: Res<ToolPlacementState>,
    catalog: Option<Res<ItemCatalog>>,
) {
    if !state.active {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let item_name = state
        .item_id
        .and_then(|id| catalog.as_deref()?.get(id))
        .map(|item| item.name.as_str())
        .unwrap_or("Item");
    let hint = if state.allow_player_movement {
        format!(
            "{item_name}  |  WASD to move, mouse to look  |  Q/E rotate 15 deg  |  Right-click to place  |  Enter/Esc to finish"
        )
    } else if state.preview_position.is_some() {
        format!("{item_name}  |  Q/E rotate 15 deg  |  Right-click to place  |  Esc to cancel")
    } else {
        format!("{item_name}  |  Aim toward the ground  |  Q/E rotate 15 deg  |  Esc to cancel")
    };
    egui::Area::new("mtt_game3d_tool_placement_controls".into())
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -28.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(hint);
            });
        });
}

fn total_station_head_adjustment_ui(
    mut contexts: EguiContexts,
    adjustment: Res<PlacedToolAdjustment>,
    aim_target: Res<StationAimTarget>,
) {
    let Some(PlacedToolAdjustmentMode::TotalStation(state)) = adjustment.mode.as_ref() else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let x_offset = ctx.content_rect().width() * 0.4;
    egui::Area::new("mtt_game3d_total_station_head_angle".into())
        .anchor(egui::Align2::CENTER_CENTER, [x_offset, 0.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label("TOTAL STATION");
                    ui.label(format!("Rotation: {:.2} deg", state.rotation_degrees));
                    let (rotation_bar, _) =
                        ui.allocate_exact_size(egui::vec2(220.0, 30.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let center_y = rotation_bar.center().y;
                    painter.line_segment(
                        [
                            egui::pos2(rotation_bar.left(), center_y),
                            egui::pos2(rotation_bar.right(), center_y),
                        ],
                        egui::Stroke::new(5.0, egui::Color32::DARK_GRAY),
                    );
                    for degree in (0..=360).step_by(45) {
                        let x = rotation_bar.left()
                            + degree as f32 / FULL_ROTATION_DEGREES * rotation_bar.width();
                        painter.line_segment(
                            [egui::pos2(x, center_y - 8.0), egui::pos2(x, center_y + 8.0)],
                            egui::Stroke::new(1.0, egui::Color32::LIGHT_GRAY),
                        );
                    }
                    let rotation_marker_x = rotation_bar.left()
                        + state.rotation_degrees / FULL_ROTATION_DEGREES * rotation_bar.width();
                    painter.circle_filled(
                        egui::pos2(rotation_marker_x, center_y),
                        7.0,
                        egui::Color32::from_rgb(90, 210, 255),
                    );
                    ui.horizontal(|ui| {
                        ui.label("0 deg");
                        ui.add_space(130.0);
                        ui.label("360 deg");
                    });
                    ui.label(format!("Tilt: {:+.2} deg", state.angle_degrees));
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(34.0, 120.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let center_x = bar.center().x;
                    painter.line_segment(
                        [
                            egui::pos2(center_x, bar.top()),
                            egui::pos2(center_x, bar.bottom()),
                        ],
                        egui::Stroke::new(5.0, egui::Color32::DARK_GRAY),
                    );
                    for fraction in [0.0, 0.5, 1.0] {
                        let y = bar.bottom() - fraction * bar.height();
                        painter.line_segment(
                            [egui::pos2(center_x - 8.0, y), egui::pos2(center_x + 8.0, y)],
                            egui::Stroke::new(1.0, egui::Color32::LIGHT_GRAY),
                        );
                    }
                    let progress = ((state.angle_degrees / state.max_tilt_degrees) + 1.0) * 0.5;
                    let marker_y = bar.bottom() - progress * bar.height();
                    painter.circle_filled(
                        egui::pos2(center_x, marker_y),
                        7.0,
                        egui::Color32::from_rgb(90, 210, 255),
                    );
                    ui.label("UP/DOWN tilt 0.25 deg");
                    ui.label("LEFT/RIGHT rotate 0.25 deg");
                    ui.label("Wheel rotate 5 deg; Shift+wheel tilt 1 deg");
                    if aim_target.station == Some(state.prop) {
                        ui.label("Use the controller or close its window to finish");
                    } else {
                        ui.label("ENTER / ESC: finish");
                    }
                });
            });
        });
}

fn prism_pole_height_adjustment_ui(
    mut contexts: EguiContexts,
    adjustment: Res<PlacedToolAdjustment>,
) {
    let Some(PlacedToolAdjustmentMode::PrismPoleHeight(state)) = adjustment.mode.as_ref() else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let x_offset = ctx.content_rect().width() * 0.4;
    egui::Area::new("mtt_game3d_prism_pole_height".into())
        .anchor(egui::Align2::CENTER_CENTER, [x_offset, 0.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(&state.action_label);
                    ui.label(format!("Rotation: {:.2} deg", state.rotation_degrees));
                    let (rotation_bar, _) =
                        ui.allocate_exact_size(egui::vec2(220.0, 30.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let center_y = rotation_bar.center().y;
                    painter.line_segment(
                        [
                            egui::pos2(rotation_bar.left(), center_y),
                            egui::pos2(rotation_bar.right(), center_y),
                        ],
                        egui::Stroke::new(5.0, egui::Color32::DARK_GRAY),
                    );
                    for degree in (0..=360).step_by(45) {
                        let x = rotation_bar.left()
                            + degree as f32 / FULL_ROTATION_DEGREES * rotation_bar.width();
                        painter.line_segment(
                            [egui::pos2(x, center_y - 8.0), egui::pos2(x, center_y + 8.0)],
                            egui::Stroke::new(1.0, egui::Color32::LIGHT_GRAY),
                        );
                    }
                    let marker_x = rotation_bar.left()
                        + state.rotation_degrees / FULL_ROTATION_DEGREES * rotation_bar.width();
                    painter.circle_filled(
                        egui::pos2(marker_x, center_y),
                        7.0,
                        egui::Color32::from_rgb(90, 210, 255),
                    );
                    ui.horizontal(|ui| {
                        ui.label("0 deg");
                        ui.add_space(130.0);
                        ui.label("360 deg");
                    });
                    ui.label(format!("Height: {:.2} m", state.height_meters));
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(34.0, 140.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let center_x = bar.center().x;
                    painter.line_segment(
                        [
                            egui::pos2(center_x, bar.top()),
                            egui::pos2(center_x, bar.bottom()),
                        ],
                        egui::Stroke::new(5.0, egui::Color32::DARK_GRAY),
                    );
                    for fraction in [0.0, 0.5, 1.0] {
                        let y = bar.bottom() - fraction * bar.height();
                        painter.line_segment(
                            [egui::pos2(center_x - 8.0, y), egui::pos2(center_x + 8.0, y)],
                            egui::Stroke::new(1.0, egui::Color32::LIGHT_GRAY),
                        );
                    }
                    let progress = (state.height_meters - state.min_height_meters)
                        / (state.max_height_meters - state.min_height_meters);
                    let marker_y = bar.bottom() - progress * bar.height();
                    painter.circle_filled(
                        egui::pos2(center_x, marker_y),
                        7.0,
                        egui::Color32::from_rgb(90, 210, 255),
                    );
                    ui.label(format!("{:.2} m", state.max_height_meters));
                    ui.label(format!("{:.2} m", state.min_height_meters));
                    ui.label(format!("UP/DOWN: {:.2} m", state.step_meters));
                    ui.label("LEFT/RIGHT: rotate 0.25 deg");
                    ui.label("Wheel: height 0.05 m; Shift+wheel: rotate 5 deg");
                    ui.label("ENTER / ESC: finish");
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use bevy::input::touch::TouchPhase;

    use super::*;
    use crate::inventory::parse_item_catalog;
    use crate::maps::HeightsKind;
    use crate::terrain::NoiseHeightSource;

    fn surveyor_peg_catalog() -> ItemCatalog {
        parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor Peg</item_name><item_id>9005</item_id>
                    <weight>0.1</weight><category>tool</category>
                    <radial_options><option id="place" label="Place Surveyor Pegs"/></radial_options>
                    <placement_model>3D/misc/mtt_surveyer_peg_1.glb</placement_model>
                    <placement_allow_movement>true</placement_allow_movement>
                    <placement_repeat>true</placement_repeat>
                </item>
            </items>"#,
        )
    }

    fn solar_panel_catalog() -> ItemCatalog {
        parse_item_catalog(
            r#"<items>
                <item><item_name>Medium Solar Panel</item_name><item_id>9016</item_id>
                    <weight>10</weight><category>tool</category>
                    <radial_options><option id="place" label="Place Medium Solar Panel"/></radial_options>
                    <placement_model>3D/misc/mtt_generic_solar_panel_medium.glb</placement_model>
                    <solar_output_ah_per_game_hour>2.0</solar_output_ah_per_game_hour>
                </item>
            </items>"#,
        )
    }

    fn placement_test_app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::world_serialization::WorldSerializationPlugin,
        ))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ToolPlacementState>()
        .init_resource::<CameraMode>()
        .add_systems(Update, confirm_placement);
        app
    }

    fn begin_test_peg_placement(app: &mut App, quantity: u32) -> (Entity, Entity) {
        let catalog = surveyor_peg_catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9005, quantity).unwrap();
        for _ in 0..quantity {
            assert!(inventory.move_to_active(9005, 0));
        }
        app.insert_resource(catalog);
        let player = app.world_mut().spawn((Player, inventory)).id();
        let preview = app
            .world_mut()
            .spawn((Transform::default(), PlacementPreview))
            .id();
        let mut state = app.world_mut().resource_mut::<ToolPlacementState>();
        state.active = true;
        state.allow_player_movement = true;
        state.repeat_placement = true;
        state.model_path = Some("3D/misc/mtt_surveyer_peg_1.glb".to_string());
        state.item_id = Some(9005);
        state.player = Some(player);
        state.active_slot = Some(0);
        state.preview_entity = Some(preview);
        state.preview_position = Some(Vec3::ZERO);
        state.preview_rotation_degrees = Some(45.0);
        state.previous_camera_mode = Some(CameraMode::Third);
        *app.world_mut().resource_mut::<CameraMode>() = CameraMode::First;
        (player, preview)
    }

    #[test]
    fn placement_point_tracks_view_direction_and_snaps_to_terrain() {
        let heights = TerrainHeights {
            kind: HeightsKind::Noise(NoiseHeightSource {
                height_scale: 0.0,
                seed: 1,
                octaves: 1,
            }),
        };
        let camera = Transform::from_xyz(0.0, 1.62, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y);
        let point = find_placement_point(&camera, &heights, None, None).unwrap();
        assert!(point.z < 0.0);
        assert!((point.y - heights.height(point.x, point.z)).abs() < 1e-5);
    }

    #[test]
    fn autolevel_aligns_the_model_with_a_sloped_terrain_plane() {
        let point = Vec3::new(0.0, 3.0, 0.0);
        let (translation, rotation) =
            autolevel_placement_transform(point, 0.0, |x, z| Some(point.y + 0.25 * x - 0.1 * z))
                .expect("all terrain samples exist");

        let expected_up = Vec3::new(-0.25, 1.0, 0.1).normalize();
        assert!((rotation * Vec3::Y).abs_diff_eq(expected_up, 1e-5));
        assert!((translation.y - point.y - AUTOLEVEL_GROUND_CLEARANCE_METERS).abs() < 1e-4);
    }

    #[test]
    fn autolevel_lifts_the_model_above_a_high_support_point() {
        let (translation, _) = autolevel_placement_transform(Vec3::ZERO, 0.0, |x, z| {
            Some(if x > 0.9 && x < 1.1 && z.abs() < 0.1 {
                0.5
            } else {
                0.0
            })
        })
        .expect("all terrain samples exist");

        assert!(translation.y > 0.2);
    }

    #[test]
    fn repeat_placement_consumes_the_stack_then_returns_to_the_previous_camera() {
        let mut app = placement_test_app();
        let (player, first_preview) = begin_test_peg_placement(&mut app, 2);

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.world_mut().run_schedule(Update);

        let state = app.world().resource::<ToolPlacementState>();
        assert!(state.active);
        assert!(state.allow_player_movement);
        assert_ne!(state.preview_entity, Some(first_preview));
        assert!(
            app.world()
                .get::<PlacementPreview>(state.preview_entity.unwrap())
                .is_some()
        );
        let inventory = app.world().get::<PlayerInventory>(player).unwrap();
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 1);
        assert_eq!(
            inventory.placed_items().collect::<Vec<_>>(),
            vec![(9005, 1)]
        );
        assert!(app.world().iter_entities().any(|entity| {
            entity
                .get::<PlacedToolProp>()
                .is_some_and(|placed| placed.rotation_degrees == 45.0)
        }));

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Right);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        {
            let mut state = app.world_mut().resource_mut::<ToolPlacementState>();
            state.preview_position = Some(Vec3::X);
            state.preview_rotation_degrees = Some(45.0);
        }
        app.world_mut().run_schedule(Update);

        let state = app.world().resource::<ToolPlacementState>();
        assert!(!state.active);
        assert!(!state.allow_player_movement);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
        let inventory = app.world().get::<PlayerInventory>(player).unwrap();
        assert!(inventory.active_slots()[0].is_none());
        assert_eq!(
            inventory.placed_items().collect::<Vec<_>>(),
            vec![(9005, 2)]
        );
    }

    #[test]
    fn enter_finishes_repeat_placement_without_consuming_another_peg() {
        let mut app = placement_test_app();
        let (player, preview) = begin_test_peg_placement(&mut app, 2);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);

        app.world_mut().run_schedule(Update);

        assert!(!app.world().resource::<ToolPlacementState>().active);
        assert_eq!(*app.world().resource::<CameraMode>(), CameraMode::Third);
        assert!(app.world().get_entity(preview).is_err());
        let inventory = app.world().get::<PlayerInventory>(player).unwrap();
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 2);
        assert!(inventory.placed_items().next().is_none());
    }

    #[test]
    fn placing_a_solar_panel_initializes_its_electrical_component() {
        let catalog = solar_panel_catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9016, 1).unwrap();
        assert!(inventory.move_to_active(9016, 0));

        let mut app = placement_test_app();
        app.insert_resource(catalog);
        let player = app.world_mut().spawn((Player, inventory)).id();
        let preview = app
            .world_mut()
            .spawn((Transform::default(), PlacementPreview))
            .id();
        {
            let mut state = app.world_mut().resource_mut::<ToolPlacementState>();
            state.active = true;
            state.item_id = Some(9016);
            state.player = Some(player);
            state.active_slot = Some(0);
            state.preview_entity = Some(preview);
            state.preview_position = Some(Vec3::ZERO);
            state.preview_rotation_degrees = Some(0.0);
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);

        app.world_mut().run_schedule(Update);

        let panel = app
            .world()
            .get::<SolarPanel>(preview)
            .expect("placed solar panel has its electrical component");
        assert_eq!(panel.output_ah_per_game_hour(), 2.0);
        assert!(app.world().get::<CarBattery>(preview).is_none());
    }

    #[test]
    fn movement_is_only_blocked_for_placement_modes_that_require_it() {
        let mut state = ToolPlacementState {
            active: true,
            ..default()
        };
        assert!(state.blocks_player_movement());
        state.allow_player_movement = true;
        assert!(!state.blocks_player_movement());
        state.active = false;
        assert!(!state.blocks_player_movement());
    }

    #[test]
    fn radial_pickup_returns_the_placed_tool_and_removes_its_world_prop() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><category>tool</category></item>
            </items>"#,
        );
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9003, 1).unwrap();
        assert!(inventory.move_to_active(9003, 0));
        inventory.place_from_active(0, 9003).unwrap();

        let mut app = App::new();
        app.insert_resource(catalog.clone())
            .init_resource::<InventoryMenu>()
            .add_message::<PlacedToolPickupSelected>()
            .add_systems(Update, pick_up_placed_tool);
        let owner = app
            .world_mut()
            .spawn((Player, Transform::default(), inventory))
            .id();
        let placed_tool = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9003,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        app.world_mut().write_message(PlacedToolPickupSelected {
            player: owner,
            item_id: 9003,
            target_entity: placed_tool,
        });

        app.update();

        let inventory = app.world().get::<PlayerInventory>(owner).unwrap();
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9003, 1)]
        );
        assert!(inventory.placed_items().next().is_none());
        assert!(app.world().get::<PlacedToolProp>(placed_tool).is_none());
    }

    #[test]
    fn storage_container_with_items_cannot_be_picked_up_until_emptied() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Storage Container</item_name><item_id>9007</item_id>
                    <weight>10</weight><category>tool</category>
                    <storage_capacity_kg>150</storage_capacity_kg></item>
                <item><item_name>Part</item_name><item_id>1</item_id>
                    <weight>2</weight><category>vehicle_part</category></item>
            </items>"#,
        );
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9007, 1).unwrap();
        assert!(inventory.move_to_active(9007, 0));
        inventory.place_from_active(0, 9007).unwrap();

        let mut app = App::new();
        app.insert_resource(catalog)
            .insert_resource(NotificationCenter::default())
            .init_resource::<InventoryMenu>()
            .add_message::<PlacedToolPickupSelected>()
            .add_systems(Update, pick_up_placed_tool);
        let owner = app
            .world_mut()
            .spawn((Player, Transform::default(), inventory))
            .id();
        let placed_container = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9007,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                StorageContainerInventory::new(9007, 150.0),
            ))
            .id();
        let item_catalog = app.world().resource::<ItemCatalog>().clone();
        app.world_mut()
            .get_mut::<StorageContainerInventory>(placed_container)
            .unwrap()
            .add_one(&item_catalog, 1)
            .unwrap();
        app.world_mut().write_message(PlacedToolPickupSelected {
            player: owner,
            item_id: 9007,
            target_entity: placed_container,
        });

        app.update();

        assert!(app.world().get_entity(placed_container).is_ok());
        assert_eq!(
            app.world().resource::<InventoryMenu>().status.as_deref(),
            Some("You cannot pick up a storage container with items in it.")
        );
        assert_eq!(
            app.world()
                .get::<PlayerInventory>(owner)
                .unwrap()
                .placed_items()
                .collect::<Vec<_>>(),
            vec![(9007, 1)]
        );

        app.world_mut()
            .get_mut::<StorageContainerInventory>(placed_container)
            .unwrap()
            .remove_one(1);
        app.world_mut().write_message(PlacedToolPickupSelected {
            player: owner,
            item_id: 9007,
            target_entity: placed_container,
        });
        app.update();

        assert!(app.world().get_entity(placed_container).is_err());
        assert_eq!(
            app.world()
                .get::<PlayerInventory>(owner)
                .unwrap()
                .general_items()
                .collect::<Vec<_>>(),
            vec![(9007, 1)]
        );
    }

    #[test]
    fn liquid_container_cannot_be_picked_up_with_contents() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Oil Barrel</item_name><item_id>9018</item_id>
                    <weight>15</weight><category>tool</category>
                    <placement_model>3D/misc/mtt_oil_barrel1.glb</placement_model>
                    <liquid_capacity_liters>200</liquid_capacity_liters></item>
            </items>"#,
        );
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9018, 1).unwrap();
        assert!(inventory.move_to_active(9018, 0));
        inventory.place_from_active(0, 9018).unwrap();

        let mut app = App::new();
        app.insert_resource(catalog)
            .insert_resource(NotificationCenter::default())
            .init_resource::<InventoryMenu>()
            .add_message::<PlacedToolPickupSelected>()
            .add_systems(Update, pick_up_placed_tool);
        let owner = app
            .world_mut()
            .spawn((Player, Transform::default(), inventory))
            .id();
        let barrel = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9018,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                LiquidContainer::from_value(
                    &serde_json::json!({"contents_liters": {"water": 10.0}}),
                    200.0,
                )
                .unwrap(),
            ))
            .id();
        app.world_mut().write_message(PlacedToolPickupSelected {
            player: owner,
            item_id: 9018,
            target_entity: barrel,
        });

        app.update();

        assert!(app.world().get_entity(barrel).is_ok());
        assert_eq!(
            app.world().resource::<InventoryMenu>().status.as_deref(),
            Some("Empty the liquid container before picking it up.")
        );
        app.world_mut()
            .get_mut::<LiquidContainer>(barrel)
            .unwrap()
            .remove_liquid("water", 10.0)
            .unwrap();
        app.world_mut().write_message(PlacedToolPickupSelected {
            player: owner,
            item_id: 9018,
            target_entity: barrel,
        });
        app.update();

        assert!(app.world().get_entity(barrel).is_err());
        assert_eq!(
            app.world()
                .get::<PlayerInventory>(owner)
                .unwrap()
                .general_items()
                .collect::<Vec<_>>(),
            vec![(9018, 1)]
        );
    }

    #[test]
    fn head_angle_changes_by_quarter_degrees_and_stays_within_the_limit() {
        assert_eq!(next_head_angle(0.0, HEAD_ANGLE_STEP_DEGREES, 15.0), 0.25);
        assert_eq!(next_head_angle(15.0, HEAD_ANGLE_STEP_DEGREES, 15.0), 15.0);
        assert_eq!(
            next_head_angle(-15.0, -HEAD_ANGLE_STEP_DEGREES, 15.0),
            -15.0
        );
    }

    #[test]
    fn frame_rotation_wraps_cleanly_through_a_full_turn() {
        assert_eq!(
            next_frame_rotation(0.0, -FRAME_ROTATION_STEP_DEGREES),
            359.75
        );
        assert_eq!(
            next_frame_rotation(359.75, FRAME_ROTATION_STEP_DEGREES),
            0.0
        );
        assert_eq!(next_frame_rotation(0.0, 360.0), 0.0);
    }

    #[test]
    fn build_mode_q_and_e_rotate_in_fifteen_degree_steps() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyQ);
        assert_eq!(next_placement_rotation(0.0, &keys), 345.0);

        keys.clear();
        keys.press(KeyCode::KeyE);
        assert_eq!(next_placement_rotation(345.0, &keys), 0.0);
    }

    #[test]
    fn station_aim_delta_uses_world_heading_and_elevation() {
        let (rotation, tilt) = station_aim_deltas(Vec3::NEG_Z, Vec3::X).expect("horizontal target");
        assert_eq!(rotation, -90.0);
        assert_eq!(tilt, 0.0);

        let (rotation, tilt) =
            station_aim_deltas(Vec3::NEG_Z, Vec3::new(0.0, 1.0, -1.0)).expect("elevated target");
        assert_eq!(rotation, 0.0);
        assert_eq!(tilt, 45.0);
        assert!(station_aim_deltas(Vec3::ZERO, Vec3::Z).is_none());
    }

    #[test]
    fn nearby_owner_can_adjust_named_head_and_enter_finishes_adjustment() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><placement_adjustable_node>sensor_head</placement_adjustable_node>
                    <placement_rotating_node>alidade_frame</placement_rotating_node>
                    <placement_max_tilt_degrees>15</placement_max_tilt_degrees></item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog)
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<StationAimTarget>()
            .init_resource::<NotificationCenter>()
            .init_resource::<InventoryMenu>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<PlacedToolAdjustmentSelected>()
            .add_message::<MouseWheel>()
            .add_systems(
                Update,
                (
                    begin_total_station_head_adjustment,
                    update_total_station_head_adjustment,
                )
                    .chain(),
            );
        let player = app.world_mut().spawn((Player, Transform::default())).id();
        let prop = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9003,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let frame = app
            .world_mut()
            .spawn((Name::new("alidade_frame"), Transform::default()))
            .id();
        let head = app
            .world_mut()
            .spawn((Name::new("sensor_head"), Transform::from_xyz(1.0, 0.0, 0.0)))
            .id();
        app.world_mut().entity_mut(prop).add_child(frame);
        app.world_mut().entity_mut(prop).add_child(head);
        app.world_mut().write_message(PlacedToolAdjustmentSelected {
            player,
            item_id: 9003,
            target_entity: prop,
        });

        app.update();
        assert!(app.world().resource::<PlacedToolAdjustment>().active);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowUp);
        app.update();
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .head_angle_degrees,
            HEAD_ANGLE_STEP_DEGREES
        );
        let head_rotation = app.world().get::<Transform>(head).unwrap().rotation;
        assert!(head_rotation.abs_diff_eq(
            Quat::from_rotation_x(HEAD_ANGLE_STEP_DEGREES.to_radians()),
            1e-5
        ));

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowRight);
        app.update();
        let expected_rotation = FRAME_ROTATION_STEP_DEGREES;
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .rotation_degrees,
            expected_rotation
        );
        assert!(
            app.world()
                .get::<Transform>(frame)
                .unwrap()
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(expected_rotation.to_radians()), 1e-5)
        );
        let expected_head_rotation = Quat::from_rotation_y(expected_rotation.to_radians())
            * Quat::from_rotation_x(HEAD_ANGLE_STEP_DEGREES.to_radians());
        assert!(
            app.world()
                .get::<Transform>(head)
                .unwrap()
                .rotation
                .abs_diff_eq(expected_head_rotation, 1e-5)
        );
        assert!(
            app.world()
                .get::<Transform>(head)
                .unwrap()
                .translation
                .abs_diff_eq(
                    Quat::from_rotation_y(expected_rotation.to_radians()) * Vec3::X,
                    1e-5
                )
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        app.update();
        let expected_rotation = FRAME_ROTATION_STEP_DEGREES + FRAME_ROTATION_SCROLL_STEP_DEGREES;
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .rotation_degrees,
            expected_rotation
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        app.update();
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .head_angle_degrees,
            HEAD_ANGLE_STEP_DEGREES + HEAD_ANGLE_SCROLL_STEP_DEGREES
        );
        let expected_head_rotation = Quat::from_rotation_y(
            (FRAME_ROTATION_STEP_DEGREES + FRAME_ROTATION_SCROLL_STEP_DEGREES).to_radians(),
        ) * Quat::from_rotation_x(
            (HEAD_ANGLE_STEP_DEGREES + HEAD_ANGLE_SCROLL_STEP_DEGREES).to_radians(),
        );
        assert!(
            app.world()
                .get::<Transform>(head)
                .unwrap()
                .rotation
                .abs_diff_eq(expected_head_rotation, 1e-5)
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);
        app.update();
        assert!(!app.world().resource::<PlacedToolAdjustment>().active);
        assert!(
            app.world()
                .resource::<NotificationCenter>()
                .contains_message("Total Station adjustment complete.")
        );
    }

    #[test]
    fn nearby_owner_can_adjust_prism_pole_height_and_rotation() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Survey Prism Pole</item_name><item_id>9004</item_id>
                    <weight>2</weight>
                    <placement_height_default_meters>2</placement_height_default_meters>
                    <placement_height_min_meters>1</placement_height_min_meters>
                    <placement_height_max_meters>3</placement_height_max_meters>
                    <placement_height_step_meters>0.01</placement_height_step_meters>
                    <placement_height_action_label>Adjust Prism Pole</placement_height_action_label>
                </item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog)
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<InventoryMenu>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<PlacedToolAdjustmentSelected>()
            .add_message::<MouseWheel>()
            .add_systems(
                Update,
                (
                    begin_total_station_head_adjustment,
                    begin_prism_pole_height_adjustment,
                    update_total_station_head_adjustment,
                    update_prism_pole_height_adjustment,
                )
                    .chain(),
            );
        let player = app.world_mut().spawn((Player, Transform::default())).id();
        let prop = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9004,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        app.world_mut().write_message(PlacedToolAdjustmentSelected {
            player,
            item_id: 9004,
            target_entity: prop,
        });

        app.update();
        assert!(app.world().resource::<PlacedToolAdjustment>().active);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowUp);
        app.update();
        assert!((app.world().get::<Transform>(prop).unwrap().scale.y - 1.005).abs() < 1e-5);
        assert_eq!(
            app.world()
                .resource::<PlacedToolAdjustment>()
                .mode
                .as_ref()
                .and_then(|mode| match mode {
                    PlacedToolAdjustmentMode::PrismPoleHeight(state) => {
                        Some(state.height_meters)
                    }
                    PlacedToolAdjustmentMode::TotalStation(_) => None,
                }),
            Some(2.01)
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowRight);
        app.update();
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .rotation_degrees,
            FRAME_ROTATION_STEP_DEGREES
        );
        assert!(
            app.world()
                .get::<Transform>(prop)
                .unwrap()
                .rotation
                .abs_diff_eq(
                    Quat::from_rotation_y(FRAME_ROTATION_STEP_DEGREES.to_radians()),
                    1e-5
                )
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        app.update();
        let height_after_wheel = 2.01 + PRISM_POLE_HEIGHT_SCROLL_STEP_METERS;
        assert_eq!(
            app.world()
                .resource::<PlacedToolAdjustment>()
                .mode
                .as_ref()
                .and_then(|mode| match mode {
                    PlacedToolAdjustmentMode::PrismPoleHeight(state) => {
                        Some(state.height_meters)
                    }
                    PlacedToolAdjustmentMode::TotalStation(_) => None,
                }),
            Some(height_after_wheel)
        );
        assert!((app.world().get::<Transform>(prop).unwrap().scale.y - 1.03).abs() < 1e-5);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        app.update();
        let expected_rotation = FRAME_ROTATION_STEP_DEGREES + FRAME_ROTATION_SCROLL_STEP_DEGREES;
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .rotation_degrees,
            expected_rotation
        );
        assert!(
            app.world()
                .get::<Transform>(prop)
                .unwrap()
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(expected_rotation.to_radians()), 1e-5)
        );
        assert_eq!(
            app.world()
                .resource::<PlacedToolAdjustment>()
                .mode
                .as_ref()
                .and_then(|mode| match mode {
                    PlacedToolAdjustmentMode::PrismPoleHeight(state) => {
                        Some(state.height_meters)
                    }
                    PlacedToolAdjustmentMode::TotalStation(_) => None,
                }),
            Some(height_after_wheel)
        );

        for _ in 0..106 {
            {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.release(KeyCode::ArrowDown);
                keys.clear();
                keys.press(KeyCode::ArrowDown);
            }
            app.update();
        }
        let pole_transform = app.world().get::<Transform>(prop).unwrap();
        assert!((pole_transform.scale.y - 0.5).abs() < 1e-5);
        assert_eq!(pole_transform.translation.y, 0.0);
        assert_eq!(
            app.world()
                .resource::<PlacedToolAdjustment>()
                .mode
                .as_ref()
                .and_then(|mode| match mode {
                    PlacedToolAdjustmentMode::PrismPoleHeight(state) => {
                        Some(state.height_meters)
                    }
                    PlacedToolAdjustmentMode::TotalStation(_) => None,
                }),
            Some(1.0)
        );

        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.clear();
            keys.press(KeyCode::Enter);
        }
        app.update();
        assert!(!app.world().resource::<PlacedToolAdjustment>().active);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut().write_message(PlacedToolAdjustmentSelected {
            player,
            item_id: 9004,
            target_entity: prop,
        });
        app.update();
        assert!(app.world().resource::<PlacedToolAdjustment>().active);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowLeft);
        app.update();
        let expected_rotation = expected_rotation - FRAME_ROTATION_STEP_DEGREES;
        assert_eq!(
            app.world()
                .get::<PlacedToolProp>(prop)
                .unwrap()
                .rotation_degrees,
            expected_rotation
        );
        assert!(
            app.world()
                .get::<Transform>(prop)
                .unwrap()
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(expected_rotation.to_radians()), 1e-5)
        );
    }

    #[test]
    fn head_adjustment_rejects_another_players_prop_and_out_of_range_targets() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><placement_adjustable_node>sensor_head</placement_adjustable_node>
                    <placement_max_tilt_degrees>15</placement_max_tilt_degrees></item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog)
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<InventoryMenu>()
            .add_message::<PlacedToolAdjustmentSelected>()
            .add_systems(Update, begin_total_station_head_adjustment);
        let player = app.world_mut().spawn((Player, Transform::default())).id();
        let other_player = app.world_mut().spawn((Player, Transform::default())).id();
        let foreign_prop = app
            .world_mut()
            .spawn((
                Transform::from_xyz(1.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9003,
                    owner: other_player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        app.world_mut().write_message(PlacedToolAdjustmentSelected {
            player,
            item_id: 9003,
            target_entity: foreign_prop,
        });
        app.update();
        assert!(!app.world().resource::<PlacedToolAdjustment>().active);

        let far_prop = app
            .world_mut()
            .spawn((
                Transform::from_xyz(4.0, 0.0, 0.0),
                PlacedToolProp {
                    item_id: 9003,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        app.world_mut().write_message(PlacedToolAdjustmentSelected {
            player,
            item_id: 9003,
            target_entity: far_prop,
        });
        app.update();
        assert!(!app.world().resource::<PlacedToolAdjustment>().active);
    }
}
