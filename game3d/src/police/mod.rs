//! Police officers and their patrol, search, pursuit, and arrest behaviour.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use avian3d::prelude::{SpatialQuery, SpatialQueryFilter};
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::math::Dir3;
use bevy::prelude::*;

use crate::configuration::GameConfiguration;
use crate::maps::TerrainHeights;
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::player::{Player, STAND_OFFSET};
use crate::terrain::{HeightSource, TerrainConfig};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const OFFICER_MODEL: &str = "3D/characters/mtt_police_character1.glb";
const PISTOL_MODEL: &str = "3D/misc/mtt_pistol_basic_generic1.glb";
const POLICE_MOVEMENT_THRESHOLD: f32 = 0.15;
const POLICE_RUN_THRESHOLD_MPS: f32 = 4.8;
const POLICE_MOVING_ANIMATION_SPEED: f32 = 1.4;
const MAX_WANTED_LEVEL: u32 = 10;
const SIGHT_RANGE: f32 = 30.0;
const HALF_FIELD_OF_VIEW: f32 = PI / 3.0;
const SPAWN_RADIUS: f32 = 36.0;
const ARREST_DISTANCE: f32 = 1.8;
const OFFICER_EYE_HEIGHT: f32 = 0.72;
const PLAYER_SIGHT_TARGET_HEIGHT: f32 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoliceState {
    Patrol,
    Searching,
    Pursuing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PoliceGait {
    Idle,
    Walk,
    Run,
}

#[derive(Resource)]
struct PoliceCharacterAnimations {
    graph: Handle<AnimationGraph>,
    idle: AnimationNodeIndex,
    walk: AnimationNodeIndex,
    run: AnimationNodeIndex,
}

#[derive(Component)]
struct PoliceOfficer {
    state: PoliceState,
    home_position: Vec3,
    last_known_player_position: Vec3,
    waypoint: Vec3,
    waypoint_timer: f32,
    scan_phase: f32,
    random_seed: u32,
    weapon: Entity,
    animation_last_translation: Option<Vec3>,
    active_gait: Option<PoliceGait>,
}

#[derive(Component)]
struct PoliceWeapon;

#[derive(SystemParam)]
struct PoliceSpawnContext<'w> {
    configuration: Res<'w, GameConfiguration>,
    terrain: Res<'w, TerrainConfig>,
    heights: Res<'w, TerrainHeights>,
    world_settings: Option<Res<'w, WorldTerrainSettings>>,
    world_chunks: Option<Res<'w, WorldChunkNeighborhood>>,
}

#[derive(SystemParam)]
struct PoliceUpdateContext<'w> {
    configuration: ResMut<'w, GameConfiguration>,
    notifications: ResMut<'w, NotificationCenter>,
    terrain: Res<'w, TerrainConfig>,
    heights: Res<'w, TerrainHeights>,
    world_settings: Option<Res<'w, WorldTerrainSettings>>,
    world_chunks: Option<Res<'w, WorldChunkNeighborhood>>,
}

/// Adds officers once a wanted level is active and updates their behaviour.
pub(crate) struct PolicePlugin;

impl Plugin for PolicePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_police_character_animations)
            .add_systems(Update, (maintain_officers, update_officers).chain())
            .add_systems(Update, update_officer_animation.after(update_officers));
    }
}

fn load_police_character_animations(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut animation_graphs: ResMut<Assets<AnimationGraph>>,
) {
    // The police GLB exports Action, run, and walk at animation indices 0, 3, and 4.
    let (graph, nodes) = AnimationGraph::from_clips([
        asset_server.load(GltfAssetLabel::Animation(0).from_asset(OFFICER_MODEL)),
        asset_server.load(GltfAssetLabel::Animation(4).from_asset(OFFICER_MODEL)),
        asset_server.load(GltfAssetLabel::Animation(3).from_asset(OFFICER_MODEL)),
    ]);
    commands.insert_resource(PoliceCharacterAnimations {
        graph: animation_graphs.add(graph),
        idle: nodes[0],
        walk: nodes[1],
        run: nodes[2],
    });
}

