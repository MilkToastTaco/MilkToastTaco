//! Host-simulated traffic following the generated expandable-world roads.

use avian3d::prelude::LinearVelocity;
use bevy::ecs::system::SystemParam;
use bevy::math::DVec2;
use bevy::prelude::*;

use crate::configuration::{AI_TRAFFIC_COUNT_MAX, GameConfiguration};
use crate::generated_world::{ActiveGeneratedWorld, GeneratedWorld};
use crate::multiplayer::{MultiplayerSession, NetworkAvatar, SessionMode};
use crate::player::Player;
use crate::vehicle::{
    Driving, NextVehicleInstanceId, TrafficDriveInput, Vehicle, VehicleInstance,
    VehiclePlayerOccupancy,
};
use crate::vehicle_definitions::VehicleCatalog;
use crate::world_chunks::{CHUNK_SIZE_METRES, WorldChunkNeighborhood};
use crate::world_roads::{self, RoadTypes, TrafficRoadSpoke};
use crate::world_terrain::WorldTerrainSettings;

const TRAFFIC_VEHICLE_IDS: [&str; 3] = ["ford_f150", "chevy_1995_pickup", "ford_f150_police"];
const MIN_TRAFFIC_SPAWN_DISTANCE_M: f32 = 45.0;
const MAX_TRAFFIC_SPAWN_FRACTION: f32 = 0.85;
const TRAFFIC_SEPARATION_M: f32 = 45.0;
const TRAFFIC_MIN_SPEED_MPS: f32 = 10.0;
const TRAFFIC_MAX_SPEED_MPS: f32 = 16.0;
const TRAFFIC_RECOVERY_SPEED_MPS: f32 = 5.0;
const TRAFFIC_ROUTE_SAMPLE_SPACING_M: f64 = 3.0;
const TRAFFIC_STEERING_LOOKAHEAD_M: f32 = 15.0;
const TRAFFIC_RECOVERY_LOOKAHEAD_M: f32 = 9.0;
const TRAFFIC_ROUTE_TRANSITION_DISTANCE_M: f32 = 18.0;
const TRAFFIC_CURVE_LOOKAHEAD_M: f32 = 80.0;
const TRAFFIC_CURVE_MAX_SPEED_REDUCTION: f32 = 0.18;
const TRAFFIC_SPEED_RESPONSE: f32 = 0.5;
const TRAFFIC_COAST_DECELERATION_MPS2: f32 = 1.2;
const TRAFFIC_REFRESH_SECONDS: f32 = 0.35;
const TRAFFIC_BODY_COLORS: [Color; 7] = [
    Color::srgb(0.78, 0.12, 0.08),
    Color::srgb(0.08, 0.27, 0.72),
    Color::srgb(0.12, 0.45, 0.22),
    Color::srgb(0.88, 0.62, 0.08),
    Color::srgb(0.13, 0.15, 0.17),
    Color::srgb(0.58, 0.62, 0.65),
    Color::srgb(0.88, 0.88, 0.84),
];

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TrafficVehicle;

#[derive(Component, Clone, Debug)]
struct TrafficRoute {
    region_x: i64,
    region_z: i64,
    side: usize,
    toward_center: bool,
    points: Vec<Vec3>,
    point_index: usize,
    target_speed_mps: f32,
    random_state: u64,
}

#[derive(Resource, Default)]
struct TrafficPopulation {
    seed: Option<u32>,
    spawn_elapsed: f32,
    next_route_seed: u64,
    warned_no_route: bool,
    last_network_error: Option<String>,
}

pub(crate) struct TrafficPlugin;

impl Plugin for TrafficPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TrafficPopulation>()
            .add_systems(FixedUpdate, update_traffic_routes)
            .add_systems(Update, manage_traffic);
    }
}

