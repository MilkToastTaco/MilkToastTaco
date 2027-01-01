//! Seeded roadside depots and their on-foot terminal interaction.

use std::collections::BTreeMap;

use avian3d::prelude::{ColliderConstructor, ColliderConstructorHierarchy, RigidBody};
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::editor::EditorState;
use crate::gamepad_input;
use crate::generated_world::ActiveGeneratedWorld;
use crate::inventory::{InventoryMenu, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::player::{FollowCamera, Player, UiKeyboardBlocked};
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::vehicle::Driving;
use crate::vehicle_menu::VehicleMenu;
use crate::world_chunks::{ChunkCoord, WorldChunkNeighborhood, CHUNK_SIZE_METRES};
use crate::world_roads::{self, RoadTypes};
use crate::world_terrain::WorldTerrainSettings;

const DEPOT_MODEL: &str = "3D/misc/mtt_pickup_depot1.glb";
const DEPOT_VIEW_DISTANCE_M: f64 = 2_500.0;
const DEPOT_REFRESH_DISTANCE_M: f32 = 100.0;
const DEPOT_HALF_WIDTH_M: f64 = 9.0;
const DEPOT_HALF_LENGTH_M: f64 = 10.0;
const DEPOT_FOUNDATION_SINK_M: f32 = 1.0;
const DEPOT_MAX_HEIGHT_VARIATION_M: f32 = 4.0;
const DEPOT_MAX_GRADE: f32 = 0.22;
const DEPOT_TERRAIN_STEPS: usize = 4;
const DEPOT_TERMINAL_REACH_M: f32 = 4.5;
const DEPOT_TERMINAL_TARGET_RADIUS_M: f32 = 0.75;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct DepotSiteKey {
    road_type: String,
    region_x: i64,
    region_z: i64,
}

#[derive(Clone, Copy, Debug)]
struct DepotPlacement {
    position: DVec2,
    yaw: f32,
}

#[derive(Component)]
struct ProceduralDepot {
    number: u64,
}

#[derive(Component)]
pub(crate) struct DepotTerminal {
    pub(crate) number: u64,
}

/// Named GLB marker reserved for future delivery and cargo placement.
#[derive(Component)]
pub(crate) struct PickupSpawnArea;

#[derive(Resource, Default)]
pub(crate) struct DepotTerminalMenu {
    pub(crate) number: Option<u64>,
}

impl DepotTerminalMenu {
    pub(crate) fn is_open(&self) -> bool {
        self.number.is_some()
    }
}

#[derive(Resource, Default)]
struct DepotInteractionTarget(Option<Entity>);

#[derive(Resource)]
struct DepotVisualAssets {
    scene: Handle<WorldAsset>,
}

#[derive(Resource, Default)]
struct DepotPopulation {
    seed: Option<u32>,
    next_number: u64,
    site_cache: BTreeMap<DepotSiteKey, Option<DepotPlacement>>,
    numbers: BTreeMap<DepotSiteKey, u64>,
    entities: BTreeMap<DepotSiteKey, Entity>,
    last_player_position: Option<Vec2>,
    last_loaded_chunks: Vec<ChunkCoord>,
}

#[derive(SystemParam)]
struct DepotInputBlockers<'w> {
    editor: Option<Res<'w, EditorState>>,
    inventory: Option<Res<'w, InventoryMenu>>,
    radial: Option<Res<'w, RadialMenu>>,
    keyboard_blocked: Option<Res<'w, UiKeyboardBlocked>>,
    shop: Option<Res<'w, ShopMenu>>,
    job_board: Option<Res<'w, JobBoardMenu>>,
    vehicle_menu: Option<Res<'w, VehicleMenu>>,
    walkie_talkie: Option<Res<'w, WalkieTalkieState>>,
}

#[derive(SystemParam)]
struct DepotInteractionControls<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    gamepads: Query<'w, 's, &'static Gamepad>,
    blockers: DepotInputBlockers<'w>,
}