// Keep officers in the world after an arrest so they can return to patrol.
// The wanted level controls how many are added, up to the configured maximum.
fn maintain_officers(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    context: PoliceSpawnContext,
    players: Query<&Transform, With<Player>>,
    officers: Query<(), With<PoliceOfficer>>,
) {
    let wanted_level = context.configuration.wanted_level.min(MAX_WANTED_LEVEL);
    if wanted_level == 0 {
        return;
    }
    let Ok(player_transform) = players.single() else {
        return;
    };
    let existing = officers.iter().count();
    if existing >= wanted_level as usize {
        return;
    }

    let world_mode = context
        .world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled);
    let player_position = player_transform.translation;
    let officer_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(OFFICER_MODEL));
    let pistol_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(PISTOL_MODEL));
    for index in existing..wanted_level as usize {
        let angle = index as f32 / wanted_level as f32 * TAU;
        let mut position = player_position
            + Vec3::new(angle.cos() * SPAWN_RADIUS, 0.0, angle.sin() * SPAWN_RADIUS);
        if !world_mode {
            let extent = context.terrain.size * 0.5 - Vec2::splat(2.0);
            let extent = extent.max(Vec2::ZERO);
            position.x = position.x.clamp(-extent.x, extent.x);
            position.z = position.z.clamp(-extent.y, extent.y);
        }
        position.y = sample_ground_height(
            position,
            &context.heights,
            world_mode,
            context.world_chunks.as_deref(),
        ) + STAND_OFFSET;

        let toward_player = player_position - position;
        let heading = heading_towards(toward_player);
        let weapon = commands
            .spawn((
                PoliceWeapon,
                WorldAssetRoot(pistol_scene.clone()),
                Transform::from_xyz(0.28, 0.18, -0.22)
                    .with_rotation(Quat::from_rotation_y(PI / 2.0)),
                Visibility::Hidden,
            ))
            .id();
        let model = commands
            .spawn((
                WorldAssetRoot(officer_scene.clone()),
                Transform::from_xyz(0.0, -STAND_OFFSET, 0.0),
                Visibility::default(),
            ))
            .id();
        let officer = commands
            .spawn((
                PoliceOfficer {
                    state: PoliceState::Searching,
                    home_position: position,
                    last_known_player_position: player_position,
                    waypoint: player_position,
                    waypoint_timer: 30.0,
                    scan_phase: index as f32,
                    random_seed: index as u32 + 1,
                    weapon,
                    animation_last_translation: Some(position),
                    active_gait: None,
                },
                Transform::from_translation(position).with_rotation(Quat::from_rotation_y(heading)),
                Visibility::default(),
            ))
            .id();
        commands.entity(officer).add_children(&[model, weapon]);
        crate::logging::note(
            "police",
            &format!(
                "Spawned officer {} at wanted level {wanted_level}",
                index + 1
            ),
        );
    }
}

// Choose patrol/search/pursuit from current visibility, move across the
// sampled terrain, and clear the wanted level when an officer reaches the player.
fn update_officers(
    time: Res<Time>,
    mut context: PoliceUpdateContext,
    players: Query<(Entity, &Transform), With<Player>>,
    mut officers: Query<(Entity, &mut Transform, &mut PoliceOfficer), Without<Player>>,
    mut weapons: Query<&mut Visibility, With<PoliceWeapon>>,
    spatial: SpatialQuery,
) {
    let Ok((player_entity, player_transform)) = players.single() else {
        return;
    };
    let player_position = player_transform.translation;
    let world_mode = context
        .world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled);
    let delta = time.delta_secs().clamp(0.0, 0.1);

    for (entity, mut transform, mut officer) in &mut officers {
        let wanted_level = context.configuration.wanted_level.min(MAX_WANTED_LEVEL);
        let player_distance = horizontal_distance(transform.translation, player_position);
        if wanted_level > 0 && player_distance <= ARREST_DISTANCE {
            context.configuration.wanted_level = 0;
            context.notifications.notify_with_level(
                NotificationLevel::Success,
                "You've been arrested. Your wanted level was cleared.",
            );
            crate::logging::note("police", "Player arrested; wanted level cleared");
        }
        let wanted_level = context.configuration.wanted_level.min(MAX_WANTED_LEVEL);
        let can_see_player = wanted_level > 0
            && inside_vision_cone(transform.translation, transform.rotation, player_position)
            && has_clear_line_of_sight(
                &spatial,
                entity,
                player_entity,
                transform.translation,
                player_position,
            );
        let next_state = state_for(wanted_level, can_see_player);
        if officer.state == PoliceState::Patrol && wanted_level > 0 {
            officer.last_known_player_position = player_position;
        }
        if can_see_player {
            officer.last_known_player_position = player_position;
        }
        if officer.state != next_state {
            officer.state = next_state;
            officer.waypoint_timer = 0.0;
            officer.waypoint = match next_state {
                PoliceState::Patrol => officer.home_position,
                PoliceState::Searching => officer.last_known_player_position,
                PoliceState::Pursuing => player_position,
            };
            if let Ok(mut visibility) = weapons.get_mut(officer.weapon) {
                *visibility = if next_state == PoliceState::Pursuing {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
            }
        }

        if officer.state == PoliceState::Pursuing {
            officer.waypoint = player_position;
        } else {
            officer.waypoint_timer -= delta;
            let distance_to_waypoint = horizontal_distance(transform.translation, officer.waypoint);
            if officer.waypoint_timer <= 0.0 || distance_to_waypoint <= 1.0 {
                let (centre, radius, duration) = match officer.state {
                    PoliceState::Patrol => (officer.home_position, 12.0, 3.5),
                    PoliceState::Searching => (officer.last_known_player_position, 7.0, 2.5),
                    PoliceState::Pursuing => unreachable!(),
                };
                officer.waypoint = random_waypoint(centre, radius, &mut officer.random_seed);
                officer.waypoint_timer = duration + random_unit(&mut officer.random_seed) * 2.0;
            }
        }

        let to_waypoint = officer.waypoint - transform.translation;
        let direction = Vec2::new(to_waypoint.x, to_waypoint.z);
        let distance = direction.length();
        let speed = match officer.state {
            PoliceState::Patrol => 2.2,
            PoliceState::Searching => 3.5,
            PoliceState::Pursuing => 6.5,
        };
        let mut heading = transform.rotation.to_euler(EulerRot::YXZ).0;
        if distance > 0.5 {
            let direction = direction / distance;
            let step = (speed * delta).min(distance);
            transform.translation.x += direction.x * step;
            transform.translation.z += direction.y * step;
            heading = turn_towards(
                heading,
                heading_towards(Vec3::new(direction.x, 0.0, direction.y)),
                4.5 * delta,
            );
        } else {
            officer.scan_phase += delta;
            let scan_centre =
                heading_towards(officer.last_known_player_position - transform.translation);
            heading = turn_towards(
                heading,
                scan_centre + officer.scan_phase.sin() * 0.8,
                2.0 * delta,
            );
        }
        transform.translation =
            clamp_to_terrain(transform.translation, &context.terrain, world_mode);
        transform.translation.y = sample_ground_height(
            transform.translation,
            &context.heights,
            world_mode,
            context.world_chunks.as_deref(),
        ) + STAND_OFFSET;
        transform.rotation = Quat::from_rotation_y(heading);
    }
}