#[derive(Clone)]
struct TrafficCandidate {
    spoke: TrafficRoadSpoke,
    point_index: usize,
    toward_center: bool,
    distance_squared: f32,
    local_position: Vec3,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct TrafficManagerParams<'w, 's> {
    time: Res<'w, Time>,
    configuration: Res<'w, GameConfiguration>,
    session: Res<'w, MultiplayerSession>,
    world_settings: Option<Res<'w, WorldTerrainSettings>>,
    generated_world: Res<'w, ActiveGeneratedWorld>,
    road_types: Res<'w, RoadTypes>,
    chunks: Option<Res<'w, WorldChunkNeighborhood>>,
    catalog: Option<Res<'w, VehicleCatalog>>,
    asset_server: Res<'w, AssetServer>,
    players: Query<'w, 's, &'static Transform, (With<Player>, Without<NetworkAvatar>)>,
    avatars: Query<
        'w,
        's,
        (&'static Transform, Option<&'static VehiclePlayerOccupancy>),
        (With<NetworkAvatar>, Without<Player>),
    >,
    vehicles: Query<
        'w,
        's,
        (Entity, &'static VehicleInstance, &'static Transform),
        (With<Vehicle>, Without<Player>),
    >,
    traffic: Query<
        'w,
        's,
        (
            Entity,
            &'static VehicleInstance,
            &'static Transform,
            &'static mut Visibility,
        ),
        With<TrafficVehicle>,
    >,
    driving: Res<'w, Driving>,
    next_id: ResMut<'w, NextVehicleInstanceId>,
    population: ResMut<'w, TrafficPopulation>,
}

/// Keep traffic population near every LAN player and receive traffic replicas
/// from the host without creating a second client-owned simulation.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn manage_traffic(mut commands: Commands, params: TrafficManagerParams) {
    let TrafficManagerParams {
        time,
        configuration,
        session,
        world_settings,
        generated_world,
        road_types,
        chunks,
        catalog,
        asset_server,
        players,
        avatars,
        vehicles,
        mut traffic,
        driving,
        mut next_id,
        mut population,
    } = params;
    let local_position = driving
        .vehicle
        .and_then(|entity| {
            vehicles
                .get(entity)
                .ok()
                .map(|(_, _, transform)| transform.translation)
        })
        .or_else(|| players.iter().next().map(|transform| transform.translation));

    if session.mode() == SessionMode::Joined {
        let Some(local_position) = local_position else {
            return;
        };
        let distance_squared = configuration.ai_vehicle_render_distance_m.pow(2) as f32;
        for (_, _, transform, mut visibility) in &mut traffic {
            *visibility =
                if transform.translation.distance_squared(local_position) <= distance_squared {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                };
        }
        return;
    }

