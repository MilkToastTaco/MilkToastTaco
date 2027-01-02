//! Deterministic tree placement and player-centred tree-distance streaming.

use std::collections::BTreeMap;

use avian3d::prelude::{Collider, RigidBody};
use bevy::camera::primitives::{Frustum, Sphere};
use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::light::NotShadowCaster;
use bevy::math::DVec2;
use bevy::prelude::*;

use crate::configuration::{
    GameConfiguration, TREE_MODEL_DISTANCE_MIN_M, TREE_VIEW_DISTANCE_MAX_M,
    TREE_VIEW_DISTANCE_MIN_M,
};
use crate::generated_world::{ActiveGeneratedWorld, GeneratedWorld};
use crate::player::Player;
use crate::vehicle::Driving;
use crate::world_chunks::{ChunkCoord, WorldChunkNeighborhood};
use crate::world_roads::{self, RoadTypes};
use crate::world_terrain::WorldTerrainSettings;

const TREE_MODEL: &str = "3D/trees/tree_new_full_lod1.glb";
const TREE_BILLBOARD_TEXTURE: &str = "3D/trees/tree_new_full_lod1_billboard_image.png";
const TREE_BILLBOARD_HEIGHT_M: f32 = 22.0;
const TREE_BILLBOARD_WIDTH_M: f32 = 14.67;
// The PNG's transparent bottom margin would otherwise make the trunk float.
const TREE_BILLBOARD_BOTTOM_PADDING_FRACTION: f32 = 0.078;
const TREE_CELL_SIZE: f64 = 20.0;
const VEGETATION_SLOPE_SAMPLE_DISTANCE_M: f64 = 32.0;
const TREE_SCALE_VARIATION: f32 = 0.05;
const TREE_BRANCH_NODE: &str = "Mesh_0";
const TREE_CULLING_CENTER_Y: f32 = 10.0;
const TREE_CULLING_RADIUS: f32 = 12.0;
const BUSH_MODEL: &str = "3D/trees/bush_new_1.glb";
const BUSH_CELL_SIZE: f64 = 14.0;
const TREE_ROAD_CLEARANCE_M: f64 = 2.0;
const BUSH_ROAD_CLEARANCE_M: f64 = 0.75;
const MAX_CACHED_ROAD_REGIONS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct TreeCell {
    x: i64,
    z: i64,
}

#[derive(Clone, Copy)]
struct TreePlacement {
    transform: Transform,
}

#[derive(Component)]
struct ProceduralTree;

#[derive(Component)]
struct TreeModelVisual;

#[derive(Component)]
struct TreeBillboardVisual;

#[derive(Component)]
struct ProceduralBush;

#[derive(Component)]
struct TreeBranchCollider;

#[derive(Component)]
struct TreeBranchCollisionsPrepared;

#[derive(Resource, Default)]
struct TreePopulation {
    entities: BTreeMap<TreeCell, Entity>,
    generation: u64,
    last_player_position: Option<Vec2>,
    last_loaded_chunks: Vec<ChunkCoord>,
    last_view_distance_m: Option<u32>,
    last_scale_variation: Option<bool>,
    last_seed: Option<u32>,
}

#[derive(Resource)]
struct TreeVisualAssets {
    scene: Handle<WorldAsset>,
    billboard_mesh: Handle<Mesh>,
    billboard_material: Handle<StandardMaterial>,
}

#[derive(Resource, Default)]
struct TreeBillboardUpdateState {
    last_player_position: Option<Vec2>,
    last_enabled: Option<bool>,
    last_model_distance_m: Option<u32>,
    last_view_distance_m: Option<u32>,
    last_population_generation: Option<u64>,
}

#[derive(Resource, Default)]
struct BushPopulation {
    entities: BTreeMap<TreeCell, Entity>,
    last_player_position: Option<Vec2>,
    last_loaded_chunks: Vec<ChunkCoord>,
    last_view_distance_m: Option<u32>,
    last_seed: Option<u32>,
}

#[derive(Clone, Copy)]
struct RoadClearanceSegment {
    start: DVec2,
    end: DVec2,
    clearance_radius: f64,
}

#[derive(Resource, Default)]
struct VegetationRoadCache {
    seed: Option<u32>,
    regions: BTreeMap<(i64, i64), Vec<RoadClearanceSegment>>,
}

impl VegetationRoadCache {
    fn is_near_road(
        &mut self,
        world: &GeneratedWorld,
        road_types: &RoadTypes,
        world_x: f64,
        world_z: f64,
        extra_clearance: f64,
    ) -> bool {
        let Some(region_size) = world_roads::traffic_region_size(road_types) else {
            return false;
        };
        if !region_size.is_finite() || region_size <= 0.0 {
            return false;
        }
        if self.seed != Some(world.seed()) {
            self.seed = Some(world.seed());
            self.regions.clear();
        }

        let region_x = (world_x / region_size).floor() as i64;
        let region_z = (world_z / region_size).floor() as i64;
        let local_x = world_x - region_x as f64 * region_size;
        let local_z = world_z - region_z as f64 * region_size;
        let max_clearance = road_types
            .values()
            .map(|road_type| {
                f64::from(road_type.width) * 0.5
                    + f64::from(road_type.shoulder_width)
                    + extra_clearance
            })
            .fold(0.0, f64::max);
        // Check adjacent route regions only when their road strips can reach this point.
        let mut region_xs = vec![region_x];
        let mut region_zs = vec![region_z];
        if local_x <= max_clearance {
            region_xs.push(region_x - 1);
        }
        if region_size - local_x <= max_clearance {
            region_xs.push(region_x + 1);
        }
        if local_z <= max_clearance {
            region_zs.push(region_z - 1);
        }
        if region_size - local_z <= max_clearance {
            region_zs.push(region_z + 1);
        }

        let point = DVec2::new(world_x, world_z);
        for region_x in region_xs {
            for region_z in &region_zs {
                let key = (region_x, *region_z);
                self.ensure_region(world, road_types, key);
                if self.regions[&key].iter().any(|segment| {
                    point_segment_distance_squared(point, segment.start, segment.end)
                        <= (segment.clearance_radius + extra_clearance).powi(2)
                }) {
                    return true;
                }
            }
        }
        false
    }

    fn ensure_region(
        &mut self,
        world: &GeneratedWorld,
        road_types: &RoadTypes,
        region: (i64, i64),
    ) {
        if self.regions.contains_key(&region) {
            return;
        }
        if self.regions.len() >= MAX_CACHED_ROAD_REGIONS {
            self.regions.clear();
        }
        let road_type = road_types.for_region(world.seed(), region.0, region.1);
        let clearance_radius =
            f64::from(road_type.width) * 0.5 + f64::from(road_type.shoulder_width);
        let mut segments = Vec::new();
        for spoke in world_roads::traffic_road_spokes(world, road_types, region.0, region.1) {
            for pair in spoke.points.windows(2) {
                segments.push(RoadClearanceSegment {
                    start: pair[0],
                    end: pair[1],
                    clearance_radius,
                });
            }
        }
        self.regions.insert(region, segments);
    }
}