fn update_officer_animation(
    time: Res<Time>,
    animations: Res<PoliceCharacterAnimations>,
    mut commands: Commands,
    children: Query<&Children>,
    mut officers: Query<(Entity, &Transform, &mut PoliceOfficer), Without<Player>>,
    mut animation_players: Query<(
        Entity,
        &mut AnimationPlayer,
        Option<&mut AnimationTransitions>,
    )>,
) {
    let delta = time.delta_secs();
    for (entity, transform, mut officer) in &mut officers {
        let gait = officer
            .animation_last_translation
            .map_or(PoliceGait::Idle, |previous| {
                police_gait(previous, transform.translation, delta)
            });
        officer.animation_last_translation = Some(transform.translation);
        if officer.active_gait == Some(gait) {
            continue;
        }

        let animation = match gait {
            PoliceGait::Idle => animations.idle,
            PoliceGait::Walk => animations.walk,
            PoliceGait::Run => animations.run,
        };
        let speed = match gait {
            PoliceGait::Idle => 1.0,
            PoliceGait::Walk | PoliceGait::Run => POLICE_MOVING_ANIMATION_SPEED,
        };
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
            officer.active_gait = Some(gait);
            break;
        }
    }
}

fn police_gait(previous: Vec3, current: Vec3, delta_secs: f32) -> PoliceGait {
    if !delta_secs.is_finite() || delta_secs <= 0.0 || !previous.is_finite() || !current.is_finite()
    {
        return PoliceGait::Idle;
    }

    let horizontal_delta = Vec2::new(current.x - previous.x, current.z - previous.z);
    let speed = horizontal_delta.length() / delta_secs;
    if speed <= POLICE_MOVEMENT_THRESHOLD {
        PoliceGait::Idle
    } else if speed < POLICE_RUN_THRESHOLD_MPS {
        PoliceGait::Walk
    } else {
        PoliceGait::Run
    }
}

fn sample_ground_height(
    position: Vec3,
    heights: &TerrainHeights,
    world_mode: bool,
    world_chunks: Option<&WorldChunkNeighborhood>,
) -> f32 {
    if world_mode {
        world_chunks
            .and_then(|chunks| chunks.sample_render_height(position.x, position.z))
            .unwrap_or_else(|| heights.height(position.x, position.z))
    } else {
        heights.height(position.x, position.z)
    }
}

fn clamp_to_terrain(position: Vec3, terrain: &TerrainConfig, world_mode: bool) -> Vec3 {
    if world_mode {
        return position;
    }
    let extent = (terrain.size * 0.5 - Vec2::splat(2.0)).max(Vec2::ZERO);
    Vec3::new(
        position.x.clamp(-extent.x, extent.x),
        position.y,
        position.z.clamp(-extent.y, extent.y),
    )
}