    let Some(world) = generated_world.0.as_ref() else {
        despawn_traffic(&mut commands, &session, &mut traffic, &mut population);
        return;
    };
    if population
        .seed
        .is_some_and(|previous_seed| previous_seed != world.seed())
    {
        despawn_traffic(&mut commands, &session, &mut traffic, &mut population);
        population.seed = Some(world.seed());
        population.spawn_elapsed = 0.0;
        return;
    }
    let world_is_active = world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled && settings.procedural);
    if !world_is_active || !configuration.ai_traffic_enabled {
        despawn_traffic(&mut commands, &session, &mut traffic, &mut population);
        return;
    }
    let Some(chunks) = chunks.as_deref() else {
        return;
    };
    let Some(region_size) = world_roads::traffic_region_size(&road_types) else {
        crate::logging::warning(
            "traffic",
            "Generated road definitions have no country profile.",
        );
        return;
    };
    let center = world_center(chunks);
    let mut player_positions = Vec::new();
    if let Some(position) = local_position {
        player_positions.push(position);
    }
    for (transform, occupancy) in &avatars {
        let position = occupancy
            .and_then(|occupancy| {
                vehicles
                    .iter()
                    .find(|(_, instance, _)| instance.instance_id == occupancy.vehicle_id)
                    .map(|(_, _, transform)| transform.translation)
            })
            .unwrap_or(transform.translation);
        player_positions.push(position);
    }
    if player_positions.is_empty() {
        return;
    }

    let render_distance = configuration.ai_vehicle_render_distance_m as f32;
    let render_distance_squared = render_distance * render_distance;
    let mut active_entities = Vec::new();
    for (entity, instance, transform, _) in &mut traffic {
        let nearest_player_distance_squared = player_positions
            .iter()
            .map(|position| transform.translation.distance_squared(*position))
            .fold(f32::INFINITY, f32::min);
        if nearest_player_distance_squared > render_distance_squared {
            request_traffic_despawn(
                &mut commands,
                &session,
                entity,
                instance.instance_id,
                &mut population,
            );
        } else {
            active_entities.push((
                entity,
                instance.instance_id,
                nearest_player_distance_squared,
                transform.translation,
            ));
        }
    }

    population.spawn_elapsed += time.delta_secs().max(0.0);
    if population.spawn_elapsed < TRAFFIC_REFRESH_SECONDS {
        return;
    }
    population.spawn_elapsed = 0.0;
    population.seed = Some(world.seed());
    let target_count = configuration
        .ai_traffic_count
        .clamp(1, AI_TRAFFIC_COUNT_MAX) as usize;
    active_entities.sort_by(|left, right| right.2.total_cmp(&left.2));
    while active_entities.len() > target_count {
        let (entity, instance_id, _, _) = active_entities.remove(0);
        request_traffic_despawn(
            &mut commands,
            &session,
            entity,
            instance_id,
            &mut population,
        );
    }
    let mut active_positions = active_entities
        .iter()
        .map(|(_, _, _, position)| *position)
        .collect::<Vec<_>>();
    let mut active_count = active_entities.len();
    if active_count >= target_count {
        return;
    }
    let Some(catalog) = catalog else {
        crate::logging::warning("traffic", "Vehicle definitions are unavailable.");
        return;
    };
    let definitions = TRAFFIC_VEHICLE_IDS
        .iter()
        .filter_map(|id| {
            catalog
                .vehicles
                .iter()
                .find(|definition| definition.id == *id)
        })
        .collect::<Vec<_>>();
    if definitions.is_empty() {
        crate::logging::warning(
            "traffic",
            "No supported traffic vehicles are present in the vehicle catalog.",
        );
        return;
    }

    let global_positions = player_positions
        .iter()
        .map(|position| {
            DVec2::new(
                center.x + f64::from(position.x),
                center.y + f64::from(position.z),
            )
        })
        .collect::<Vec<_>>();
    let radius = f64::from(render_distance);
    let min_region_x = global_positions
        .iter()
        .map(|position| ((position.x - radius) / region_size).floor() as i64)
        .min()
        .unwrap_or_default();
    let max_region_x = global_positions
        .iter()
        .map(|position| ((position.x + radius) / region_size).floor() as i64)
        .max()
        .unwrap_or_default();
    let min_region_z = global_positions
        .iter()
        .map(|position| ((position.y - radius) / region_size).floor() as i64)
        .min()
        .unwrap_or_default();
    let max_region_z = global_positions
        .iter()
        .map(|position| ((position.y + radius) / region_size).floor() as i64)
        .max()
        .unwrap_or_default();

    let mut candidates = Vec::new();
    for region_z in min_region_z..=max_region_z {
        for region_x in min_region_x..=max_region_x {
            for spoke in world_roads::traffic_road_spokes(world, &road_types, region_x, region_z) {
                for toward_center in [true, false] {
                    let point_count = spoke.points.len();
                    if point_count < 4 {
                        continue;
                    }
                    for point_index in 1..point_count - 1 {
                        let point = lane_point(&spoke, point_index, toward_center);
                        let local = global_to_local(point, center);
                        if chunks.sample_render_height(local.x, local.z).is_none() {
                            continue;
                        }
                        let nearest_distance_squared = player_positions
                            .iter()
                            .map(|position| {
                                Vec2::new(local.x - position.x, local.z - position.z)
                                    .length_squared()
                            })
                            .fold(f32::INFINITY, f32::min);
                        let minimum_squared = MIN_TRAFFIC_SPAWN_DISTANCE_M.powi(2);
                        let maximum_squared =
                            (render_distance * MAX_TRAFFIC_SPAWN_FRACTION).powi(2);
                        if nearest_distance_squared < minimum_squared
                            || nearest_distance_squared > maximum_squared
                            || active_positions.iter().any(|existing| {
                                existing.distance_squared(local) < TRAFFIC_SEPARATION_M.powi(2)
                            })
                        {
                            continue;
                        }
                        candidates.push(TrafficCandidate {
                            spoke: spoke.clone(),
                            point_index,
                            toward_center,
                            distance_squared: nearest_distance_squared,
                            local_position: local,
                        });
                    }
                }
            }
        }
    }
    candidates.sort_by(|left, right| {
        left.distance_squared
            .total_cmp(&right.distance_squared)
            .then_with(|| left.spoke.region_x.cmp(&right.spoke.region_x))
            .then_with(|| left.spoke.region_z.cmp(&right.spoke.region_z))
            .then_with(|| left.spoke.side.cmp(&right.spoke.side))
            .then_with(|| left.point_index.cmp(&right.point_index))
    });

    while active_count < target_count {
        let Some((candidate_index, candidate)) =
            pick_traffic_candidate(&candidates, &active_positions, population.next_route_seed)
        else {
            if !population.warned_no_route {
                crate::logging::warning(
                    "traffic",
                    "Could not fill the requested traffic population because no clear generated-road spawn point is nearby.",
                );
                population.warned_no_route = true;
            }
            break;
        };
        candidates.remove(candidate_index);
        let Some(spawn_position) = build_lane_points(
            &candidate.spoke,
            candidate.toward_center,
            world,
            chunks,
            center,
        ) else {
            continue;
        };
        let point_index = nearest_route_point_any(&spawn_position, candidate.local_position)
            .min(spawn_position.len().saturating_sub(2));
        let position = spawn_position[point_index];
        let direction = (spawn_position[point_index + 1] - position)
            .xz()
            .normalize_or_zero();
        if direction.length_squared() < 0.5 {
            continue;
        }
        let yaw = traffic_yaw(direction);
        let route_seed = mix_seed(world.seed() as u64 ^ population.next_route_seed);
        population.next_route_seed = population.next_route_seed.wrapping_add(1);
        let route = TrafficRoute {
            region_x: candidate.spoke.region_x,
            region_z: candidate.spoke.region_z,
            side: candidate.spoke.side,
            toward_center: candidate.toward_center,
            points: spawn_position,
            point_index,
            target_speed_mps: traffic_target_speed(route_seed),
            random_state: route_seed,
        };
        let Some(definition) = definitions
            .get((route_seed as usize) % definitions.len())
            .copied()
        else {
            break;
        };
        for (_, instance, _) in &vehicles {
            next_id.0 = next_id.0.max(instance.instance_id);
        }
        let Some(instance_id) = next_id.0.checked_add(1) else {
            crate::logging::warning("traffic", "Traffic vehicle instance IDs are exhausted.");
            break;
        };
        next_id.0 = instance_id;
        let ground = chunks
            .sample_render_height(position.x, position.z)
            .unwrap_or(position.y);
        let entity = match crate::vehicle::spawn_traffic_vehicle(
            &mut commands,
            &asset_server,
            definition,
            instance_id,
            Vec3::new(position.x, ground, position.z),
            yaw,
            traffic_body_color(instance_id),
        ) {
            Ok(entity) => entity,
            Err(error) => {
                crate::logging::warning("traffic", &error);
                continue;
            }
        };
        commands.entity(entity).insert(route);
        active_positions.push(Vec3::new(position.x, ground, position.z));
        active_count += 1;
        population.warned_no_route = false;
    }
}