fn point_segment_distance_squared(point: DVec2, start: DVec2, end: DVec2) -> f64 {
    let segment = end - start;
    let length_squared = segment.length_squared();
    let amount = if length_squared > f64::EPSILON {
        ((point - start).dot(segment) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    point.distance_squared(start + segment * amount)
}

struct RoadAvoidance<'a> {
    road_types: Option<&'a RoadTypes>,
    cache: &'a mut VegetationRoadCache,
}

impl RoadAvoidance<'_> {
    fn excludes(
        &mut self,
        world: &GeneratedWorld,
        world_x: f64,
        world_z: f64,
        clearance_m: f64,
    ) -> bool {
        self.road_types.is_some_and(|road_types| {
            self.cache
                .is_near_road(world, road_types, world_x, world_z, clearance_m)
        })
    }
}

#[derive(Resource, Default)]
struct TreeBranchColliderCache {
    mesh: Option<AssetId<Mesh>>,
    collider: Option<Collider>,
}

#[derive(SystemParam)]
struct TreeBranchCollisionContext<'w, 's> {
    configuration: Res<'w, GameConfiguration>,
    roots: Query<'w, 's, Entity, With<ProceduralTree>>,
    unprepared_roots:
        Query<'w, 's, Entity, (With<ProceduralTree>, Without<TreeBranchCollisionsPrepared>)>,
    children: Query<'w, 's, &'static Children>,
    branch_nodes: Query<
        'w,
        's,
        (
            Entity,
            &'static Name,
            &'static Mesh3d,
            Option<&'static TreeBranchCollider>,
        ),
    >,
    meshes: Res<'w, Assets<Mesh>>,
}

type OtherEntityTransforms<'w, 's> = Query<
    'w,
    's,
    &'static Transform,
    (
        Without<Player>,
        Without<ProceduralTree>,
        Without<ProceduralBush>,
        Without<TreeBillboardVisual>,
    ),
>;

#[derive(SystemParam)]
struct VegetationUpdateContext<'w, 's> {
    settings: Res<'w, WorldTerrainSettings>,
    active_world: Res<'w, ActiveGeneratedWorld>,
    neighborhood: Option<Res<'w, WorldChunkNeighborhood>>,
    road_types: Option<Res<'w, RoadTypes>>,
    configuration: Res<'w, GameConfiguration>,
    driving: Res<'w, Driving>,
    players: Query<'w, 's, &'static Transform, With<Player>>,
    transforms: OtherEntityTransforms<'w, 's>,
    asset_server: Res<'w, AssetServer>,
}

#[derive(SystemParam)]
struct TreeBillboardUpdateContext<'w, 's> {
    configuration: Res<'w, GameConfiguration>,
    driving: Res<'w, Driving>,
    players: Query<'w, 's, &'static Transform, With<Player>>,
    transforms: OtherEntityTransforms<'w, 's>,
}

#[derive(SystemParam)]
struct TreeBillboardAssetContext<'w> {
    visual_assets: Res<'w, TreeVisualAssets>,
    population: Res<'w, TreePopulation>,
}

type TreeBillboardRoots<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static Transform, &'static Children),
    (With<ProceduralTree>, Without<TreeBillboardVisual>),
>;

type TreeBillboardTransforms<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static mut Transform),
    (
        With<TreeBillboardVisual>,
        Without<ProceduralTree>,
        Without<ProceduralBush>,
        Without<Player>,
    ),
>;

pub(crate) struct ProceduralTreesPlugin;

impl Plugin for ProceduralTreesPlugin {
    fn build(&self, app: &mut App) {
        let enabled = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .is_some_and(|settings| settings.enabled && settings.procedural);
        if enabled {
            app.init_resource::<TreePopulation>()
                .init_resource::<BushPopulation>()
                .init_resource::<VegetationRoadCache>()
                .init_resource::<TreeBranchColliderCache>()
                .init_resource::<TreeBillboardUpdateState>()
                .add_systems(Startup, setup_tree_visual_assets)
                .add_systems(
                    Update,
                    (
                        update_procedural_trees,
                        update_procedural_bushes,
                        update_tree_billboards,
                        update_tree_branch_collisions,
                    )
                        .chain(),
                )
                .add_systems(
                    PostUpdate,
                    (update_tree_culling, update_bush_visibility)
                        .after(VisibilitySystems::UpdateFrusta)
                        .before(VisibilitySystems::VisibilityPropagate),
                );
        }
    }
}

/// Keep only nearby tree scenes alive; their positions and sizes are stable
/// across streaming updates because each placement is keyed by world cells.
fn update_procedural_trees(
    mut commands: Commands,
    context: VegetationUpdateContext,
    mut road_cache: ResMut<VegetationRoadCache>,
    visual_assets: Res<TreeVisualAssets>,
    mut population: ResMut<TreePopulation>,
    mut tree_transforms: Query<&mut Transform, (With<ProceduralTree>, Without<Player>)>,
) {
    let Some(world) = context.active_world.0.as_ref() else {
        return;
    };
    let Some(neighborhood) = context.neighborhood.as_deref() else {
        return;
    };
    let position = context
        .driving
        .vehicle
        .and_then(|entity| context.transforms.get(entity).ok())
        .or_else(|| context.players.iter().next());
    let Some(position) = position else {
        return;
    };
    let player_position = Vec2::new(position.translation.x, position.translation.z);
    let loaded_chunks: Vec<_> = neighborhood.chunks.keys().copied().collect();
    let refresh = population
        .last_player_position
        .is_none_or(|last| player_position.distance_squared(last) >= 100.0)
        || population.last_loaded_chunks != loaded_chunks
        || population.last_view_distance_m != Some(context.configuration.tree_view_distance_m)
        || population.last_scale_variation != Some(context.configuration.tree_scale_variation)
        || population.last_seed != Some(world.seed());
    if !refresh {
        return;
    }

    let desired = tree_placements(
        world,
        neighborhood,
        context.settings.center,
        player_position,
        context.configuration.tree_view_distance_m,
        context.configuration.tree_scale_variation,
        RoadAvoidance {
            road_types: context.road_types.as_deref(),
            cache: &mut road_cache,
        },
    );
    population.entities.retain(|cell, entity| {
        if desired.contains_key(cell) {
            true
        } else {
            commands.entity(*entity).despawn();
            false
        }
    });
    for (cell, placement) in desired {
        if let Some(entity) = population.entities.get(&cell).copied() {
            if let Ok(mut transform) = tree_transforms.get_mut(entity) {
                *transform = placement.transform;
                continue;
            }
        }
        let entity = commands
            .spawn((ProceduralTree, placement.transform, Visibility::Visible))
            .id();
        commands.entity(entity).with_children(|parent| {
            parent.spawn((
                TreeModelVisual,
                WorldAssetRoot(visual_assets.scene.clone()),
                Transform::default(),
                Visibility::Visible,
            ));
        });
        population.entities.insert(cell, entity);
    }
    population.last_player_position = Some(player_position);
    population.last_loaded_chunks = loaded_chunks;
    population.last_view_distance_m = Some(context.configuration.tree_view_distance_m);
    population.last_scale_variation = Some(context.configuration.tree_scale_variation);
    population.last_seed = Some(world.seed());
    population.generation = population.generation.wrapping_add(1);
}