impl DepotInputBlockers<'_> {
    fn is_blocked(&self) -> bool {
        self.editor.as_ref().is_some_and(|menu| menu.open)
            || self.inventory.as_ref().is_some_and(|menu| menu.open)
            || self.radial.as_ref().is_some_and(|menu| menu.open)
            || self
                .keyboard_blocked
                .as_ref()
                .is_some_and(|blocked| blocked.0)
            || self.shop.as_ref().is_some_and(|menu| menu.open)
            || self.job_board.as_ref().is_some_and(|menu| menu.open)
            || self.vehicle_menu.as_ref().is_some_and(|menu| menu.open)
            || self.walkie_talkie.as_ref().is_some_and(|menu| menu.open)
    }
}

/// Spawns depots only for seeded expandable worlds; the shared menu resource
/// exists in authored-map and multiplayer-client sessions as well.
pub(crate) struct DepotsPlugin;

impl Plugin for DepotsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DepotTerminalMenu>()
            .init_resource::<DepotInteractionTarget>();
        let generated_world = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .is_some_and(|settings| settings.enabled && settings.procedural);
        if !generated_world {
            return;
        }
        app.init_resource::<DepotPopulation>()
            .add_systems(Startup, load_depot_scene)
            .add_systems(
                Update,
                (
                    update_procedural_depots,
                    register_depot_scene_markers,
                    update_depot_terminal_target,
                )
                    .chain()
                    .before(crate::vehicle::interact_vehicle),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (draw_depot_terminal, draw_depot_interaction_hint),
            );
    }
}

fn load_depot_scene(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.insert_resource(DepotVisualAssets {
        scene: asset_server.load(GltfAssetLabel::Scene(0).from_asset(DEPOT_MODEL)),
    });
}

