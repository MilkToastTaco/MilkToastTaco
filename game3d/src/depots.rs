//! Seeded roadside depots and their on-foot terminal interaction.

use std::collections::BTreeMap;

use avian3d::prelude::{Collider, ColliderConstructor, RigidBody};
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::editor::EditorState;
use crate::gamepad_input;
use crate::generated_world::ActiveGeneratedWorld;
use crate::inventory::{FuelBowserDefinition, InventoryMenu, ItemCatalog, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::player::{FollowCamera, Player, UiKeyboardBlocked};
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::vehicle::Driving;
use crate::vehicle_menu::VehicleMenu;
use crate::world_chunks::{CHUNK_SIZE_METRES, ChunkCoord, WorldChunkNeighborhood};
use crate::world_roads::{self, RoadTypes};
use crate::world_terrain::WorldTerrainSettings;

const DEPOT_MODEL: &str = "3D/misc/mtt_pickup_depot1.glb";
const DEPOT_DIESEL_BOWSER_ITEM_ID: i32 = 9020;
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

#[derive(Component)]
struct DepotFoundationColliderRequested;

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
                    bind_depot_bowser_definition,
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

/// Reuse the item catalog's fueling settings for the generated depot bowser.
fn bind_depot_bowser_definition(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    depots: Query<Entity, (With<ProceduralDepot>, Without<FuelBowserDefinition>)>,
    mut warned_missing_definition: Local<bool>,
) {
    let Some(catalog) = catalog else {
        return;
    };
    let Some(definition) = catalog
        .get(DEPOT_DIESEL_BOWSER_ITEM_ID)
        .and_then(|item| item.fuel_bowser.as_ref())
    else {
        if !*warned_missing_definition && !depots.is_empty() {
            crate::logging::warning(
                "depots",
                "Generated pickup depots have no valid diesel bowser item definition",
            );
            *warned_missing_definition = true;
        }
        return;
    };
    for depot in &depots {
        commands.entity(depot).insert(definition.clone());
    }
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
                if road_types.for_region(world.seed(), region_x, region_z).id != road_type.id {
                    population.site_cache.insert(key, None);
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
                crate::world_interaction::NetworkObjectId(depot_network_id(world.seed(), &key)),
                Name::new(format!("Depot #{number}")),
                RigidBody::Static,
                transform,
                Visibility::Visible,
            ))
            .id();
        commands.entity(entity).with_children(|parent| {
            parent.spawn((
                WorldAssetRoot(assets.scene.clone()),
                Transform::default(),
                Visibility::Visible,
            ));
        });
        population.entities.insert(key, entity);
    }
    population.last_player_position = Some(player_position);
    population.last_loaded_chunks = loaded_chunks;
}