fn request_traffic_despawn(
    commands: &mut Commands,
    session: &MultiplayerSession,
    entity: Entity,
    instance_id: u64,
    population: &mut TrafficPopulation,
) {
    if session.is_host() {
        let payload = serde_json::json!({ "instance_id": instance_id });
        if let Err(error) = session.broadcast_gameplay("vehicle.despawn", &payload) {
            if population.last_network_error.as_deref() != Some(&error) {
                crate::logging::warning(
                    "multiplayer",
                    &format!("Could not announce a traffic vehicle leaving: {error}"),
                );
                population.last_network_error = Some(error);
            }
        } else {
            population.last_network_error = None;
        }
    }
    commands.entity(entity).despawn();
}

fn despawn_traffic(
    commands: &mut Commands,
    session: &MultiplayerSession,
    traffic: &mut Query<
        (Entity, &VehicleInstance, &Transform, &mut Visibility),
        With<TrafficVehicle>,
    >,
    population: &mut TrafficPopulation,
) {
    for (entity, instance, _, _) in traffic.iter_mut() {
        request_traffic_despawn(commands, session, entity, instance.instance_id, population);
    }
}

fn pick_traffic_candidate(
    candidates: &[TrafficCandidate],
    active_positions: &[Vec3],
    seed: u64,
) -> Option<(usize, TrafficCandidate)> {
    if candidates.is_empty() {
        return None;
    }
    let start = (mix_seed(seed) as usize) % candidates.len();
    let minimum_distance_squared = TRAFFIC_SEPARATION_M.powi(2);
    let mut best: Option<(usize, f32)> = None;
    for offset in 0..candidates.len() {
        let index = (start + offset) % candidates.len();
        let candidate = &candidates[index];
        let nearest_active_distance_squared = active_positions
            .iter()
            .map(|position| candidate.local_position.distance_squared(*position))
            .fold(f32::INFINITY, f32::min);
        if nearest_active_distance_squared < minimum_distance_squared {
            continue;
        }
        // Start farther from players, then greedily spread each new vehicle
        // away from the traffic already on the roads.
        let spacing_score = if active_positions.is_empty() {
            candidate.distance_squared
        } else {
            nearest_active_distance_squared
        };
        if best.is_none_or(|(_, best_score)| spacing_score > best_score) {
            best = Some((index, spacing_score));
        }
    }
    best.map(|(index, _)| (index, candidates[index].clone()))
}

fn traffic_target_speed(seed: u64) -> f32 {
    let fraction = (mix_seed(seed) % 10_001) as f32 / 10_000.0;
    TRAFFIC_MIN_SPEED_MPS + (TRAFFIC_MAX_SPEED_MPS - TRAFFIC_MIN_SPEED_MPS) * fraction
}

pub(crate) fn traffic_body_color(seed: u64) -> Color {
    TRAFFIC_BODY_COLORS[(seed as usize) % TRAFFIC_BODY_COLORS.len()]
}

/// Holds cruise speed by easing throttle instead of toggling full braking.
fn traffic_speed_throttle(speed: f32, target_speed: f32, acceleration: f32) -> f32 {
    let cruise_throttle = (TRAFFIC_COAST_DECELERATION_MPS2 / acceleration.max(0.1)).clamp(0.0, 1.0);
    (cruise_throttle + (target_speed - speed) * TRAFFIC_SPEED_RESPONSE).clamp(0.0, 1.0)
}