/// Generate stable site choices per road region and keep visible scenes near
/// the player while retaining each site's assigned number during streaming.
#[allow(clippy::too_many_arguments)]
fn update_procedural_depots(
    mut commands: Commands,
    settings: Res<WorldTerrainSettings>,
    active_world: Res<ActiveGeneratedWorld>,
    road_types: Res<RoadTypes>,
    neighborhood: Res<WorldChunkNeighborhood>,
    driving: Res<Driving>,
    players: Query<&Transform, (With<Player>, Without<ProceduralDepot>)>,
    transforms: Query<&Transform, (Without<Player>, Without<ProceduralDepot>)>,
    mut population: ResMut<DepotPopulation>,
    assets: Res<DepotVisualAssets>,
    mut depot_transforms: Query<&mut Transform, With<ProceduralDepot>>,
) {
    let Some(world) = active_world.0.as_ref() else {
        return;
    };
    let position = driving
        .vehicle
        .and_then(|entity| transforms.get(entity).ok())
        .or_else(|| players.iter().next());
    let Some(position) = position else {
        return;
    };
    let player_position = Vec2::new(position.translation.x, position.translation.z);
    let loaded_chunks = neighborhood.chunks.keys().copied().collect::<Vec<_>>();
    if population.seed != Some(world.seed()) {
        for entity in population.entities.values() {
            commands.entity(*entity).despawn();
        }
        population.seed = Some(world.seed());
        population.next_number = 1;
        population.site_cache.clear();
        population.numbers.clear();
        population.entities.clear();
        population.last_player_position = None;
        population.last_loaded_chunks.clear();
    }
    let refresh = population.last_player_position.is_none_or(|last| {
        player_position.distance_squared(last) >= DEPOT_REFRESH_DISTANCE_M.powi(2)
    }) || population.last_loaded_chunks != loaded_chunks;
    if !refresh {
        return;
    }

    let center_x = settings.center.world_origin_metres().0 + CHUNK_SIZE_METRES * 0.5;
    let center_z = settings.center.world_origin_metres().1 + CHUNK_SIZE_METRES * 0.5;
    let player_x = center_x + f64::from(player_position.x);
    let player_z = center_z + f64::from(player_position.y);
    let search_radius = DEPOT_VIEW_DISTANCE_M + 60.0;

    for road_type in road_types.values() {
        let region_size = f64::from(road_type.region_chunks) * CHUNK_SIZE_METRES;
        let min_region_x = ((player_x - search_radius) / region_size).floor() as i64;
        let max_region_x = ((player_x + search_radius) / region_size).floor() as i64;
        let min_region_z = ((player_z - search_radius) / region_size).floor() as i64;
        let max_region_z = ((player_z + search_radius) / region_size).floor() as i64;
        for region_z in min_region_z..=max_region_z {
            for region_x in min_region_x..=max_region_x {
                let key = DepotSiteKey {
                    road_type: road_type.id.clone(),
                    region_x,
                    region_z,
                };
                if population.site_cache.contains_key(&key) {
                    continue;
                }
                let candidates =
                    world_roads::roadside_depot_candidates(world, road_type, region_x, region_z);
                let site = candidates.into_iter().find(|candidate| {
                    candidate.road_edge_distance_m <= 50.0
                        && depot_ground_profile(candidate.position, candidate.yaw, |x, z| {
                            Some(world.height(x, z) as f32)
                        })
                        .is_some()
                });
                population.site_cache.insert(
                    key,
                    site.map(|candidate| DepotPlacement {
                        position: candidate.position,
                        yaw: candidate.yaw,
                    }),
                );
            }
        }
    }

    let visible_radius = DEPOT_VIEW_DISTANCE_M as f32;
    let mut desired = BTreeMap::<DepotSiteKey, (DepotPlacement, f32)>::new();
    for (key, site) in &population.site_cache {
        let Some(site) = site else {
            continue;
        };
        let dx = site.position.x - player_x;
        let dz = site.position.y - player_z;
        if dx * dx + dz * dz > f64::from(visible_radius).powi(2) {
            continue;
        }
        let Some(ground) = depot_ground_profile(site.position, site.yaw, |x, z| {
            neighborhood.sample_render_height((x - center_x) as f32, (z - center_z) as f32)
        }) else {
            continue;
        };
        desired.insert(key.clone(), (*site, ground - DEPOT_FOUNDATION_SINK_M));
    }

    // Assign numbers in nearest-first order when sites first become available.
    let mut new_sites = desired
        .keys()
        .filter(|key| !population.numbers.contains_key(*key))
        .cloned()
        .collect::<Vec<_>>();
    new_sites.sort_by(|left, right| {
        let left_position = population.site_cache[left].as_ref().unwrap().position;
        let right_position = population.site_cache[right].as_ref().unwrap().position;
        let left_distance = left_position.distance(DVec2::new(player_x, player_z));
        let right_distance = right_position.distance(DVec2::new(player_x, player_z));
        left_distance
            .total_cmp(&right_distance)
            .then_with(|| left.cmp(right))
    });
    for key in new_sites {
        let number = population.next_number;
        population.next_number = population.next_number.saturating_add(1);
        population.numbers.insert(key, number);
    }

    population.entities.retain(|key, entity| {
        if desired.contains_key(key) {
            true
        } else {
            commands.entity(*entity).despawn();
            false
        }
    });
    for (key, (site, ground)) in desired {
        let number = population.numbers[&key];
        let translation = Vec3::new(
            (site.position.x - center_x) as f32,
            ground,
            (site.position.y - center_z) as f32,
        );
        let transform = Transform {
            translation,
            rotation: Quat::from_rotation_y(site.yaw),
            scale: Vec3::ONE,
        };
        if let Some(entity) = population.entities.get(&key).copied() {
            if let Ok(mut current) = depot_transforms.get_mut(entity) {
                *current = transform;
            }
            continue;
        }
        let entity = commands
            .spawn((
                ProceduralDepot { number },
                Name::new(format!("Depot #{number}")),
                RigidBody::Static,
                transform,
                Visibility::Visible,
            ))
            .id();
        commands.entity(entity).with_children(|parent| {
            parent.spawn((
                WorldAssetRoot(assets.scene.clone()),
                depot_collider_hierarchy(),
                Transform::default(),
                Visibility::Visible,
            ));
        });
        population.entities.insert(key, entity);
    }
    population.last_player_position = Some(player_position);
    population.last_loaded_chunks = loaded_chunks;
}

fn depot_collider_hierarchy() -> ColliderConstructorHierarchy {
    ColliderConstructorHierarchy::new(None)
        .with_constructor_for_name("foundation", ColliderConstructor::ConvexHullFromMesh)
}

