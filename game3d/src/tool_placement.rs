//! Generic first-person placement previews for item-defined world models.

use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::inventory::{
    InventoryMenu, ItemCatalog, ItemRadialActionSelected, PlacedToolPickupSelected, PlayerInventory,
};
use crate::maps::TerrainHeights;
use crate::player::{CameraMode, FollowCamera, Player};
use crate::terrain::HeightSource;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const FALLBACK_PLACEMENT_DISTANCE: f32 = 3.5;
const MAX_PLACEMENT_RAY_DISTANCE: f32 = 16.0;
const PLACEMENT_RAY_STEP: f32 = 0.25;
pub(crate) const PLACED_TOOL_PICKUP_RANGE: f32 = 3.0;

#[derive(Resource, Default)]
pub(crate) struct ToolPlacementState {
    pub(crate) active: bool,
    item_id: Option<i32>,
    player: Option<Entity>,
    active_slot: Option<usize>,
    preview_entity: Option<Entity>,
    preview_position: Option<Vec3>,
    previous_camera_mode: Option<CameraMode>,
}

#[derive(Component)]
struct PlacementPreview;

#[derive(Component)]
pub(crate) struct PlacedToolProp {
    pub(crate) item_id: i32,
    pub(crate) owner: Entity,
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
            .add_systems(
                Update,
                (
                    begin_item_placement,
                    pick_up_placed_tool,
                    update_preview_transform,
                    apply_preview_materials,
                    confirm_placement,
                    restore_placed_materials,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, placement_controls);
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
        let Some(model_path) = catalog
            .get(action.item_id)
            .filter(|_| slot_has_item)
            .and_then(|item| item.placement_model.as_deref())
        else {
            continue;
        };

        state.active = true;
        state.item_id = Some(action.item_id);
        state.player = Some(action.player);
        state.active_slot = Some(action.active_slot);
        state.preview_position = None;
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

fn terrain_height(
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

fn find_placement_point(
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
        return;
    };
    let (Ok(camera), Some(heights), Ok(mut preview)) =
        (cameras.single(), heights, previews.get_mut(entity))
    else {
        state.preview_position = None;
        return;
    };
    let point = find_placement_point(camera, &heights, chunks.as_deref(), settings.as_deref());
    state.preview_position = point;
    if let Some(point) = point {
        let yaw = camera.rotation.to_euler(EulerRot::YXZ).0;
        preview.translation = point;
        preview.rotation = Quat::from_rotation_y(yaw);
    }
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

fn confirm_placement(
    buttons: Res<ButtonInput<MouseButton>>,
    mut commands: Commands,
    mut players: Query<&mut PlayerInventory, With<Player>>,
    mut state: ResMut<ToolPlacementState>,
) {
    if !state.active
        || !buttons.just_pressed(MouseButton::Right)
        || state.preview_position.is_none()
    {
        return;
    }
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
    commands
        .entity(preview_entity)
        .remove::<PlacementPreview>()
        .insert((
            PlacedToolProp {
                item_id,
                owner: player,
            },
            NewlyPlacedToolProp,
        ));
    crate::logging::note("tool_placement", "Placed a static tool model");
    state.active = false;
    state.item_id = None;
    state.player = None;
    state.active_slot = None;
    state.preview_entity = None;
    state.preview_position = None;
    state.previous_camera_mode = None;
}

fn pick_up_placed_tool(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    mut actions: MessageReader<PlacedToolPickupSelected>,
    mut players: Query<(&Transform, &mut PlayerInventory), With<Player>>,
    placed_tools: Query<(Entity, &Transform, &PlacedToolProp)>,
    mut inventory_menu: ResMut<InventoryMenu>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for action in actions.read() {
        let target = action.target_entity;
        let Ok((player_transform, mut inventory)) = players.get_mut(action.player) else {
            continue;
        };
        let Ok((entity, transform, placed)) = placed_tools.get(target) else {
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
    state.item_id = None;
    state.player = None;
    state.active_slot = None;
    state.preview_position = None;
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
    let hint = if state.preview_position.is_some() {
        format!("{item_name}  |  Right-click to place  |  Esc to cancel")
    } else {
        format!("{item_name}  |  Aim toward the ground  |  Esc to cancel")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::parse_item_catalog;
    use crate::maps::HeightsKind;
    use crate::terrain::NoiseHeightSource;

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
}