/// Gently lowers the speed target when the saved route bends ahead.
fn traffic_curve_speed_factor(points: &[Vec3], start_index: usize) -> f32 {
    if points.len() < 3 || start_index >= points.len() - 1 {
        return 1.0;
    }

    let mut previous_direction: Option<Vec2> = None;
    let mut accumulated_turn = 0.0;
    let mut distance = 0.0;
    for index in start_index..points.len() - 1 {
        let segment = (points[index + 1] - points[index]).xz();
        let direction = segment.normalize_or_zero();
        if direction.length_squared() < 0.5 {
            continue;
        }
        if let Some(previous_direction) = previous_direction {
            accumulated_turn += previous_direction.angle_to(direction).abs();
        }
        previous_direction = Some(direction);
        distance += segment.length();
        if distance >= TRAFFIC_CURVE_LOOKAHEAD_M {
            break;
        }
    }

    let turn_fraction = (accumulated_turn / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0);
    1.0 - TRAFFIC_CURVE_MAX_SPEED_REDUCTION * turn_fraction
}

/// AI follows the saved road lane; its physics body remains dynamic so impacts
/// from players and other traffic can push it away from the route.
fn update_traffic_routes(
    world_settings: Option<Res<WorldTerrainSettings>>,
    generated_world: Res<ActiveGeneratedWorld>,
    road_types: Res<RoadTypes>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut traffic: Query<
        (
            &Transform,
            &LinearVelocity,
            &crate::vehicle::VehicleConfigComponent,
            &mut TrafficDriveInput,
            &mut TrafficRoute,
        ),
        With<TrafficVehicle>,
    >,
) {
    let Some(world) = generated_world.0.as_ref() else {
        return;
    };
    if !world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled && settings.procedural)
    {
        return;
    }
    let Some(chunks) = chunks.as_deref() else {
        return;
    };
    let center = world_center(chunks);
    for (transform, velocity, config, mut input, mut route) in &mut traffic {
        let nearest_index =
            nearest_route_point(&route.points, route.point_index, transform.translation);
        route.point_index = route.point_index.max(nearest_index);
        if route.point_index + 1 >= route.points.len() {
            let Some(next) = next_route_segment(&route, world, &road_types, chunks, center) else {
                input.throttle = 0.0;
                input.steering = 0.0;
                continue;
            };
            *route = next;
        }
        let nearest_index =
            nearest_route_point(&route.points, route.point_index, transform.translation);
        route.point_index = route.point_index.max(nearest_index);
        let nearest = route.points[route.point_index];
        let distance_from_lane = transform.translation.xz().distance(nearest.xz());
        let recovering = distance_from_lane > 7.0;
        let lookahead_distance = if recovering {
            TRAFFIC_RECOVERY_LOOKAHEAD_M
        } else {
            TRAFFIC_STEERING_LOOKAHEAD_M
        };
        let target_index =
            route_lookahead_index(&route.points, route.point_index, lookahead_distance);
        let target = route.points[target_index];
        let target_direction = (target - transform.translation).xz().normalize_or_zero();
        let forward = (transform.rotation * Vec3::NEG_Z).xz().normalize_or_zero();
        if target_direction.length_squared() < 0.5 || forward.length_squared() < 0.5 {
            input.throttle = 0.0;
            input.steering = 0.0;
            continue;
        }
        let steering_limit = config.0.steering_limit_radians().max(0.1);
        input.steering = traffic_steering_input(
            forward,
            target_direction,
            transform.translation.xz().distance(target.xz()),
            config.0.wheelbase_m(),
            steering_limit,
        );
        let speed_limit = if recovering {
            TRAFFIC_RECOVERY_SPEED_MPS
        } else {
            route.target_speed_mps * traffic_curve_speed_factor(&route.points, route.point_index)
        };
        let forward_speed = velocity.0.dot(transform.rotation * Vec3::NEG_Z);
        input.throttle =
            traffic_speed_throttle(forward_speed, speed_limit, config.0.acceleration_mps2());
        let route_end_distance = transform
            .translation
            .xz()
            .distance(route.points[route.points.len() - 1].xz());
        if route_end_distance < TRAFFIC_ROUTE_TRANSITION_DISTANCE_M
            && route_remaining_distance(&route.points, route.point_index)
                < TRAFFIC_ROUTE_TRANSITION_DISTANCE_M
        {
            if let Some(next) = next_route_segment(&route, world, &road_types, chunks, center) {
                *route = next;
            }
        }
    }
}

fn nearest_route_point(points: &[Vec3], current: usize, position: Vec3) -> usize {
    if points.is_empty() {
        return 0;
    }
    let start = current.saturating_sub(3);
    let end = (current + 10).min(points.len() - 1);
    (start..=end)
        .min_by(|left, right| {
            points[*left]
                .xz()
                .distance_squared(position.xz())
                .total_cmp(&points[*right].xz().distance_squared(position.xz()))
        })
        .unwrap_or(current.min(points.len() - 1))
}