/// Sample the full footprint, rejecting steep sites while allowing the
/// tall foundation to absorb a modest height difference.
fn depot_ground_profile(
    position: DVec2,
    yaw: f32,
    mut sample_height: impl FnMut(f64, f64) -> Option<f32>,
) -> Option<f32> {
    let center_height = sample_height(position.x, position.y)?;
    let (sin, cos) = yaw.sin_cos();
    let mut heights = [[0.0_f32; DEPOT_TERRAIN_STEPS + 1]; DEPOT_TERRAIN_STEPS + 1];
    let x_step = DEPOT_HALF_WIDTH_M * 2.0 / DEPOT_TERRAIN_STEPS as f64;
    let z_step = DEPOT_HALF_LENGTH_M * 2.0 / DEPOT_TERRAIN_STEPS as f64;
    let mut minimum = f32::INFINITY;
    let mut maximum = f32::NEG_INFINITY;
    let mut maximum_grade = 0.0_f32;

    for (iz, row) in heights.iter_mut().enumerate() {
        let local_z = -DEPOT_HALF_LENGTH_M + iz as f64 * z_step;
        for (ix, height) in row.iter_mut().enumerate() {
            let local_x = -DEPOT_HALF_WIDTH_M + ix as f64 * x_step;
            let world_x = position.x + f64::from(cos) * local_x + f64::from(sin) * local_z;
            let world_z = position.y - f64::from(sin) * local_x + f64::from(cos) * local_z;
            let value = sample_height(world_x, world_z)?;
            *height = value;
            minimum = minimum.min(value);
            maximum = maximum.max(value);
        }
    }

    for row in &heights {
        for pair in row.windows(2) {
            maximum_grade = maximum_grade.max((pair[1] - pair[0]).abs() / x_step as f32);
        }
    }
    for (lower_row, upper_row) in heights.iter().zip(heights.iter().skip(1)) {
        for (&lower, &upper) in lower_row.iter().zip(upper_row) {
            maximum_grade = maximum_grade.max((upper - lower).abs() / z_step as f32);
        }
    }
    if maximum - minimum > DEPOT_MAX_HEIGHT_VARIATION_M || maximum_grade > DEPOT_MAX_GRADE {
        return None;
    }
    Some(center_height)
}

type DepotMarkerNode<'a> = (
    Option<&'a Name>,
    Option<&'a Children>,
    Option<&'a DepotTerminal>,
    Option<&'a PickupSpawnArea>,
);

/// Attach semantic tags to the named empty-area and terminal nodes in the GLB.
fn register_depot_scene_markers(
    mut commands: Commands,
    depots: Query<(&ProceduralDepot, &Children)>,
    nodes: Query<DepotMarkerNode<'_>>,
) {
    for (depot, children) in &depots {
        let mut pending = children.iter().collect::<Vec<_>>();
        while let Some(entity) = pending.pop() {
            let Ok((name, children, terminal, spawn_area)) = nodes.get(entity) else {
                continue;
            };
            if name.is_some_and(|name| name.as_str() == "depot_terminal") && terminal.is_none() {
                commands.entity(entity).insert(DepotTerminal {
                    number: depot.number,
                });
            } else if name.is_some_and(|name| name.as_str() == "pickup_spawn_area")
                && spawn_area.is_none()
            {
                commands.entity(entity).insert(PickupSpawnArea);
            }
            if let Some(children) = children {
                pending.extend(children.iter());
            }
        }
    }
}