fn setup_tree_visual_assets(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let image = asset_server.load(TREE_BILLBOARD_TEXTURE);
    let material = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(image),
        alpha_mode: AlphaMode::Mask(0.1),
        cull_mode: None,
        unlit: true,
        ..default()
    });
    commands.insert_resource(TreeVisualAssets {
        scene: asset_server.load(GltfAssetLabel::Scene(0).from_asset(TREE_MODEL)),
        billboard_mesh: meshes.add(Mesh::from(Rectangle::new(
            TREE_BILLBOARD_WIDTH_M,
            TREE_BILLBOARD_HEIGHT_M,
        ))),
        billboard_material: material,
    });
}

/// Replace distant tree scenes with camera-facing cards, restoring models
/// inside the configured range and when billboards are disabled.
fn update_tree_billboards(
    mut commands: Commands,
    context: TreeBillboardUpdateContext,
    assets: TreeBillboardAssetContext,
    mut state: ResMut<TreeBillboardUpdateState>,
    trees: TreeBillboardRoots,
    model_visuals: Query<(), With<TreeModelVisual>>,
    mut billboards: TreeBillboardTransforms,
) {
    let focus = context
        .driving
        .vehicle
        .and_then(|entity| context.transforms.get(entity).ok())
        .or_else(|| context.players.iter().next());
    let Some(focus) = focus else {
        return;
    };
    let focus_position = Vec2::new(focus.translation.x, focus.translation.z);
    let configuration = &context.configuration;
    let model_distance_m = configuration.tree_model_distance_m.clamp(
        TREE_MODEL_DISTANCE_MIN_M,
        configuration.tree_view_distance_m,
    );
    let moved = state
        .last_player_position
        .is_none_or(|last| focus_position.distance_squared(last) >= 0.0625);
    let settings_changed = state.last_enabled != Some(configuration.tree_billboards_enabled)
        || state.last_model_distance_m != Some(model_distance_m)
        || state.last_view_distance_m != Some(configuration.tree_view_distance_m)
        || state.last_population_generation != Some(assets.population.generation);
    if !moved && !settings_changed {
        return;
    }

    let model_distance_squared = (model_distance_m as f32).powi(2);
    for (tree, tree_transform, children) in &trees {
        let tree_position = Vec2::new(tree_transform.translation.x, tree_transform.translation.z);
        let direction = focus_position - tree_position;
        let use_billboard = should_use_tree_billboard(
            configuration.tree_billboards_enabled,
            direction.length_squared(),
            model_distance_squared,
        );
        let billboard_transform = Transform::from_xyz(
            0.0,
            TREE_BILLBOARD_HEIGHT_M * (0.5 - TREE_BILLBOARD_BOTTOM_PADDING_FRACTION),
            0.0,
        )
        .with_rotation(billboard_local_rotation(tree_transform.rotation, direction));

        let mut model_entity = None;
        let mut billboard_entity = None;
        for child in children.iter() {
            if model_visuals.contains(child) {
                model_entity = Some(child);
            }
            if let Ok((entity, mut transform)) = billboards.get_mut(child) {
                *transform = billboard_transform;
                billboard_entity = Some(entity);
            }
        }

        if use_billboard {
            if let Some(model) = model_entity {
                commands.entity(model).despawn();
                commands
                    .entity(tree)
                    .remove::<(TreeBranchCollisionsPrepared, RigidBody)>();
            }
            if billboard_entity.is_none() {
                commands.entity(tree).with_children(|parent| {
                    parent.spawn((
                        TreeBillboardVisual,
                        Mesh3d(assets.visual_assets.billboard_mesh.clone()),
                        MeshMaterial3d(assets.visual_assets.billboard_material.clone()),
                        billboard_transform,
                        NotShadowCaster,
                        Visibility::Visible,
                    ));
                });
            }
        } else {
            if let Some(billboard) = billboard_entity {
                commands.entity(billboard).despawn();
            }
            if model_entity.is_none() {
                commands.entity(tree).with_children(|parent| {
                    parent.spawn((
                        TreeModelVisual,
                        WorldAssetRoot(assets.visual_assets.scene.clone()),
                        Transform::default(),
                        Visibility::Visible,
                    ));
                });
            }
        }
    }

    state.last_player_position = Some(focus_position);
    state.last_enabled = Some(configuration.tree_billboards_enabled);
    state.last_model_distance_m = Some(model_distance_m);
    state.last_view_distance_m = Some(configuration.tree_view_distance_m);
    state.last_population_generation = Some(assets.population.generation);
}

fn billboard_local_rotation(parent_rotation: Quat, direction: Vec2) -> Quat {
    let parent_yaw = parent_rotation.to_euler(EulerRot::YXZ).0;
    let facing_yaw = if direction.length_squared() > f32::EPSILON {
        direction.x.atan2(direction.y)
    } else {
        parent_yaw
    };
    Quat::from_rotation_y(facing_yaw - parent_yaw)
}

fn should_use_tree_billboard(
    billboards_enabled: bool,
    distance_squared: f32,
    model_distance_squared: f32,
) -> bool {
    billboards_enabled && distance_squared > model_distance_squared
}

/// Stream deterministic bushes with the tree distance while retaining them
/// when their render toggle is off.
fn update_procedural_bushes(
    mut commands: Commands,
    context: VegetationUpdateContext,
    mut road_cache: ResMut<VegetationRoadCache>,
    mut population: ResMut<BushPopulation>,
    mut bush_transforms: Query<&mut Transform, (With<ProceduralBush>, Without<Player>)>,
) {
    let Some(world) = context.active_world.0.as_ref() else {
        return;
    };
    let Some(neighborhood) = context.neighborhood.as_deref() else {
        return;
    };
    let position = context
        .driving
        .vehicle
        .and_then(|entity| context.transforms.get(entity).ok())
        .or_else(|| context.players.iter().next());
    let Some(position) = position else {
        return;
    };
    let player_position = Vec2::new(position.translation.x, position.translation.z);
    let loaded_chunks: Vec<_> = neighborhood.chunks.keys().copied().collect();
    let refresh = population
        .last_player_position
        .is_none_or(|last| player_position.distance_squared(last) >= 100.0)
        || population.last_loaded_chunks != loaded_chunks
        || population.last_view_distance_m != Some(context.configuration.tree_view_distance_m)
        || population.last_seed != Some(world.seed());
    if !refresh {
        return;
    }

    let desired = bush_placements(
        world,
        neighborhood,
        context.settings.center,
        player_position,
        context.configuration.tree_view_distance_m,
        RoadAvoidance {
            road_types: context.road_types.as_deref(),
            cache: &mut road_cache,
        },
    );
    population.entities.retain(|cell, entity| {
        if desired.contains_key(cell) {
            true
        } else {
            commands.entity(*entity).despawn();
            false
        }
    });
    let scene = context
        .asset_server
        .load(GltfAssetLabel::Scene(0).from_asset(BUSH_MODEL));
    for (cell, placement) in desired {
        if let Some(entity) = population.entities.get(&cell).copied() {
            if let Ok(mut transform) = bush_transforms.get_mut(entity) {
                *transform = placement.transform;
                continue;
            }
        }
        let entity = commands
            .spawn((
                ProceduralBush,
                WorldAssetRoot(scene.clone()),
                placement.transform,
                if context.configuration.bushes_enabled {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                },
            ))
            .id();
        population.entities.insert(cell, entity);
    }
    population.last_player_position = Some(player_position);
    population.last_loaded_chunks = loaded_chunks;
    population.last_view_distance_m = Some(context.configuration.tree_view_distance_m);
    population.last_seed = Some(world.seed());
}