fn nearest_route_point_any(points: &[Vec3], position: Vec3) -> usize {
    (0..points.len())
        .min_by(|left, right| {
            points[*left]
                .xz()
                .distance_squared(position.xz())
                .total_cmp(&points[*right].xz().distance_squared(position.xz()))
        })
        .unwrap_or_default()
}

fn route_lookahead_index(points: &[Vec3], start: usize, lookahead_m: f32) -> usize {
    if points.is_empty() {
        return 0;
    }
    let start = start.min(points.len() - 1);
    let mut distance = 0.0;
    for index in start..points.len() - 1 {
        distance += points[index].xz().distance(points[index + 1].xz());
        if distance >= lookahead_m {
            return index + 1;
        }
    }
    points.len() - 1
}

fn route_remaining_distance(points: &[Vec3], start: usize) -> f32 {
    if points.len() < 2 || start >= points.len() - 1 {
        return 0.0;
    }
    points[start..]
        .windows(2)
        .map(|pair| pair[0].xz().distance(pair[1].xz()))
        .sum()
}

/// Converts the route target into a bounded pure-pursuit front-wheel command.
fn traffic_steering_input(
    forward: Vec2,
    target_direction: Vec2,
    target_distance: f32,
    wheelbase: f32,
    steering_limit: f32,
) -> f32 {
    let angle = (forward.y * target_direction.x - forward.x * target_direction.y)
        .atan2(forward.dot(target_direction));
    let desired_wheel_angle =
        (2.0 * wheelbase.max(0.1) * angle.sin() / target_distance.max(0.1)).atan();
    (desired_wheel_angle / steering_limit.max(0.1)).clamp(-1.0, 1.0)
}

fn next_route_segment(
    route: &TrafficRoute,
    world: &GeneratedWorld,
    road_types: &RoadTypes,
    chunks: &WorldChunkNeighborhood,
    center: DVec2,
) -> Option<TrafficRoute> {
    let (region_x, region_z, side, toward_center, random_state) = if route.toward_center {
        let mut choices = (0..4)
            .filter(|side| *side != route.side)
            .collect::<Vec<_>>();
        let mut random_state = route.random_state;
        let chosen = (next_random(&mut random_state) as usize) % choices.len();
        let side = choices.remove(chosen);
        (route.region_x, route.region_z, side, false, random_state)
    } else {
        let (dx, dz, opposite) = match route.side {
            0 => (-1, 0, 1),
            1 => (1, 0, 0),
            2 => (0, -1, 3),
            _ => (0, 1, 2),
        };
        (
            route.region_x + dx,
            route.region_z + dz,
            opposite,
            true,
            route.random_state,
        )
    };
    let spoke = world_roads::traffic_road_spokes(world, road_types, region_x, region_z)
        .into_iter()
        .find(|spoke| spoke.side == side)?;
    let points = build_lane_points(&spoke, toward_center, world, chunks, center)?;
    (points.len() > 2).then_some(TrafficRoute {
        region_x,
        region_z,
        side,
        toward_center,
        points,
        point_index: 0,
        target_speed_mps: route.target_speed_mps,
        random_state: mix_seed(random_state.wrapping_add(1)),
    })
}

fn build_lane_points(
    spoke: &TrafficRoadSpoke,
    toward_center: bool,
    world: &GeneratedWorld,
    chunks: &WorldChunkNeighborhood,
    center: DVec2,
) -> Option<Vec<Vec3>> {
    if spoke.points.len() < 2 {
        return None;
    }
    let mut centerline = spoke.points.clone();
    if !toward_center {
        centerline.reverse();
    }
    let lane_offset = f64::from(spoke.width) * 0.25;
    let mut lane_anchors = Vec::with_capacity(centerline.len());
    for index in 0..centerline.len() {
        let before = centerline[index.saturating_sub(1)];
        let after = centerline[(index + 1).min(centerline.len() - 1)];
        let tangent = (after - before).normalize_or_zero();
        if tangent.length_squared() <= f64::EPSILON {
            continue;
        }
        // The left shoulder is west of a vehicle travelling north (-Z).
        let left = DVec2::new(tangent.y, -tangent.x);
        lane_anchors.push(centerline[index] + left * lane_offset);
    }
    let smooth_lane = sample_lane_spline(&lane_anchors);
    let mut points = Vec::with_capacity(smooth_lane.len());
    for position in smooth_lane {
        let local_x = (position.x - center.x) as f32;
        let local_z = (position.y - center.y) as f32;
        let ground = chunks
            .sample_render_height(local_x, local_z)
            .unwrap_or_else(|| world.height(position.x, position.y) as f32);
        points.push(Vec3::new(local_x, ground, local_z));
    }
    (points.len() >= 2).then_some(points)
}