/// Require the on-foot camera to aim at a nearby terminal before F/X opens it.
fn update_depot_terminal_target(
    controls: DepotInteractionControls,
    driving: Res<Driving>,
    players: Query<&Transform, With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    terminals: Query<(Entity, &DepotTerminal, &GlobalTransform)>,
    mut target: ResMut<DepotInteractionTarget>,
    mut menu: ResMut<DepotTerminalMenu>,
) {
    target.0 = None;
    if menu.is_open() || driving.vehicle.is_some() || controls.blockers.is_blocked() {
        return;
    }
    let (Ok(player), Ok(camera)) = (players.single(), cameras.single()) else {
        return;
    };
    let direction = camera.forward().as_vec3().normalize_or_zero();
    if direction == Vec3::ZERO {
        return;
    }
    let max_ray_distance = DEPOT_TERMINAL_REACH_M + camera.translation.distance(player.translation);
    let closest = terminals
        .iter()
        .filter_map(|(entity, terminal, transform)| {
            let terminal_position = transform.translation();
            if terminal_position.distance(player.translation) > DEPOT_TERMINAL_REACH_M {
                return None;
            }
            ray_sphere_distance(
                camera.translation,
                direction,
                terminal_position,
                DEPOT_TERMINAL_TARGET_RADIUS_M,
            )
            .filter(|distance| *distance <= max_ray_distance)
            .map(|distance| (distance, entity, terminal.number))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0));
    let Some((_, entity, number)) = closest else {
        return;
    };
    target.0 = Some(entity);
    if controls.keys.just_pressed(KeyCode::KeyF)
        || gamepad_input::button_just_pressed(&controls.gamepads, GamepadButton::West)
    {
        menu.number = Some(number);
    }
}

fn ray_sphere_distance(origin: Vec3, direction: Vec3, center: Vec3, radius: f32) -> Option<f32> {
    let toward_center = center - origin;
    let distance_along_ray = toward_center.dot(direction);
    if distance_along_ray < 0.0 {
        return None;
    }
    let closest = origin + direction * distance_along_ray;
    (closest.distance_squared(center) <= radius * radius).then_some(distance_along_ray)
}

fn draw_depot_terminal(mut contexts: EguiContexts, mut menu: ResMut<DepotTerminalMenu>) {
    let Some(number) = menu.number else {
        return;
    };
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    let mut open = true;
    egui::Window::new("Depot Terminal")
        .id(egui::Id::new("mtt_game3d_depot_terminal"))
        .default_pos([48.0, 100.0])
        .default_width(320.0)
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(context, |ui| {
            ui.heading(format!("Depot #{number}"));
            ui.separator();
            ui.label("There are no orders to accept here yet.");
        });
    if !open {
        menu.number = None;
    }
}

fn draw_depot_interaction_hint(
    mut contexts: EguiContexts,
    target: Res<DepotInteractionTarget>,
    menu: Res<DepotTerminalMenu>,
) {
    if target.0.is_none() || menu.is_open() {
        return;
    }
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    let center = context.content_rect().center();
    context
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("mtt_game3d_depot_hint"),
        ))
        .text(
            center + egui::vec2(0.0, 22.0),
            egui::Align2::CENTER_TOP,
            "F / X: Depot Terminal",
            egui::FontId::proportional(16.0),
            egui::Color32::WHITE,
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_ray_only_hits_ahead_and_inside_the_target_radius() {
        assert_eq!(
            ray_sphere_distance(Vec3::ZERO, Vec3::Z, Vec3::new(0.0, 0.0, 5.0), 1.0),
            Some(5.0)
        );
        assert_eq!(
            ray_sphere_distance(Vec3::ZERO, Vec3::Z, Vec3::new(2.0, 0.0, 5.0), 1.0),
            None
        );
        assert_eq!(
            ray_sphere_distance(Vec3::ZERO, Vec3::Z, Vec3::new(0.0, 0.0, -5.0), 1.0),
            None
        );
    }

    #[test]
    fn depot_footprint_accepts_gentle_grade_and_rejects_steep_ground() {
        let gentle = depot_ground_profile(DVec2::ZERO, 0.0, |x, _| Some((x * 0.1) as f32));
        assert!(gentle.is_some());
        let steep = depot_ground_profile(DVec2::ZERO, 0.0, |x, _| Some((x * 0.35) as f32));
        assert!(steep.is_none());
    }

    #[test]
    fn depot_collider_uses_only_the_foundation_mesh_as_a_convex_hull() {
        let hierarchy = depot_collider_hierarchy();
        assert!(hierarchy.default_constructor.is_none());
        assert_eq!(hierarchy.config.len(), 1);
        assert!(matches!(
            hierarchy
                .config
                .get("foundation")
                .and_then(Option::as_ref)
                .and_then(|config| config.constructor.as_ref()),
            Some(ColliderConstructor::ConvexHullFromMesh)
        ));
    }
}