/// Keep generated bush entities in place and only change whether they render.
fn update_bush_visibility(
    configuration: Res<GameConfiguration>,
    mut last_enabled: Local<Option<bool>>,
    mut bushes: Query<&mut Visibility, With<ProceduralBush>>,
) {
    let enabled = configuration.bushes_enabled;
    if *last_enabled == Some(enabled) {
        return;
    }
    for mut visibility in &mut bushes {
        let desired = if enabled {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *visibility != desired {
            *visibility = desired;
        }
    }
    *last_enabled = Some(enabled);
}

/// Attach the cached branch collider beneath each tree's static body.
/// Other GLB meshes, including the leaves, are never given colliders.
fn update_tree_branch_collisions(
    mut commands: Commands,
    context: TreeBranchCollisionContext,
    mut last_enabled: Local<Option<bool>>,
    mut cache: ResMut<TreeBranchColliderCache>,
) {
    if !context.configuration.tree_collisions_enabled {
        if *last_enabled != Some(false) {
            for root in &context.roots {
                for descendant in context.children.iter_descendants(root) {
                    let Ok((entity, name, _, has_collider)) = context.branch_nodes.get(descendant)
                    else {
                        continue;
                    };
                    if name.as_str() == TREE_BRANCH_NODE && has_collider.is_some() {
                        commands
                            .entity(entity)
                            .remove::<(TreeBranchCollider, Collider)>();
                    }
                }
                commands
                    .entity(root)
                    .remove::<(TreeBranchCollisionsPrepared, RigidBody)>();
            }
            *last_enabled = Some(false);
        }
        return;
    }

    *last_enabled = Some(true);
    for root in &context.unprepared_roots {
        for descendant in context.children.iter_descendants(root) {
            let Ok((entity, name, mesh_handle, has_collider)) =
                context.branch_nodes.get(descendant)
            else {
                continue;
            };
            if name.as_str() != TREE_BRANCH_NODE {
                continue;
            }
            if has_collider.is_some() {
                commands.entity(root).insert(TreeBranchCollisionsPrepared);
                break;
            }

            let mesh_id = mesh_handle.0.id();
            if cache.mesh != Some(mesh_id) {
                let Some(mesh) = context.meshes.get(&mesh_handle.0) else {
                    continue;
                };
                cache.mesh = Some(mesh_id);
                cache.collider = Collider::trimesh_from_mesh(mesh);
                if cache.collider.is_none() {
                    crate::logging::warning(
                        "trees",
                        "Could not create a branch collider from the tree GLB Mesh_0 mesh.",
                    );
                }
            }
            if let Some(collider) = &cache.collider {
                commands
                    .entity(root)
                    .insert((TreeBranchCollisionsPrepared, RigidBody::Static));
                commands
                    .entity(entity)
                    .insert((TreeBranchCollider, collider.clone()));
            } else {
                commands.entity(root).insert(TreeBranchCollisionsPrepared);
            }
            break;
        }
    }
}

/// Hide whole tree scenes outside active camera frustums without unloading
/// their colliders or disrupting the existing distance-based scene streaming.
fn update_tree_culling(
    configuration: Res<GameConfiguration>,
    cameras: Query<(&Frustum, &Camera), With<Camera3d>>,
    mut trees: Query<(&GlobalTransform, &mut Visibility), With<ProceduralTree>>,
) {
    let active_frustums: Vec<_> = cameras
        .iter()
        .filter(|(_, camera)| camera.is_active)
        .map(|(frustum, _)| frustum)
        .collect();

    for (transform, mut visibility) in &mut trees {
        let desired = if !configuration.tree_culling_enabled
            || active_frustums.is_empty()
            || tree_intersects_any_frustum(transform, &active_frustums)
        {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *visibility != desired {
            *visibility = desired;
        }
    }
}

fn tree_intersects_any_frustum(transform: &GlobalTransform, frustums: &[&Frustum]) -> bool {
    let (scale, _, translation) = transform.to_scale_rotation_translation();
    let scale = scale.abs().max_element();
    let bounds = Sphere {
        center: (translation + Vec3::Y * TREE_CULLING_CENTER_Y * scale).into(),
        radius: TREE_CULLING_RADIUS * scale,
    };
    frustums
        .iter()
        .any(|frustum| frustum.intersects_sphere(&bounds, true))
}

fn tree_placements(
    world: &GeneratedWorld,
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    player_position: Vec2,
    view_distance_m: u32,
    vary_scale: bool,
    mut road_avoidance: RoadAvoidance,
) -> BTreeMap<TreeCell, TreePlacement> {
    let (origin_x, origin_z) = world_center.world_origin_metres();
    let center_x = origin_x + 500.0;
    let center_z = origin_z + 500.0;
    let player_x = center_x + f64::from(player_position.x);
    let player_z = center_z + f64::from(player_position.y);
    let radius =
        f64::from(view_distance_m.clamp(TREE_VIEW_DISTANCE_MIN_M, TREE_VIEW_DISTANCE_MAX_M));
    let min_x = ((player_x - radius) / TREE_CELL_SIZE).floor() as i64 - 1;
    let max_x = ((player_x + radius) / TREE_CELL_SIZE).ceil() as i64 + 1;
    let min_z = ((player_z - radius) / TREE_CELL_SIZE).floor() as i64 - 1;
    let max_z = ((player_z + radius) / TREE_CELL_SIZE).ceil() as i64 + 1;
    let radius_squared = radius * radius;
    let mut placements = BTreeMap::new();

    for cell_z in min_z..=max_z {
        for cell_x in min_x..=max_x {
            let cell = TreeCell {
                x: cell_x,
                z: cell_z,
            };
            let hash = cell_hash(world.seed(), cell);
            let world_x = (cell_x as f64 + 0.15 + hash_unit(hash, 1) * 0.7) * TREE_CELL_SIZE;
            let world_z = (cell_z as f64 + 0.15 + hash_unit(hash, 2) * 0.7) * TREE_CELL_SIZE;
            let dx = world_x - player_x;
            let dz = world_z - player_z;
            if dx * dx + dz * dz > radius_squared {
                continue;
            }
            let Ok(chunk_coord) = ChunkCoord::from_world_position(world_x, world_z) else {
                continue;
            };
            let Some(chunk) = neighborhood.chunks.get(&chunk_coord) else {
                continue;
            };
            if road_avoidance.excludes(world, world_x, world_z, TREE_ROAD_CLEARANCE_M) {
                continue;
            }
            let Ok((local_x, local_z)) = ChunkCoord::local_position(world_x, world_z) else {
                continue;
            };
            let Ok(height) = chunk.sample_height(local_x, local_z) else {
                continue;
            };
            let [temperature, moisture] = world.climate(world_x, world_z, f64::from(height));
            let forest_cover = world.forest_cover(world_x, world_z);
            let slope = terrain_slope(neighborhood, world_x, world_z, height);
            if hash_unit(hash, 3) as f32
                >= tree_probability(temperature, moisture, height, forest_cover, slope)
            {
                continue;
            }

            let scale = if vary_scale {
                1.0 + ((hash_unit(hash, 4) as f32 * 2.0) - 1.0) * TREE_SCALE_VARIATION
            } else {
                1.0
            };
            let yaw = hash_unit(hash, 5) as f32 * std::f32::consts::TAU;
            placements.insert(
                cell,
                TreePlacement {
                    transform: Transform {
                        translation: Vec3::new(
                            (world_x - center_x) as f32,
                            height,
                            (world_z - center_z) as f32,
                        ),
                        rotation: Quat::from_rotation_y(yaw),
                        scale: Vec3::splat(scale),
                    },
                },
            );
        }
    }
    placements
}

fn bush_placements(
    world: &GeneratedWorld,
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    player_position: Vec2,
    view_distance_m: u32,
    mut road_avoidance: RoadAvoidance,
) -> BTreeMap<TreeCell, TreePlacement> {
    let (origin_x, origin_z) = world_center.world_origin_metres();
    let center_x = origin_x + 500.0;
    let center_z = origin_z + 500.0;
    let player_x = center_x + f64::from(player_position.x);
    let player_z = center_z + f64::from(player_position.y);
    let radius =
        f64::from(view_distance_m.clamp(TREE_VIEW_DISTANCE_MIN_M, TREE_VIEW_DISTANCE_MAX_M));
    let min_x = ((player_x - radius) / BUSH_CELL_SIZE).floor() as i64 - 1;
    let max_x = ((player_x + radius) / BUSH_CELL_SIZE).ceil() as i64 + 1;
    let min_z = ((player_z - radius) / BUSH_CELL_SIZE).floor() as i64 - 1;
    let max_z = ((player_z + radius) / BUSH_CELL_SIZE).ceil() as i64 + 1;
    let radius_squared = radius * radius;
    let mut placements = BTreeMap::new();

    for cell_z in min_z..=max_z {
        for cell_x in min_x..=max_x {
            let cell = TreeCell {
                x: cell_x,
                z: cell_z,
            };
            let hash = cell_hash(world.seed() ^ 0xb057_5eed, cell);
            let world_x = (cell_x as f64 + 0.15 + hash_unit(hash, 1) * 0.7) * BUSH_CELL_SIZE;
            let world_z = (cell_z as f64 + 0.15 + hash_unit(hash, 2) * 0.7) * BUSH_CELL_SIZE;
            let dx = world_x - player_x;
            let dz = world_z - player_z;
            if dx * dx + dz * dz > radius_squared {
                continue;
            }
            let Ok(chunk_coord) = ChunkCoord::from_world_position(world_x, world_z) else {
                continue;
            };
            let Some(chunk) = neighborhood.chunks.get(&chunk_coord) else {
                continue;
            };
            if road_avoidance.excludes(world, world_x, world_z, BUSH_ROAD_CLEARANCE_M) {
                continue;
            }
            let Ok((local_x, local_z)) = ChunkCoord::local_position(world_x, world_z) else {
                continue;
            };
            let Ok(height) = chunk.sample_height(local_x, local_z) else {
                continue;
            };
            let [temperature, moisture] = world.climate(world_x, world_z, f64::from(height));
            let forest_cover = world.forest_cover(world_x, world_z);
            let slope = terrain_slope(neighborhood, world_x, world_z, height);
            if hash_unit(hash, 3) as f32
                >= bush_probability(temperature, moisture, height, forest_cover, slope)
            {
                continue;
            }

            let yaw = hash_unit(hash, 4) as f32 * std::f32::consts::TAU;
            placements.insert(
                cell,
                TreePlacement {
                    transform: Transform {
                        translation: Vec3::new(
                            (world_x - center_x) as f32,
                            height,
                            (world_z - center_z) as f32,
                        ),
                        rotation: Quat::from_rotation_y(yaw),
                        scale: Vec3::ONE,
                    },
                },
            );
        }
    }
    placements
}

/// Estimate the local grade from loaded terrain, falling back to the inward
/// direction when a candidate is at the edge of the loaded neighbourhood.
fn terrain_slope(
    neighborhood: &WorldChunkNeighborhood,
    world_x: f64,
    world_z: f64,
    center_height: f32,
) -> f32 {
    let distance = VEGETATION_SLOPE_SAMPLE_DISTANCE_M;
    let axis_slope = |offset_x: f64, offset_z: f64| {
        sample_world_height(neighborhood, world_x + offset_x, world_z + offset_z)
            .map(|height| (height - center_height) / distance as f32)
            .or_else(|| {
                sample_world_height(neighborhood, world_x - offset_x, world_z - offset_z)
                    .map(|height| (center_height - height) / distance as f32)
            })
            .unwrap_or(0.0)
    };
    axis_slope(distance, 0.0).hypot(axis_slope(0.0, distance))
}

fn sample_world_height(
    neighborhood: &WorldChunkNeighborhood,
    world_x: f64,
    world_z: f64,
) -> Option<f32> {
    let coord = ChunkCoord::from_world_position(world_x, world_z).ok()?;
    let chunk = neighborhood.chunks.get(&coord)?;
    let (local_x, local_z) = ChunkCoord::local_position(world_x, world_z).ok()?;
    chunk.sample_height(local_x, local_z).ok()
}

fn terrain_density_factors(height: f32, slope: f32) -> (f32, f32) {
    let slope_amount = density_smoothstep(((slope - 0.02) / 0.38).clamp(0.0, 1.0));
    let slope_density = 0.85 + slope_amount * 0.5;
    let mid_elevation = ((height - 100.0) / 500.0).clamp(0.0, 1.0);
    let high_elevation = ((height - 1_400.0) / 1_100.0).clamp(0.0, 1.0);
    let elevation_density = 0.9 + mid_elevation * 0.1 - high_elevation * 0.55;
    (slope_density, elevation_density.max(0.0))
}

fn density_smoothstep(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

fn tree_probability(
    temperature: f32,
    moisture: f32,
    height: f32,
    forest_cover: f32,
    slope: f32,
) -> f32 {
    if temperature < 0.16 || moisture < 0.28 || height > 2_500.0 {
        return 0.0;
    }
    let moisture_density = ((moisture - 0.28) / 0.52).clamp(0.0, 1.0).powf(1.25);
    let warmth = ((temperature - 0.16) / 0.44).clamp(0.0, 1.0);
    let (slope_density, elevation_density) = terrain_density_factors(height, slope);
    let forest_factor = ((forest_cover - 0.48) / 0.24).clamp(0.0, 1.0);
    let forest_factor = forest_factor * forest_factor * (3.0 - 2.0 * forest_factor);
    let biome_density = 0.08 + forest_factor * 0.82;
    (moisture_density * warmth * elevation_density * slope_density * biome_density).clamp(0.0, 0.92)
}

fn bush_probability(
    temperature: f32,
    moisture: f32,
    height: f32,
    forest_cover: f32,
    slope: f32,
) -> f32 {
    if temperature < 0.1 || moisture < 0.25 || height > 2_700.0 {
        return 0.0;
    }
    let moisture_density = ((moisture - 0.25) / 0.55).clamp(0.0, 1.0);
    let warmth = ((temperature - 0.1) / 0.5).clamp(0.0, 1.0);
    let (slope_density, elevation_density) = terrain_density_factors(height, slope);
    let forest_factor = ((forest_cover - 0.42) / 0.3).clamp(0.0, 1.0);
    let forest_factor = forest_factor * forest_factor * (3.0 - 2.0 * forest_factor);
    let biome_density = 0.015 + forest_factor * 0.75;
    (moisture_density * warmth * elevation_density * slope_density * biome_density).clamp(0.0, 0.82)
}

fn cell_hash(seed: u32, cell: TreeCell) -> u64 {
    mix64(
        u64::from(seed)
            ^ (cell.x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (cell.z as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9),
    )
}

fn hash_unit(hash: u64, salt: u64) -> f64 {
    let bits = mix64(hash ^ salt.wrapping_mul(0x94d0_49bb_1331_11eb)) >> 11;
    bits as f64 / (1_u64 << 53) as f64
}

fn mix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use avian3d::prelude::{PhysicsPlugins, ShapeCastConfig, SpatialQuery, SpatialQueryFilter};
    use bevy::camera::{CameraProjection, PerspectiveProjection};
    use bevy::ecs::system::SystemState;
    use bevy::time::TimeUpdateStrategy;

    #[test]
    fn climate_keeps_trees_out_of_dry_cold_and_high_biomes() {
        assert_eq!(tree_probability(0.8, 0.2, 100.0, 1.0, 0.3), 0.0);
        assert_eq!(tree_probability(0.1, 0.8, 100.0, 1.0, 0.3), 0.0);
        assert_eq!(tree_probability(0.8, 0.8, 2_600.0, 1.0, 0.3), 0.0);
        assert!(tree_probability(0.8, 0.8, 800.0, 1.0, 0.2) > 0.8);
        assert!(
            tree_probability(0.8, 0.4, 800.0, 1.0, 0.2)
                < tree_probability(0.8, 0.8, 800.0, 1.0, 0.2)
        );
    }

    #[test]
    fn forests_are_dense_while_plains_keep_scattered_trees() {
        let plains = tree_probability(0.8, 0.8, 800.0, 0.0, 0.2);
        let forest = tree_probability(0.8, 0.8, 800.0, 1.0, 0.2);
        assert!(plains > 0.0 && plains < 0.1);
        assert!(forest > 0.8);
        assert!(forest > plains * 10.0);
    }

    #[test]
    fn bushes_are_sparse_on_plains_and_dense_in_forests() {
        assert_eq!(bush_probability(0.8, 0.2, 100.0, 1.0, 0.3), 0.0);
        assert_eq!(bush_probability(0.1, 0.8, 100.0, 1.0, 0.3), 0.0);
        assert_eq!(bush_probability(0.8, 0.8, 2_800.0, 1.0, 0.3), 0.0);
        let plains = bush_probability(0.8, 0.8, 800.0, 0.0, 0.2);
        let forest = bush_probability(0.8, 0.8, 800.0, 1.0, 0.2);
        assert!(plains > 0.0 && plains < 0.02);
        assert!(forest > 0.75);
        assert!(forest > plains * 30.0);
    }

    #[test]
    fn vegetation_density_favours_wet_mid_elevation_slopes() {
        let flat_tree = tree_probability(0.8, 0.8, 800.0, 1.0, 0.0);
        let hillside_tree = tree_probability(0.8, 0.8, 800.0, 1.0, 0.35);
        let peak_tree = tree_probability(0.8, 0.8, 2_300.0, 1.0, 0.35);
        assert!(hillside_tree > flat_tree);
        assert!(hillside_tree > peak_tree);

        let flat_bush = bush_probability(0.8, 0.8, 800.0, 1.0, 0.0);
        let hillside_bush = bush_probability(0.8, 0.8, 800.0, 1.0, 0.35);
        let peak_bush = bush_probability(0.8, 0.8, 2_600.0, 1.0, 0.35);
        assert!(hillside_bush > flat_bush);
        assert!(hillside_bush > peak_bush);
        assert!(
            tree_probability(0.8, 0.4, 800.0, 1.0, 0.35)
                < tree_probability(0.8, 0.8, 800.0, 1.0, 0.35)
        );
        assert!(
            bush_probability(0.8, 0.4, 800.0, 1.0, 0.35)
                < bush_probability(0.8, 0.8, 800.0, 1.0, 0.35)
        );
    }

    #[test]
    fn billboards_replace_models_only_beyond_the_configured_range() {
        let model_distance_squared = 150.0_f32.powi(2);
        assert!(!should_use_tree_billboard(
            true,
            model_distance_squared,
            model_distance_squared
        ));
        assert!(should_use_tree_billboard(
            true,
            151.0_f32.powi(2),
            model_distance_squared
        ));
        assert!(!should_use_tree_billboard(
            false,
            200.0_f32.powi(2),
            model_distance_squared
        ));
    }

    #[test]
    fn billboard_local_rotation_faces_the_focus_despite_tree_yaw() {
        let tree_rotation = Quat::from_rotation_y(0.7);
        let local_rotation = billboard_local_rotation(tree_rotation, Vec2::new(10.0, 0.0));
        let forward = tree_rotation * local_rotation * Vec3::Z;
        assert!((forward - Vec3::X).length() < 1e-5);
    }

    #[test]
    fn billboard_streaming_unloads_models_and_restores_them_inside_range() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(GameConfiguration {
                tree_billboards_enabled: true,
                tree_model_distance_m: 100,
                ..default()
            })
            .insert_resource(Driving::default())
            .insert_resource(TreeVisualAssets {
                scene: Handle::default(),
                billboard_mesh: Handle::default(),
                billboard_material: Handle::default(),
            })
            .init_resource::<TreePopulation>()
            .init_resource::<TreeBillboardUpdateState>()
            .add_systems(Update, update_tree_billboards);
        app.world_mut()
            .spawn((Player, Transform::default(), GlobalTransform::default()));
        let tree = app
            .world_mut()
            .spawn((ProceduralTree, Transform::from_xyz(200.0, 0.0, 0.0)))
            .id();
        let model = app
            .world_mut()
            .spawn((
                TreeModelVisual,
                WorldAssetRoot(Handle::default()),
                Transform::default(),
            ))
            .id();
        app.world_mut().entity_mut(tree).add_child(model);

        app.update();
        let children = app.world().get::<Children>(tree).unwrap();
        assert!(
            !children
                .iter()
                .any(|child| app.world().get::<TreeModelVisual>(child).is_some())
        );
        assert!(
            children
                .iter()
                .any(|child| app.world().get::<TreeBillboardVisual>(child).is_some())
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .tree_model_distance_m = 250;
        app.update();
        let children = app.world().get::<Children>(tree).unwrap();
        assert!(
            children
                .iter()
                .any(|child| app.world().get::<TreeModelVisual>(child).is_some())
        );
        assert!(
            !children
                .iter()
                .any(|child| app.world().get::<TreeBillboardVisual>(child).is_some())
        );
    }

    #[test]
    fn terrain_slope_samples_loaded_heights_and_falls_back_at_chunk_edges() {
        let coord = ChunkCoord::new(0, 0);
        let mut chunk = crate::world_chunks::WorldChunk::blank(coord, 1).unwrap();
        chunk.heights = vec![0.0, 200.0, 300.0, 500.0];
        let neighborhood = WorldChunkNeighborhood {
            center: coord,
            radius: 0,
            chunks: [(coord, chunk)].into_iter().collect(),
            warnings: Vec::new(),
        };
        let expected = 0.2_f32.hypot(0.3);
        assert!((terrain_slope(&neighborhood, 500.0, 500.0, 250.0) - expected).abs() < 1e-4);
        assert!((terrain_slope(&neighborhood, 990.0, 500.0, 348.0) - expected).abs() < 1e-4);
    }

    #[test]
    fn cell_placements_are_deterministic_and_scale_stays_within_five_percent() {
        let cell = TreeCell { x: -17, z: 42 };
        let hash = cell_hash(1337, cell);
        let repeated_hash = cell_hash(1337, cell);
        assert_eq!(hash, repeated_hash);
        let scale = 1.0 + ((hash_unit(hash, 4) as f32 * 2.0) - 1.0) * TREE_SCALE_VARIATION;
        assert!((0.95..=1.05).contains(&scale));
    }

    #[test]
    fn tree_culling_uses_the_camera_frustum_and_tree_bounds() {
        let camera_transform = GlobalTransform::from(Transform::from_xyz(0.0, 10.0, 0.0));
        let frustum = PerspectiveProjection::default().compute_frustum(&camera_transform);
        let frustums = [&frustum];
        let on_screen = GlobalTransform::from(Transform::from_xyz(0.0, 0.0, -20.0));
        let off_screen = GlobalTransform::from(Transform::from_xyz(100.0, 0.0, -20.0));

        assert!(tree_intersects_any_frustum(&on_screen, &frustums));
        assert!(!tree_intersects_any_frustum(&off_screen, &frustums));
    }

    #[test]
    fn tree_culling_hides_off_screen_trees_and_can_be_disabled() {
        let camera_transform = GlobalTransform::from(Transform::from_xyz(0.0, 10.0, 0.0));
        let frustum = PerspectiveProjection::default().compute_frustum(&camera_transform);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(GameConfiguration::default())
            .add_systems(Update, update_tree_culling);
        let camera = app.world_mut().spawn((Camera3d::default(), frustum)).id();
        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = true;
        let tree = app
            .world_mut()
            .spawn((
                ProceduralTree,
                GlobalTransform::from(Transform::from_xyz(100.0, 0.0, -20.0)),
                Visibility::Visible,
            ))
            .id();

        app.update();
        assert_eq!(
            app.world().get::<Visibility>(tree),
            Some(&Visibility::Hidden)
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .tree_culling_enabled = false;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(tree),
            Some(&Visibility::Visible)
        );
    }

    #[test]
    fn disabling_bushes_hides_them_without_despawning_them() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(GameConfiguration::default())
            .add_systems(Update, update_bush_visibility);
        let bush = app
            .world_mut()
            .spawn((ProceduralBush, Visibility::Hidden))
            .id();

        app.update();
        assert_eq!(
            app.world().get::<Visibility>(bush),
            Some(&Visibility::Visible)
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .bushes_enabled = false;
        app.update();
        assert!(app.world().get_entity(bush).is_ok());
        assert_eq!(
            app.world().get::<Visibility>(bush),
            Some(&Visibility::Hidden)
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .bushes_enabled = true;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(bush),
            Some(&Visibility::Visible)
        );
    }

    #[test]
    fn default_procedural_world_places_trees_near_the_start() {
        let world = GeneratedWorld::parse(include_str!("../../data/world3d.xml")).unwrap();
        let mut chunks = BTreeMap::new();
        for z in -1..=1 {
            for x in -1..=1 {
                let coord = ChunkCoord::new(x, z);
                chunks.insert(coord, world.generate(coord).unwrap());
            }
        }
        let neighborhood = WorldChunkNeighborhood {
            center: ChunkCoord::new(0, 0),
            radius: 1,
            chunks,
            warnings: Vec::new(),
        };
        let road_types = RoadTypes::fallback();
        let mut road_cache = VegetationRoadCache::default();
        let placements = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            true,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert!(
            placements.len() >= 40,
            "expected many nearby trees, got {}",
            placements.len()
        );
        let (origin_x, origin_z) = ChunkCoord::new(0, 0).world_origin_metres();
        assert!(placements.values().all(|tree| {
            let world_x = origin_x + 500.0 + f64::from(tree.transform.translation.x);
            let world_z = origin_z + 500.0 + f64::from(tree.transform.translation.z);
            (0.95..=1.05).contains(&tree.transform.scale.x)
                && tree
                    .transform
                    .translation
                    .x
                    .hypot(tree.transform.translation.z)
                    <= 300.0
                && !road_cache.is_near_road(
                    &world,
                    &road_types,
                    world_x,
                    world_z,
                    TREE_ROAD_CLEARANCE_M,
                )
        }));
        let bushes = bush_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert!(!bushes.is_empty(), "expected bushes near the starting area");
        let repeated_bushes = bush_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert_eq!(bushes.len(), repeated_bushes.len());
        assert!(bushes.iter().all(|(cell, bush)| {
            repeated_bushes.get(cell).is_some_and(|repeated| {
                let world_x = origin_x + 500.0 + f64::from(bush.transform.translation.x);
                let world_z = origin_z + 500.0 + f64::from(bush.transform.translation.z);
                repeated.transform == bush.transform
                    && bush
                        .transform
                        .translation
                        .x
                        .hypot(bush.transform.translation.z)
                        <= 300.0
                    && !road_cache.is_near_road(
                        &world,
                        &road_types,
                        world_x,
                        world_z,
                        BUSH_ROAD_CLEARANCE_M,
                    )
            })
        }));
        let fixed_scale = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            false,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert!(fixed_scale
            .values()
            .all(|tree| tree.transform.scale == Vec3::ONE));
    }

    #[test]
    fn trees_and_bushes_reject_candidates_inside_road_clearance() {
        let world = GeneratedWorld::parse(include_str!("../../data/world3d.xml")).unwrap();
        let mut chunks = BTreeMap::new();
        for z in -1..=1 {
            for x in -1..=1 {
                let coord = ChunkCoord::new(x, z);
                chunks.insert(coord, world.generate(coord).unwrap());
            }
        }
        let neighborhood = WorldChunkNeighborhood {
            center: ChunkCoord::new(0, 0),
            radius: 1,
            chunks,
            warnings: Vec::new(),
        };
        let road_types = RoadTypes::fallback();
        let mut empty_cache = VegetationRoadCache::default();
        let tree_candidates = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            true,
            RoadAvoidance {
                road_types: None,
                cache: &mut empty_cache,
            },
        );
        let bush_candidates = bush_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            RoadAvoidance {
                road_types: None,
                cache: &mut empty_cache,
            },
        );
        let (origin_x, origin_z) = ChunkCoord::new(0, 0).world_origin_metres();
        let region_size = world_roads::traffic_region_size(&road_types).unwrap();
        let mut road_cache = VegetationRoadCache {
            seed: Some(world.seed()),
            regions: BTreeMap::new(),
        };
        let add_test_road =
            |cache: &mut VegetationRoadCache, x: f64, z: f64, offset: f64, radius: f64| {
                let region = (
                    (x / region_size).floor() as i64,
                    (z / region_size).floor() as i64,
                );
                cache
                    .regions
                    .entry(region)
                    .or_default()
                    .push(RoadClearanceSegment {
                        start: DVec2::new(x + offset, z),
                        end: DVec2::new(x + offset, z),
                        clearance_radius: radius,
                    });
            };
        let (tree_cell, tree) = tree_candidates.first_key_value().unwrap();
        let tree_x = origin_x + 500.0 + f64::from(tree.transform.translation.x);
        let tree_z = origin_z + 500.0 + f64::from(tree.transform.translation.z);
        let tree_region = (
            (tree_x / region_size).floor() as i64,
            (tree_z / region_size).floor() as i64,
        );
        let tree_road = road_types.for_region(world.seed(), tree_region.0, tree_region.1);
        let tree_half_width = f64::from(tree_road.width) * 0.5;
        add_test_road(
            &mut road_cache,
            tree_x,
            tree_z,
            tree_half_width + TREE_ROAD_CLEARANCE_M + 0.5,
            tree_half_width + f64::from(tree_road.shoulder_width),
        );
        let filtered_trees = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            true,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert!(!filtered_trees.contains_key(tree_cell));

        let (bush_cell, bush) = bush_candidates.first_key_value().unwrap();
        let bush_x = origin_x + 500.0 + f64::from(bush.transform.translation.x);
        let bush_z = origin_z + 500.0 + f64::from(bush.transform.translation.z);
        let bush_region = (
            (bush_x / region_size).floor() as i64,
            (bush_z / region_size).floor() as i64,
        );
        let bush_road = road_types.for_region(world.seed(), bush_region.0, bush_region.1);
        let bush_half_width = f64::from(bush_road.width) * 0.5;
        add_test_road(
            &mut road_cache,
            bush_x,
            bush_z,
            bush_half_width + BUSH_ROAD_CLEARANCE_M + 0.5,
            bush_half_width + f64::from(bush_road.shoulder_width),
        );
        let filtered_bushes = bush_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            RoadAvoidance {
                road_types: Some(&road_types),
                cache: &mut road_cache,
            },
        );
        assert!(!filtered_bushes.contains_key(bush_cell));
    }

    #[test]
    fn tree_collision_toggle_only_adds_a_collider_to_mesh_0() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(GameConfiguration::default())
            .init_resource::<TreeBranchColliderCache>()
            .add_systems(Update, update_tree_branch_collisions);
        let branch_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(1.0, 3.0, 1.0)));
        let leaf_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(4.0, 4.0, 4.0)));
        let root = app.world_mut().spawn(ProceduralTree).id();
        let branches = app
            .world_mut()
            .spawn((Name::new(TREE_BRANCH_NODE), Mesh3d(branch_mesh)))
            .id();
        let leaves = app
            .world_mut()
            .spawn((Name::new("Mesh_1"), Mesh3d(leaf_mesh)))
            .id();
        app.world_mut()
            .entity_mut(root)
            .add_children(&[branches, leaves]);

        app.update();
        assert!(app.world().get::<Collider>(branches).is_some());
        assert!(app.world().get::<RigidBody>(branches).is_none());
        assert!(app.world().get::<RigidBody>(root).is_some());
        assert!(
            app.world()
                .get::<TreeBranchCollisionsPrepared>(root)
                .is_some()
        );
        assert!(app.world().get::<Collider>(leaves).is_none());

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .tree_collisions_enabled = false;
        app.update();
        assert!(app.world().get::<Collider>(branches).is_none());
        assert!(app.world().get::<RigidBody>(root).is_none());
        assert!(
            app.world()
                .get::<TreeBranchCollisionsPrepared>(root)
                .is_none()
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .tree_collisions_enabled = true;
        app.update();
        assert!(app.world().get::<Collider>(branches).is_some());
        assert!(
            app.world()
                .get::<TreeBranchCollisionsPrepared>(root)
                .is_some()
        );
    }

    #[test]
    fn tree_branch_collider_is_visible_to_physics_queries() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )))
        .insert_resource(GameConfiguration::default())
        .init_resource::<TreeBranchColliderCache>()
        .add_systems(Update, update_tree_branch_collisions);
        let branch_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(1.0, 3.0, 1.0)));
        let root = app
            .world_mut()
            .spawn((ProceduralTree, Transform::from_scale(Vec3::splat(1.05))))
            .id();
        let scene_root = app.world_mut().spawn(Transform::default()).id();
        let branch = app
            .world_mut()
            .spawn((
                Name::new(TREE_BRANCH_NODE),
                Mesh3d(branch_mesh),
                Transform::from_xyz(0.0, 2.0, 0.0).with_scale(Vec3::splat(0.167)),
            ))
            .id();
        app.world_mut().entity_mut(root).add_child(scene_root);
        app.world_mut().entity_mut(scene_root).add_child(branch);

        app.finish();
        app.cleanup();
        for _ in 0..10 {
            app.update();
        }

        let mut state: SystemState<SpatialQuery> = SystemState::new(app.world_mut());
        let spatial = state.get(app.world()).unwrap();
        let player_capsule =
            Collider::capsule(crate::player::BODY_RADIUS, crate::player::BODY_LENGTH);
        let hit = spatial.cast_shape(
            &player_capsule,
            Vec3::new(-2.0, 2.1, 0.0),
            Quat::IDENTITY,
            Dir3::X,
            &ShapeCastConfig::from_max_distance(4.0),
            &SpatialQueryFilter::default(),
        );
        assert_eq!(hit.map(|hit| hit.entity), Some(branch));
    }
}