/// Interpolates road-derived lane anchors into a dense path for traffic.
fn sample_lane_spline(anchors: &[DVec2]) -> Vec<DVec2> {
    if anchors.len() < 3 {
        return anchors.to_vec();
    }

    let mut samples = Vec::new();
    for segment in 0..anchors.len() - 1 {
        let p0 = anchors[segment.saturating_sub(1)];
        let p1 = anchors[segment];
        let p2 = anchors[segment + 1];
        let p3 = anchors[(segment + 2).min(anchors.len() - 1)];
        let steps = (p1.distance(p2) / TRAFFIC_ROUTE_SAMPLE_SPACING_M)
            .ceil()
            .max(1.0) as usize;
        for step in 0..steps {
            let t = step as f64 / steps as f64;
            let point = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);
            if samples
                .last()
                .is_none_or(|last: &DVec2| last.distance_squared(point) > 1e-8)
            {
                samples.push(point);
            }
        }
    }
    if let Some(last) = anchors.last() {
        samples.push(*last);
    }
    samples
}

fn lane_point(spoke: &TrafficRoadSpoke, point_index: usize, toward_center: bool) -> DVec2 {
    let index = if toward_center {
        point_index
    } else {
        spoke.points.len().saturating_sub(1) - point_index
    };
    let before = if toward_center {
        index.saturating_sub(1)
    } else {
        (index + 1).min(spoke.points.len() - 1)
    };
    let after = if toward_center {
        (index + 1).min(spoke.points.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    let tangent = (spoke.points[after] - spoke.points[before]).normalize_or_zero();
    spoke.points[index] + DVec2::new(tangent.y, -tangent.x) * (f64::from(spoke.width) * 0.25)
}

fn global_to_local(position: DVec2, center: DVec2) -> Vec3 {
    Vec3::new(
        (position.x - center.x) as f32,
        0.0,
        (position.y - center.y) as f32,
    )
}

fn traffic_yaw(direction: Vec2) -> f32 {
    (-direction.x).atan2(-direction.y)
}

fn world_center(chunks: &WorldChunkNeighborhood) -> DVec2 {
    let (x, z) = chunks.center.world_origin_metres();
    DVec2::new(x + CHUNK_SIZE_METRES * 0.5, z + CHUNK_SIZE_METRES * 0.5)
}

fn mix_seed(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn next_random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    mix_seed(*state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposite_directions_use_separate_left_hand_lanes() {
        let spoke = TrafficRoadSpoke {
            region_x: 0,
            region_z: 0,
            side: 0,
            width: 10.0,
            points: vec![DVec2::new(0.0, 0.0), DVec2::new(0.0, 100.0)],
        };
        let toward_center = lane_point(&spoke, 1, true);
        let away_from_center = lane_point(&spoke, 1, false);

        assert!(toward_center.x > 0.0);
        assert!(away_from_center.x < 0.0);
        assert!((toward_center.x + away_from_center.x).abs() < f64::EPSILON);
    }

    #[test]
    fn traffic_spawn_heading_matches_each_route_direction() {
        for direction in [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y] {
            let forward = (Quat::from_rotation_y(traffic_yaw(direction)) * Vec3::NEG_Z)
                .xz()
                .normalize();
            assert!(forward.dot(direction) > 0.999);
        }
    }

    #[test]
    fn route_point_search_stays_near_current_progress_for_recovery() {
        let points = (0..30)
            .map(|index| Vec3::new(index as f32 * 10.0, 0.0, 0.0))
            .collect::<Vec<_>>();

        assert_eq!(
            nearest_route_point(&points, 12, Vec3::new(118.0, 0.0, 0.0)),
            12
        );
        assert_eq!(
            nearest_route_point(&points, 12, Vec3::new(151.0, 0.0, 0.0)),
            15
        );
    }

    #[test]
    fn traffic_candidate_selection_is_seeded_and_respects_spacing() {
        let spoke = TrafficRoadSpoke {
            region_x: 0,
            region_z: 0,
            side: 1,
            width: 8.0,
            points: vec![DVec2::ZERO, DVec2::new(0.0, 20.0), DVec2::new(0.0, 40.0)],
        };
        let candidates = vec![
            TrafficCandidate {
                spoke: spoke.clone(),
                point_index: 1,
                toward_center: true,
                distance_squared: 1.0,
                local_position: Vec3::new(0.0, 0.0, 20.0),
            },
            TrafficCandidate {
                spoke,
                point_index: 2,
                toward_center: true,
                distance_squared: 2.0,
                local_position: Vec3::new(50.0, 0.0, 20.0),
            },
        ];
        let active = [Vec3::new(0.0, 0.0, 20.0)];
        assert_eq!(
            pick_traffic_candidate(&candidates, &active, 1).map(|(index, _)| index),
            Some(1)
        );
    }

    #[test]
    fn first_traffic_candidate_prefers_a_spawn_farther_from_players() {
        let spoke = TrafficRoadSpoke {
            region_x: 0,
            region_z: 0,
            side: 1,
            width: 8.0,
            points: vec![DVec2::ZERO, DVec2::new(0.0, 20.0), DVec2::new(0.0, 40.0)],
        };
        let candidates = vec![
            TrafficCandidate {
                spoke: spoke.clone(),
                point_index: 1,
                toward_center: true,
                distance_squared: 100.0,
                local_position: Vec3::new(0.0, 0.0, 10.0),
            },
            TrafficCandidate {
                spoke,
                point_index: 2,
                toward_center: true,
                distance_squared: 400.0,
                local_position: Vec3::new(0.0, 0.0, 20.0),
            },
        ];

        assert_eq!(
            pick_traffic_candidate(&candidates, &[], 1).map(|(index, _)| index),
            Some(1)
        );
    }

    #[test]
    fn traffic_cruising_speeds_and_body_colors_vary_deterministically() {
        assert_eq!(traffic_target_speed(42), traffic_target_speed(42));
        assert_ne!(traffic_target_speed(1), traffic_target_speed(2));
        assert_ne!(traffic_body_color(1), traffic_body_color(2));
        assert!((TRAFFIC_MIN_SPEED_MPS..=TRAFFIC_MAX_SPEED_MPS).contains(&traffic_target_speed(42)));
    }

    #[test]
    fn traffic_speed_control_eases_throttle_without_applying_full_brakes() {
        let target_speed = 12.0;
        let cruising = traffic_speed_throttle(target_speed, target_speed, 4.0);
        let slightly_fast = traffic_speed_throttle(target_speed + 0.5, target_speed, 4.0);
        let too_fast = traffic_speed_throttle(target_speed + 2.0, target_speed, 4.0);

        assert!((cruising - 0.3).abs() < 0.001);
        assert!(slightly_fast > 0.0 && slightly_fast < cruising);
        assert_eq!(too_fast, 0.0);
        assert!(traffic_speed_throttle(target_speed - 2.0, target_speed, 4.0) > cruising);
    }

    #[test]
    fn traffic_only_reduces_speed_for_bends_ahead() {
        let straight = (0..7)
            .map(|index| Vec3::new(0.0, 0.0, index as f32 * -20.0))
            .collect::<Vec<_>>();
        let bend = [
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, -20.0),
            Vec3::new(0.0, 0.0, -40.0),
            Vec3::new(5.0, 0.0, -60.0),
            Vec3::new(20.0, 0.0, -70.0),
            Vec3::new(35.0, 0.0, -70.0),
            Vec3::new(50.0, 0.0, -70.0),
        ];
        let straight_factor = traffic_curve_speed_factor(&straight, 0);
        let bend_factor = traffic_curve_speed_factor(&bend, 0);

        assert!((straight_factor - 1.0).abs() < 0.001);
        assert!(bend_factor < 1.0);
        assert!(bend_factor >= 1.0 - TRAFFIC_CURVE_MAX_SPEED_REDUCTION);
    }

    #[test]
    fn lane_spline_resamples_road_anchors_without_large_gaps() {
        let anchors = [
            DVec2::ZERO,
            DVec2::new(0.0, -20.0),
            DVec2::new(20.0, -40.0),
            DVec2::new(40.0, -40.0),
        ];
        let samples = sample_lane_spline(&anchors);

        assert!(samples.len() > anchors.len());
        assert_eq!(samples.first(), anchors.first());
        assert_eq!(samples.last(), anchors.last());
        assert!(samples
            .windows(2)
            .all(|pair| pair[0].distance(pair[1]) < 4.0));
    }

    #[test]
    fn route_lookahead_tracks_distance_instead_of_sample_count() {
        let points = (0..11)
            .map(|index| Vec3::new(index as f32 * 4.0, 0.0, 0.0))
            .collect::<Vec<_>>();

        assert_eq!(route_lookahead_index(&points, 1, 15.0), 5);
        assert_eq!(route_lookahead_index(&points, 8, 15.0), 10);
        assert_eq!(route_remaining_distance(&points, 8), 8.0);
    }

    #[test]
    fn pure_pursuit_steering_is_symmetric_and_does_not_exceed_lock() {
        let forward = Vec2::new(0.0, -1.0);
        let right = traffic_steering_input(forward, Vec2::new(0.5, -0.866_025_4), 15.0, 3.0, 0.5);
        let left = traffic_steering_input(forward, Vec2::new(-0.5, -0.866_025_4), 15.0, 3.0, 0.5);

        assert!(right < 0.0);
        assert!(left > 0.0);
        assert!((right.abs() - left.abs()).abs() < 1e-5);
        assert!(right.abs() < 1.0 && left.abs() < 1.0);
        assert_eq!(
            traffic_steering_input(forward, forward, 15.0, 3.0, 0.5),
            0.0
        );
    }
}