fn inside_vision_cone(observer: Vec3, rotation: Quat, target: Vec3) -> bool {
    let offset = Vec2::new(target.x - observer.x, target.z - observer.z);
    let distance = offset.length();
    if distance <= f32::EPSILON || distance > SIGHT_RANGE {
        return false;
    }
    let forward = rotation * Vec3::NEG_Z;
    let forward = Vec2::new(forward.x, forward.z).normalize_or_zero();
    forward.dot(offset / distance) >= HALF_FIELD_OF_VIEW.cos()
}

fn has_clear_line_of_sight(
    spatial: &SpatialQuery,
    officer: Entity,
    player: Entity,
    observer: Vec3,
    target: Vec3,
) -> bool {
    let origin = observer + Vec3::Y * OFFICER_EYE_HEIGHT;
    let target = target + Vec3::Y * PLAYER_SIGHT_TARGET_HEIGHT;
    let ray = target - origin;
    let distance = ray.length();
    let Ok(direction) = Dir3::new(ray) else {
        return false;
    };
    let filter = SpatialQueryFilter::from_excluded_entities([officer]);
    spatial
        .cast_ray(origin, direction, distance, true, &filter)
        .is_some_and(|hit| hit.entity == player)
}

fn state_for(wanted_level: u32, can_see_player: bool) -> PoliceState {
    if wanted_level == 0 {
        PoliceState::Patrol
    } else if can_see_player {
        PoliceState::Pursuing
    } else {
        PoliceState::Searching
    }
}

fn horizontal_distance(first: Vec3, second: Vec3) -> f32 {
    Vec2::new(first.x - second.x, first.z - second.z).length()
}

fn heading_towards(direction: Vec3) -> f32 {
    (-direction.x).atan2(-direction.z)
}

fn turn_towards(current: f32, target: f32, max_step: f32) -> f32 {
    let difference = (target - current + PI).rem_euclid(TAU) - PI;
    current + difference.clamp(-max_step, max_step)
}

fn random_waypoint(centre: Vec3, radius: f32, seed: &mut u32) -> Vec3 {
    let angle = random_unit(seed) * TAU;
    let distance = 2.0 + random_unit(seed) * radius;
    centre + Vec3::new(angle.cos() * distance, 0.0, angle.sin() * distance)
}

fn random_unit(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as f32 / (u32::MAX >> 8) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn officers_only_see_targets_in_front_and_within_thirty_metres() {
        let observer = Vec3::ZERO;
        let facing_forward = Quat::IDENTITY;
        assert!(inside_vision_cone(
            observer,
            facing_forward,
            Vec3::new(0.0, 0.0, -30.0)
        ));
        assert!(!inside_vision_cone(
            observer,
            facing_forward,
            Vec3::new(0.0, 0.0, 30.0)
        ));
        assert!(!inside_vision_cone(
            observer,
            facing_forward,
            Vec3::new(0.0, 0.0, -30.1)
        ));
        assert!(!inside_vision_cone(
            observer,
            facing_forward,
            Vec3::new(28.0, 0.0, -2.0)
        ));
    }

    #[test]
    fn wanted_level_selects_patrol_search_and_pursuit_states() {
        assert_eq!(state_for(0, false), PoliceState::Patrol);
        assert_eq!(state_for(1, false), PoliceState::Searching);
        assert_eq!(state_for(10, true), PoliceState::Pursuing);
    }

    #[test]
    fn officer_gait_selects_idle_walk_and_run_from_horizontal_speed() {
        assert_eq!(
            police_gait(Vec3::ZERO, Vec3::new(0.0, 10.0, 0.0), 1.0),
            PoliceGait::Idle
        );
        assert_eq!(
            police_gait(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.5), 1.0),
            PoliceGait::Walk
        );
        assert_eq!(
            police_gait(Vec3::ZERO, Vec3::new(0.0, 0.0, 6.5), 1.0),
            PoliceGait::Run
        );
        assert_eq!(police_gait(Vec3::ZERO, Vec3::ONE, 0.0), PoliceGait::Idle);
    }

    #[test]
    fn officer_heading_uses_bevy_forward_convention_and_wraps_short_way() {
        assert!((heading_towards(Vec3::new(0.0, 0.0, -1.0))).abs() < 0.001);
        assert!((heading_towards(Vec3::new(1.0, 0.0, 0.0)) + PI / 2.0).abs() < 0.001);
        let turned = turn_towards(TAU - 0.1, 0.1, 0.15);
        assert!((turned - (TAU + 0.05)).abs() < 0.001);
    }
}
