use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use std::f32::consts::TAU;

use crate::configuration::{GameConfiguration, MAX_WILDLIFE_COUNT, TREE_VIEW_DISTANCE_MAX_M};
use crate::generated_world::ActiveGeneratedWorld;
use crate::player::Player;
use crate::vehicle::Driving;
use crate::world_chunks::{CHUNK_SIZE_METRES, ChunkCoord, WorldChunkNeighborhood};
use crate::world_terrain::WorldTerrainSettings;

const KANGAROO_MODEL: &str = "3D/animals/mtt_kangaroo_v1.glb";
const FLEE_DISTANCE_M: f32 = 15.0;
const ESCAPE_DISTANCE_M: f32 = 40.0;
const SPAWN_CLEARANCE_M: f32 = 100.0;
const MIN_HERD_SPACING_M: f32 = 20.0;
const SPAWN_ATTEMPTS: usize = 256;
const WILDLIFE_ACTIVE_RADIUS_M: f32 = 300.0;
const KANGAROO_ANIMATION_INTERVAL_SECONDS: f32 = 1.0 / 30.0;

#[derive(Component)]
struct Kangaroo {
    random_state: u64,
    direction: Vec2,
    gait: Gait,
    gait_seconds: f32,
    phase: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gait {
    Walk,
    Hop,
    Rest,
    Flee,
}

#[derive(Resource, Default)]
struct WildlifePopulation {
    world_seed: Option<u32>,
    world_center: Option<ChunkCoord>,
    enabled: Option<bool>,
    max_count: Option<u32>,
    target_count: u32,
    next_id: u64,
    random_state: u64,
}

#[derive(Component)]
struct KangarooScenePrepared;

#[derive(Component)]
struct KangarooBone {
    owner: Entity,
    joint: JointMotion,
    rest_rotation: Quat,
}

#[derive(Clone, Copy)]
enum JointMotion {
    HipLeft,
    HipRight,
    LegLeft,
    LegRight,
    FootLeft,
    FootRight,
    ShoulderLeft,
    ShoulderRight,
    ArmLeft,
    ArmRight,
    ForearmLeft,
    ForearmRight,
    PawLeft,
    PawRight,
    Pelvis,
    Chest,
    Tail(u8),
    Head,
}

type WildlifePlayerTransforms<'w, 's> =
    Query<'w, 's, &'static Transform, (With<Player>, Without<Kangaroo>, Without<KangarooBone>)>;
type WildlifeOtherTransforms<'w, 's> =
    Query<'w, 's, &'static Transform, (Without<Player>, Without<Kangaroo>, Without<KangarooBone>)>;

#[derive(SystemParam)]
struct WildlifeUpdateContext<'w, 's> {
    time: Res<'w, Time>,
    configuration: Res<'w, GameConfiguration>,
    settings: Res<'w, WorldTerrainSettings>,
    active_world: Res<'w, ActiveGeneratedWorld>,
    neighborhood: Option<Res<'w, WorldChunkNeighborhood>>,
    driving: Res<'w, Driving>,
    players: WildlifePlayerTransforms<'w, 's>,
    other_transforms: WildlifeOtherTransforms<'w, 's>,
    asset_server: Res<'w, AssetServer>,
}

/// Adds opt-in kangaroos to generated, expandable Game3D worlds.
pub(crate) struct WildlifePlugin;

impl Plugin for WildlifePlugin {
    fn build(&self, app: &mut App) {
        let enabled = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .is_some_and(|settings| settings.enabled && settings.procedural);
        if enabled {
            app.init_resource::<WildlifePopulation>().add_systems(
                Update,
                (
                    update_kangaroo_population,
                    prepare_kangaroo_scenes.run_if(has_unprepared_kangaroo_scenes),
                    animate_kangaroo_bones.run_if(has_kangaroo_bones),
                )
                    .chain(),
            );
        }
    }
}

fn has_unprepared_kangaroo_scenes(
    kangaroos: Query<(), (With<Kangaroo>, Without<KangarooScenePrepared>)>,
) -> bool {
    !kangaroos.is_empty()
}

fn has_kangaroo_bones(bones: Query<(), With<KangarooBone>>) -> bool {
    !bones.is_empty()
}

/// Keep a random-sized population inside loaded chunks and the vegetation view radius.
fn update_kangaroo_population(
    mut commands: Commands,
    context: WildlifeUpdateContext,
    mut population: ResMut<WildlifePopulation>,
    mut kangaroos: Query<(Entity, &mut Transform, &mut Kangaroo), With<Kangaroo>>,
) {
    let max_count = context
        .configuration
        .max_wildlife_count
        .min(MAX_WILDLIFE_COUNT);
    if !context.configuration.kangaroos_enabled {
        for (entity, _, _) in &mut kangaroos {
            commands.entity(entity).despawn();
        }
        population.enabled = Some(false);
        population.max_count = Some(max_count);
        population.target_count = 0;
        return;
    }

    let Some(world) = context.active_world.0.as_ref() else {
        return;
    };
    let seed = world.seed();
    let world_changed = population.world_seed != Some(seed)
        || population.world_center != Some(context.settings.center);
    if world_changed {
        for (entity, _, _) in &mut kangaroos {
            commands.entity(entity).despawn();
        }
        population.world_seed = Some(seed);
        population.world_center = Some(context.settings.center);
        population.random_state = u64::from(seed) ^ 0x4B41_4E47_4152_4F4F;
        population.next_id = 0;
    }

    let settings_changed = population.enabled != Some(true)
        || population.max_count != Some(max_count)
        || world_changed;
    if settings_changed {
        population.target_count = random_population_count(max_count, &mut population.random_state);
        population.enabled = Some(true);
        population.max_count = Some(max_count);
    }

    let Some(neighborhood) = context.neighborhood.as_deref() else {
        return;
    };
    let player_transform = context
        .driving
        .vehicle
        .and_then(|entity| context.other_transforms.get(entity).ok())
        .or_else(|| context.players.iter().next());
    let Some(player_transform) = player_transform else {
        return;
    };
    let player_position = Vec2::new(
        player_transform.translation.x,
        player_transform.translation.z,
    );
    let view_distance = context
        .configuration
        .tree_view_distance_m
        .clamp(50, TREE_VIEW_DISTANCE_MAX_M) as f32;
    let view_distance_squared = view_distance * view_distance;
    let mut occupied_positions = Vec::with_capacity(population.target_count as usize);
    let mut alive_count = 0;

    for (entity, mut transform, mut kangaroo) in &mut kangaroos {
        if world_changed {
            continue;
        }
        let position = Vec2::new(transform.translation.x, transform.translation.z);
        let loaded =
            neighborhood.contains_render_position(transform.translation.x, transform.translation.z);
        if alive_count >= population.target_count
            || !loaded
            || position.distance_squared(player_position) > view_distance_squared
        {
            commands.entity(entity).despawn();
            continue;
        }

        if within_wildlife_active_radius(position.distance_squared(player_position)) {
            update_kangaroo(
                &mut kangaroo,
                &mut transform,
                player_position,
                neighborhood,
                context.settings.center,
                context.time.delta_secs(),
            );
        }
        let moved_position = Vec2::new(transform.translation.x, transform.translation.z);
        occupied_positions.push(moved_position);
        alive_count += 1;
    }

    if alive_count < population.target_count {
        let loaded_chunks: Vec<_> = neighborhood.chunks.keys().copied().collect();
        let scene = context
            .asset_server
            .load(GltfAssetLabel::Scene(0).from_asset(KANGAROO_MODEL));
        for _ in alive_count..population.target_count {
            let Some(transform) = random_spawn_transform(
                neighborhood,
                context.settings.center,
                player_position,
                view_distance,
                &loaded_chunks,
                &occupied_positions,
                &mut population.random_state,
            ) else {
                break;
            };
            let id = population.next_id;
            population.next_id = population.next_id.wrapping_add(1);
            let animal_seed = population.random_state ^ id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let position = Vec2::new(transform.translation.x, transform.translation.z);
            occupied_positions.push(position);
            commands.spawn((
                Kangaroo::new(animal_seed),
                WorldAssetRoot(scene.clone()),
                transform,
                Visibility::Visible,
            ));
        }
    }
}

impl Kangaroo {
    fn new(mut random_state: u64) -> Self {
        let angle = next_random(&mut random_state) * TAU;
        let phase = next_random(&mut random_state) * TAU;
        Self {
            random_state,
            direction: Vec2::new(angle.cos(), angle.sin()),
            gait: Gait::Walk,
            gait_seconds: 0.0,
            phase,
        }
    }
}

/// Move over sampled terrain, alternating between wandering gaits and fleeing the player.
fn update_kangaroo(
    kangaroo: &mut Kangaroo,
    transform: &mut Transform,
    player_position: Vec2,
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    delta_seconds: f32,
) {
    let current_position = Vec2::new(transform.translation.x, transform.translation.z);
    let away_from_player = current_position - player_position;
    let distance_squared = away_from_player.length_squared();

    if player_is_close(distance_squared) {
        kangaroo.gait = Gait::Flee;
        kangaroo.gait_seconds = 0.6;
        kangaroo.direction = direction_away_from_player(
            current_position,
            player_position,
            &mut kangaroo.random_state,
        );
    } else if kangaroo.gait == Gait::Flee {
        if distance_squared <= ESCAPE_DISTANCE_M * ESCAPE_DISTANCE_M {
            kangaroo.gait_seconds = 0.6;
        } else {
            kangaroo.gait_seconds = 0.0;
        }
    }

    if kangaroo.gait != Gait::Flee {
        kangaroo.gait_seconds -= delta_seconds;
    }
    if kangaroo.gait_seconds <= 0.0 {
        choose_wander_gait(kangaroo);
    }

    let frequency = match kangaroo.gait {
        Gait::Walk => 1.65,
        Gait::Hop => 1.0,
        Gait::Rest => 0.6,
        Gait::Flee => 1.25,
    };
    kangaroo.phase = (kangaroo.phase + delta_seconds * frequency * TAU).rem_euclid(TAU);
    let speed = match kangaroo.gait {
        Gait::Walk => 1.2,
        Gait::Hop if bound_flight_progress(kangaroo.phase, Gait::Hop).is_some() => 3.1,
        Gait::Hop => 0.25,
        Gait::Rest => 0.0,
        Gait::Flee if bound_flight_progress(kangaroo.phase, Gait::Flee).is_some() => 6.0,
        Gait::Flee => 0.6,
    };
    let proposed = current_position + kangaroo.direction * speed * delta_seconds;
    let proposed_height =
        terrain_height_at_render(neighborhood, world_center, proposed.x, proposed.y);
    if let Some(height) = proposed_height {
        transform.translation.x = proposed.x;
        transform.translation.z = proposed.y;
        transform.translation.y = height;
    } else if speed > 0.0 {
        kangaroo.direction = -kangaroo.direction;
    }
    let height = proposed_height.unwrap_or_else(|| {
        terrain_height_at_render(
            neighborhood,
            world_center,
            transform.translation.x,
            transform.translation.z,
        )
        .unwrap_or(transform.translation.y)
    });

    let bob = match kangaroo.gait {
        Gait::Hop | Gait::Flee => bound_jump_height(kangaroo.gait, kangaroo.phase),
        Gait::Walk => kangaroo.phase.sin().abs() * 0.025,
        Gait::Rest => kangaroo.phase.sin().abs() * 0.012,
    };
    transform.translation.y = height + bob;

    let yaw = (-kangaroo.direction.x).atan2(-kangaroo.direction.y);
    let flight = bound_flight_progress(kangaroo.phase, kangaroo.gait).unwrap_or(0.0);
    let compression = bound_ground_compression(kangaroo.phase, kangaroo.gait);
    let lean = match kangaroo.gait {
        Gait::Walk | Gait::Rest => 0.0,
        Gait::Hop => -0.03 + flight * 0.08 - compression * 0.03,
        Gait::Flee => -0.08 + flight * 0.12 - compression * 0.05,
    };
    transform.rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(lean);
}

fn player_is_close(distance_squared: f32) -> bool {
    distance_squared <= FLEE_DISTANCE_M * FLEE_DISTANCE_M
}

fn direction_away_from_player(
    animal_position: Vec2,
    player_position: Vec2,
    random_state: &mut u64,
) -> Vec2 {
    let away = animal_position - player_position;
    if away.length_squared() > f32::EPSILON {
        away.normalize()
    } else {
        random_direction(random_state)
    }
}

fn choose_wander_gait(kangaroo: &mut Kangaroo) {
    let choice = next_random(&mut kangaroo.random_state);
    kangaroo.direction = random_direction(&mut kangaroo.random_state);
    if choice < 0.52 {
        kangaroo.gait = Gait::Walk;
        kangaroo.gait_seconds = random_between(&mut kangaroo.random_state, 2.5, 6.0);
    } else if choice < 0.88 {
        kangaroo.gait = Gait::Hop;
        kangaroo.gait_seconds = random_between(&mut kangaroo.random_state, 1.2, 2.8);
    } else {
        kangaroo.gait = Gait::Rest;
        kangaroo.gait_seconds = random_between(&mut kangaroo.random_state, 1.0, 2.5);
    }
}

fn random_direction(random_state: &mut u64) -> Vec2 {
    let angle = next_random(random_state) * TAU;
    Vec2::new(angle.cos(), angle.sin())
}

fn terrain_height_at_render(
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    x: f32,
    z: f32,
) -> Option<f32> {
    let (origin_x, origin_z) = world_center.world_origin_metres();
    let world_x = origin_x + CHUNK_SIZE_METRES * 0.5 + f64::from(x);
    let world_z = origin_z + CHUNK_SIZE_METRES * 0.5 + f64::from(z);
    let coord = ChunkCoord::from_world_position(world_x, world_z).ok()?;
    let chunk = neighborhood.chunks.get(&coord)?;
    let (local_x, local_z) = ChunkCoord::local_position(world_x, world_z).ok()?;
    chunk.sample_height(local_x, local_z).ok()
}

/// Find a loaded-terrain spawn point outside the player's safety radius.
fn random_spawn_transform(
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    player_position: Vec2,
    view_distance: f32,
    loaded_chunks: &[ChunkCoord],
    occupied_positions: &[Vec2],
    random_state: &mut u64,
) -> Option<Transform> {
    if loaded_chunks.is_empty() {
        return None;
    }
    let view_distance_squared = view_distance * view_distance;
    let clearance = (view_distance * 0.5).clamp(FLEE_DISTANCE_M + 10.0, SPAWN_CLEARANCE_M);
    let clearance_squared = clearance * clearance;
    let spacing_squared = MIN_HERD_SPACING_M * MIN_HERD_SPACING_M;
    let (center_x, center_z) = world_center.world_origin_metres();
    let render_origin_x = center_x + CHUNK_SIZE_METRES * 0.5;
    let render_origin_z = center_z + CHUNK_SIZE_METRES * 0.5;

    for _ in 0..SPAWN_ATTEMPTS {
        let chunk_index = (next_random(random_state) * loaded_chunks.len() as f32) as usize;
        let coord = loaded_chunks[chunk_index.min(loaded_chunks.len() - 1)];
        let (chunk_x, chunk_z) = coord.world_origin_metres();
        let local_x = next_random(random_state) as f64 * CHUNK_SIZE_METRES;
        let local_z = next_random(random_state) as f64 * CHUNK_SIZE_METRES;
        let world_x = chunk_x + local_x;
        let world_z = chunk_z + local_z;
        let position = Vec2::new(
            (world_x - render_origin_x) as f32,
            (world_z - render_origin_z) as f32,
        );
        let distance_squared = position.distance_squared(player_position);
        if distance_squared < clearance_squared || distance_squared > view_distance_squared {
            continue;
        }
        if occupied_positions
            .iter()
            .any(|existing| existing.distance_squared(position) < spacing_squared)
        {
            continue;
        }
        let Some(chunk) = neighborhood.chunks.get(&coord) else {
            continue;
        };
        let Ok(height) = chunk.sample_height(local_x, local_z) else {
            continue;
        };
        let angle = next_random(random_state) * TAU;
        return Some(
            Transform::from_xyz(position.x, height, position.y)
                .with_rotation(Quat::from_rotation_y(angle)),
        );
    }
    None
}

fn random_population_count(max_count: u32, random_state: &mut u64) -> u32 {
    if max_count == 0 {
        return 0;
    }
    let max_count = max_count.min(MAX_WILDLIFE_COUNT);
    1 + (next_random(random_state) * max_count as f32).floor() as u32
}

fn random_between(random_state: &mut u64, min: f32, max: f32) -> f32 {
    min + (max - min) * next_random(random_state)
}

fn next_random(random_state: &mut u64) -> f32 {
    *random_state = random_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = *random_state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    (value >> 40) as f32 / (1_u32 << 24) as f32
}

/// The bundled kangaroo is rigged but has no animation clips, so animate its
/// joints directly and hide unrelated objects exported in the same scene.
type UnpreparedKangarooSceneQuery<'w, 's> =
    Query<'w, 's, (Entity, &'static Children), (With<Kangaroo>, Without<KangarooScenePrepared>)>;

fn prepare_kangaroo_scenes<'w, 's>(
    mut commands: Commands,
    kangaroos: UnpreparedKangarooSceneQuery<'w, 's>,
    hierarchy: Query<(Option<&Children>, Option<&Name>, Option<&Transform>)>,
) {
    for (owner, children) in &kangaroos {
        let roots: Vec<_> = children.iter().collect();
        let mut pending: Vec<_> = roots.iter().map(|root| (*root, *root)).collect();
        let mut descendants = Vec::new();
        let mut armature_branch = None;
        while let Some((entity, root)) = pending.pop() {
            descendants.push(entity);
            let Ok((children, name, _)) = hierarchy.get(entity) else {
                continue;
            };
            if name.is_some_and(|name| name.as_str() == "Armature") {
                armature_branch = Some(root);
            }
            if let Some(children) = children {
                pending.extend(children.iter().map(|child| (child, root)));
            }
        }
        if descendants.is_empty() {
            continue;
        }

        if let Some(armature_branch) = armature_branch {
            for root in roots.iter().filter(|root| **root != armature_branch) {
                commands.entity(*root).insert(Visibility::Hidden);
            }
        }

        let mut joint_count = 0;
        for entity in descendants {
            let Ok((_, Some(name), Some(transform))) = hierarchy.get(entity) else {
                continue;
            };
            if let Some(joint) = joint_motion(name.as_str()) {
                commands.entity(entity).insert(KangarooBone {
                    owner,
                    joint,
                    rest_rotation: transform.rotation,
                });
                joint_count += 1;
            }
        }
        if joint_count == 0 {
            crate::logging::warning(
                "wildlife",
                "Kangaroo scene has no recognized rig joints; procedural animation is disabled.",
            );
        }
        commands.entity(owner).insert(KangarooScenePrepared);
    }
}

fn joint_motion(name: &str) -> Option<JointMotion> {
    Some(match name {
        "hip.l" => JointMotion::HipLeft,
        "hip.r" => JointMotion::HipRight,
        "leg.l" => JointMotion::LegLeft,
        "Bone.007" => JointMotion::LegRight,
        "foot.l" => JointMotion::FootLeft,
        "Bone.008" => JointMotion::FootRight,
        "shoulder.l" => JointMotion::ShoulderLeft,
        "shoulder.r" => JointMotion::ShoulderRight,
        "upper_arm.l" => JointMotion::ArmLeft,
        "upper_arm.r" => JointMotion::ArmRight,
        "fore_arm.l" => JointMotion::ForearmLeft,
        "fore_arm.r" => JointMotion::ForearmRight,
        "paw.l" => JointMotion::PawLeft,
        "paw.r" => JointMotion::PawRight,
        "pelvis" | "butt" => JointMotion::Pelvis,
        "chest" => JointMotion::Chest,
        "tail_part1" => JointMotion::Tail(1),
        "tail_part2" => JointMotion::Tail(2),
        "tail_part3" => JointMotion::Tail(3),
        "head" | "neck" => JointMotion::Head,
        _ => return None,
    })
}

#[derive(Default)]
struct KangarooAnimationClock {
    elapsed_seconds: f32,
}

fn animation_update_due(elapsed_seconds: &mut f32, delta_seconds: f32) -> bool {
    *elapsed_seconds += delta_seconds.max(0.0);
    if *elapsed_seconds < KANGAROO_ANIMATION_INTERVAL_SECONDS {
        return false;
    }
    *elapsed_seconds %= KANGAROO_ANIMATION_INTERVAL_SECONDS;
    true
}

fn within_wildlife_active_radius(distance_squared: f32) -> bool {
    distance_squared <= WILDLIFE_ACTIVE_RADIUS_M * WILDLIFE_ACTIVE_RADIUS_M
}

fn animate_kangaroo_bones(
    time: Res<Time>,
    mut clock: Local<KangarooAnimationClock>,
    driving: Res<Driving>,
    players: WildlifePlayerTransforms,
    other_transforms: WildlifeOtherTransforms,
    kangaroos: Query<(&Kangaroo, &Transform), Without<KangarooBone>>,
    mut bones: Query<(&mut Transform, &KangarooBone), Without<Kangaroo>>,
) {
    if !animation_update_due(&mut clock.elapsed_seconds, time.delta_secs()) {
        return;
    }
    let player_transform = driving
        .vehicle
        .and_then(|entity| other_transforms.get(entity).ok())
        .or_else(|| players.iter().next());
    let Some(player_transform) = player_transform else {
        return;
    };
    let player_position = Vec2::new(
        player_transform.translation.x,
        player_transform.translation.z,
    );
    for (mut transform, bone) in &mut bones {
        let Ok((kangaroo, owner_transform)) = kangaroos.get(bone.owner) else {
            continue;
        };
        let owner_position =
            Vec2::new(owner_transform.translation.x, owner_transform.translation.z);
        if !within_wildlife_active_radius(owner_position.distance_squared(player_position)) {
            continue;
        }
        let angle = joint_angle(bone.joint, kangaroo.gait, kangaroo.phase);
        transform.rotation = bone.rest_rotation * Quat::from_rotation_x(angle);
    }
}

fn bound_flight_fraction(gait: Gait) -> Option<f32> {
    match gait {
        Gait::Hop => Some(0.64),
        Gait::Flee => Some(0.7),
        Gait::Walk | Gait::Rest => None,
    }
}

fn bound_flight_progress(phase: f32, gait: Gait) -> Option<f32> {
    let flight_fraction = bound_flight_fraction(gait)?;
    let cycle = phase.rem_euclid(TAU) / TAU;
    (cycle < flight_fraction).then_some(cycle / flight_fraction)
}

fn bound_jump_height(gait: Gait, phase: f32) -> f32 {
    let Some(progress) = bound_flight_progress(phase, gait) else {
        return 0.0;
    };
    let peak_height = match gait {
        Gait::Hop => 0.55,
        Gait::Flee => 0.78,
        Gait::Walk | Gait::Rest => return 0.0,
    };
    4.0 * peak_height * progress * (1.0 - progress)
}

fn bound_ground_compression(phase: f32, gait: Gait) -> f32 {
    let Some(flight_fraction) = bound_flight_fraction(gait) else {
        return 0.0;
    };
    let cycle = phase.rem_euclid(TAU) / TAU;
    if cycle < flight_fraction {
        0.0
    } else {
        1.0 - (cycle - flight_fraction) / (1.0 - flight_fraction)
    }
}

fn joint_angle(joint: JointMotion, gait: Gait, phase: f32) -> f32 {
    let stride = phase.sin();
    let side = match joint {
        JointMotion::HipLeft
        | JointMotion::LegLeft
        | JointMotion::FootLeft
        | JointMotion::ShoulderLeft
        | JointMotion::ArmLeft
        | JointMotion::ForearmLeft
        | JointMotion::PawLeft => 1.0,
        JointMotion::HipRight
        | JointMotion::LegRight
        | JointMotion::FootRight
        | JointMotion::ShoulderRight
        | JointMotion::ArmRight
        | JointMotion::ForearmRight
        | JointMotion::PawRight => -1.0,
        _ => 0.0,
    };
    let tuck = bound_flight_progress(phase, gait)
        .map(|progress| (std::f32::consts::PI * progress).sin())
        .unwrap_or(0.0);
    let compression = bound_ground_compression(phase, gait);
    let effort = if gait == Gait::Flee { 1.18 } else { 1.0 };

    match gait {
        Gait::Walk => match joint {
            JointMotion::HipLeft | JointMotion::HipRight => stride * side * 0.28,
            JointMotion::LegLeft | JointMotion::LegRight => (-stride * side).max(0.0) * 0.52,
            JointMotion::FootLeft | JointMotion::FootRight => stride * side * 0.24,
            JointMotion::ShoulderLeft | JointMotion::ShoulderRight => stride * side * 0.08,
            JointMotion::ArmLeft | JointMotion::ArmRight => -stride * side * 0.22,
            JointMotion::ForearmLeft | JointMotion::ForearmRight => stride * side * 0.3,
            JointMotion::PawLeft | JointMotion::PawRight => -stride * side * 0.12,
            JointMotion::Pelvis => stride * 0.025,
            JointMotion::Chest => -stride * 0.035,
            JointMotion::Tail(segment) => stride * f32::from(segment) * 0.045,
            JointMotion::Head => -stride * 0.025,
        },
        Gait::Hop | Gait::Flee => match joint {
            JointMotion::HipLeft | JointMotion::HipRight => {
                effort * (-0.12 + 0.34 * tuck - 0.12 * compression)
            }
            JointMotion::LegLeft | JointMotion::LegRight => {
                effort * (0.12 + 0.82 * tuck + 0.58 * compression)
            }
            JointMotion::FootLeft | JointMotion::FootRight => {
                effort * (-0.08 - 0.38 * tuck + 0.16 * compression)
            }
            JointMotion::ShoulderLeft | JointMotion::ShoulderRight => -0.08 - 0.12 * tuck,
            JointMotion::ArmLeft | JointMotion::ArmRight => -0.22 - 0.28 * tuck,
            JointMotion::ForearmLeft | JointMotion::ForearmRight => 0.16 + 0.32 * tuck,
            JointMotion::PawLeft | JointMotion::PawRight => -0.1 - 0.16 * tuck,
            JointMotion::Pelvis => 0.04 + 0.1 * tuck - 0.06 * compression,
            JointMotion::Chest => -0.04 - 0.12 * tuck,
            JointMotion::Tail(segment) => {
                let segment = f32::from(segment);
                segment * (0.12 - 0.2 * tuck + 0.08 * compression)
            }
            JointMotion::Head => 0.04 - 0.08 * tuck,
        },
        Gait::Rest => match joint {
            JointMotion::Head => stride * 0.025,
            JointMotion::Chest => stride * 0.01,
            JointMotion::Tail(segment) => stride * f32::from(segment) * 0.018,
            _ => 0.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated_world::GeneratedWorld;

    #[test]
    fn kangaroo_rig_joints_are_recognized_and_hops_move_the_legs() {
        let rig_joints = [
            "hip.l",
            "hip.r",
            "leg.l",
            "Bone.007",
            "foot.l",
            "Bone.008",
            "shoulder.l",
            "shoulder.r",
            "upper_arm.l",
            "upper_arm.r",
            "fore_arm.l",
            "fore_arm.r",
            "paw.l",
            "paw.r",
            "pelvis",
            "chest",
            "tail_part1",
            "tail_part2",
            "tail_part3",
            "head",
            "neck",
        ];
        assert!(rig_joints.iter().all(|name| joint_motion(name).is_some()));

        let tucked_leg = joint_angle(JointMotion::LegLeft, Gait::Hop, TAU * 0.32);
        let planted_leg = joint_angle(JointMotion::LegLeft, Gait::Hop, TAU * 0.9);
        assert!((tucked_leg - planted_leg).abs() > 0.5);
        assert!(bound_jump_height(Gait::Hop, TAU * 0.32) > 0.5);
        assert_eq!(bound_jump_height(Gait::Hop, TAU * 0.8), 0.0);
    }

    #[test]
    fn wildlife_population_is_random_but_never_exceeds_its_configured_maximum() {
        let mut state = 42;
        let counts: Vec<_> = (0..100)
            .map(|_| random_population_count(8, &mut state))
            .collect();
        assert!(counts.iter().all(|count| (1..=8).contains(count)));
        assert!(counts.iter().any(|count| *count < 8));

        assert_eq!(random_population_count(0, &mut state), 0);
        assert!(random_population_count(MAX_WILDLIFE_COUNT + 1, &mut state) <= MAX_WILDLIFE_COUNT);
    }

    #[test]
    fn kangaroos_flee_within_fifteen_metres() {
        assert!(player_is_close(15.0_f32.powi(2)));
        assert!(!player_is_close(15.1_f32.powi(2)));
        let mut random_state = 1;
        let flee_direction =
            direction_away_from_player(Vec2::new(10.0, 0.0), Vec2::ZERO, &mut random_state);
        assert!(flee_direction.dot(Vec2::X) > 0.99);
    }

    #[test]
    fn distant_wildlife_is_paused_and_bone_animation_is_limited_to_thirty_hz() {
        let active_radius_squared = WILDLIFE_ACTIVE_RADIUS_M.powi(2);
        assert!(within_wildlife_active_radius(active_radius_squared));
        assert!(!within_wildlife_active_radius(
            (WILDLIFE_ACTIVE_RADIUS_M + 0.1).powi(2)
        ));

        let mut elapsed = 0.0;
        assert!(!animation_update_due(&mut elapsed, 1.0 / 60.0));
        assert!(animation_update_due(&mut elapsed, 1.0 / 60.0));
        assert!(!animation_update_due(&mut elapsed, 1.0 / 60.0));
        assert!(animation_update_due(&mut elapsed, 1.0 / 60.0));
    }

    #[test]
    fn kangaroo_spawns_inside_loaded_chunks_away_from_player_and_in_view() {
        let world = GeneratedWorld::parse(include_str!("../../data/world3d.xml")).unwrap();
        let mut chunks = std::collections::BTreeMap::new();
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
        let loaded_chunks: Vec<_> = neighborhood.chunks.keys().copied().collect();
        let player_position = Vec2::ZERO;
        let mut random_state = 101;
        let transform = random_spawn_transform(
            &neighborhood,
            ChunkCoord::new(0, 0),
            player_position,
            300.0,
            &loaded_chunks,
            &[],
            &mut random_state,
        )
        .expect("generated chunks should provide a suitable spawn point");
        let animal_position = Vec2::new(transform.translation.x, transform.translation.z);

        assert!(animal_position.distance(player_position) >= FLEE_DISTANCE_M + 10.0);
        assert!(animal_position.distance(player_position) <= 300.0);
        assert!(neighborhood.contains_render_position(animal_position.x, animal_position.y));
        assert_eq!(transform.scale, Vec3::ONE);
    }
}