/// Stable depot IDs let each LAN peer resolve the matching locally generated nozzle.
fn depot_network_id(seed: u32, key: &DepotSiteKey) -> uuid::Uuid {
    let mut first = 0xcbf2_9ce4_8422_2325_u64;
    let mut second = 0x8422_2325_cbf2_9ce4_u64;
    for byte in seed
        .to_le_bytes()
        .into_iter()
        .chain(key.region_x.to_le_bytes())
        .chain(key.region_z.to_le_bytes())
        .chain(key.road_type.bytes())
        .chain(std::iter::once(0))
    {
        first = (first ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        second = (second ^ u64::from(byte ^ 0xa5))
            .wrapping_mul(0x0000_0100_0000_01b3)
            .rotate_left(11);
    }

    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&first.to_be_bytes());
    bytes[8..].copy_from_slice(&second.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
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
    Option<&'a Mesh3d>,
    Option<&'a ColliderConstructor>,
    Option<&'a Collider>,
    Option<&'a DepotFoundationColliderRequested>,
);

/// Tag depot scene nodes and build convex colliders only from Foundation meshes.
fn register_depot_scene_markers(
    mut commands: Commands,
    depots: Query<(&ProceduralDepot, &Children)>,
    nodes: Query<DepotMarkerNode<'_>>,
) {
    for (depot, children) in &depots {
        let mut pending = children
            .iter()
            .map(|entity| (entity, false))
            .collect::<Vec<_>>();
        while let Some((entity, in_foundation)) = pending.pop() {
            let Ok((
                name,
                children,
                terminal,
                spawn_area,
                mesh,
                constructor,
                collider,
                collider_requested,
            )) = nodes.get(entity)
            else {
                continue;
            };
            let in_foundation =
                in_foundation || name.is_some_and(|name| name.as_str() == "foundation");
            if name.is_some_and(|name| name.as_str() == "depot_terminal") && terminal.is_none() {
                commands.entity(entity).insert(DepotTerminal {
                    number: depot.number,
                });
            } else if name.is_some_and(|name| name.as_str() == "pickup_spawn_area")
                && spawn_area.is_none()
            {
                commands.entity(entity).insert(PickupSpawnArea);
            }
            if in_foundation
                && mesh.is_some()
                && constructor.is_none()
                && collider.is_none()
                && collider_requested.is_none()
            {
                commands.entity(entity).insert((
                    DepotFoundationColliderRequested,
                    ColliderConstructor::ConvexHullFromMesh,
                ));
            }
            if let Some(children) = children {
                pending.extend(children.iter().map(|child| (child, in_foundation)));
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
    fn depot_network_identity_is_stable_and_site_specific() {
        let site = DepotSiteKey {
            road_type: "country".to_string(),
            region_x: 12,
            region_z: -7,
        };
        assert_eq!(depot_network_id(42, &site), depot_network_id(42, &site));
        assert_ne!(depot_network_id(42, &site), depot_network_id(43, &site));
        assert_ne!(
            depot_network_id(42, &site),
            depot_network_id(
                42,
                &DepotSiteKey {
                    region_x: 13,
                    ..site
                }
            )
        );
    }

    #[test]
    fn generated_depots_get_the_catalog_diesel_bowser_settings() {
        let mut app = App::new();
        app.insert_resource(crate::inventory::parse_item_catalog(include_str!(
            "../../data/items.xml"
        )))
        .add_systems(Update, bind_depot_bowser_definition);
        let depot = app.world_mut().spawn(ProceduralDepot { number: 1 }).id();

        app.update();

        let definition = app
            .world()
            .get::<FuelBowserDefinition>(depot)
            .expect("depot diesel bowser configuration");
        assert_eq!(definition.fuel_type, "diesel");
        assert_eq!(definition.flow_rate_liters_per_minute, 50.0);
        assert_eq!(definition.price_per_liter, 2.0);
    }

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
    fn convex_colliders_are_added_only_to_meshes_under_foundation() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            avian3d::prelude::PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .add_systems(Update, register_depot_scene_markers);
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(2.0, 1.0, 2.0)));
        let depot = app
            .world_mut()
            .spawn((ProceduralDepot { number: 1 }, RigidBody::Static))
            .id();
        let scene = app.world_mut().spawn(ChildOf(depot)).id();
        let foundation = app
            .world_mut()
            .spawn((ChildOf(scene), Name::new("foundation")))
            .id();
        let foundation_mesh = app
            .world_mut()
            .spawn((
                ChildOf(foundation),
                Name::new("foundation primitive"),
                Mesh3d(mesh.clone()),
            ))
            .id();
        let second_foundation_mesh = app
            .world_mut()
            .spawn((
                ChildOf(foundation),
                Name::new("foundation second primitive"),
                Mesh3d(mesh.clone()),
            ))
            .id();
        let terminal = app
            .world_mut()
            .spawn((ChildOf(scene), Name::new("depot_terminal")))
            .id();
        let terminal_mesh = app
            .world_mut()
            .spawn((
                ChildOf(terminal),
                Name::new("terminal primitive"),
                Mesh3d(mesh.clone()),
            ))
            .id();
        let sign = app
            .world_mut()
            .spawn((ChildOf(scene), Name::new("pickup_sign")))
            .id();
        let sign_mesh = app
            .world_mut()
            .spawn((ChildOf(sign), Name::new("sign primitive"), Mesh3d(mesh)))
            .id();

        app.finish();
        app.cleanup();
        for _ in 0..6 {
            app.update();
        }

        assert!(app.world().get::<Collider>(foundation_mesh).is_some());
        assert!(
            app.world()
                .get::<Collider>(second_foundation_mesh)
                .is_some()
        );
        assert!(app.world().get::<Collider>(terminal_mesh).is_none());
        assert!(app.world().get::<Collider>(sign_mesh).is_none());
        assert!(app.world().get::<DepotTerminal>(terminal).is_some());
    }
}
