//! Ambulance and paramedic response for downed players.

use crate::avatar::AvatarMode;
use crate::collision::{resolve_circle, CollisionWorld, WALKER_RADIUS};
use crate::downed::Downed;
use crate::drive::DriveState;
use crate::players::{Player, PlayerId};
use crate::status::PlayerStatus;
use crate::walk::WalkState;
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};

pub const MEDIC_BODY_FILE: &str = "2D/characters/cute_little_medic_guy1.png";
pub const AMBULANCE_FILE: &str = "2D/vehicles_full/toyota/toyota_landcruiser_2004_troop_carrier_ambulance_variant_stock1_top_down.png";
pub const UNCONSCIOUS_MESSAGE_FILE: &str = "2D/unconscious_message_text1.png";

const AMBULANCE_SIZE: Vec2 = Vec2::new(170.0, 74.1);
const MEDIC_SIZE: Vec2 = Vec2::splat(58.0);
const AMBULANCE_RADIUS: f32 = 52.0;
const AMBULANCE_SPEED: f32 = 230.0;
const AMBULANCE_STOP_DISTANCE: f32 = 12.0;
const AMBULANCE_OFFSET: f32 = 220.0;
const AMBULANCE_SPAWN_DISTANCE: f32 = 360.0;
const MEDIC_SPEED: f32 = 185.0;
const MEDIC_ACCELERATION: f32 = 600.0;
const MEDIC_REVIVE_RANGE: f32 = 46.0;
const MEDIC_REVIVE_SECONDS: f32 = 0.8;
const MEDIC_EXIT_DELAY_SECONDS: f32 = 0.55;
const MEDIC_RETURN_RANGE: f32 = 38.0;

#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
struct MedicalDispatched;

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct MedicalAmbulance {
    patient: Entity,
    pos: Vec2,
    destination: Vec2,
    heading: f32,
    parked: bool,
    returning: bool,
    exit_delay: f32,
    medics_spawned: bool,
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct MedicalMedic {
    patient: Entity,
    ambulance: Entity,
    pos: Vec2,
    vel: Vec2,
    heading: f32,
    revive_progress: f32,
    returning: bool,
}

#[derive(Debug, Clone, Copy)]
struct PatientState {
    id: PlayerId,
    downed: bool,
    dispatched: bool,
    pos: Vec2,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MedicalPlugin;

impl Plugin for MedicalPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            medical_response_system.after(crate::downed::DownedSet),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn medical_response_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    world: Option<Res<CollisionWorld>>,
    bus: Option<Res<crate::bus::BusResource>>,
    mut players: Query<(
        Entity,
        &Player,
        &AvatarMode,
        &mut DriveState,
        &mut WalkState,
        &mut PlayerStatus,
        Option<&Downed>,
        Option<&MedicalDispatched>,
    )>,
    mut ambulances: Query<(Entity, &mut MedicalAmbulance, &mut Transform), Without<MedicalMedic>>,
    mut medics: Query<(Entity, &mut MedicalMedic, &mut Transform), Without<MedicalAmbulance>>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.1);
    let patients: HashMap<Entity, PatientState> = players
        .iter_mut()
        .map(
            |(entity, player, avatar, car, feet, _, downed, dispatched)| {
                (
                    entity,
                    PatientState {
                        id: player.id,
                        downed: downed.is_some(),
                        dispatched: dispatched.is_some(),
                        pos: if avatar.on_foot() { feet.pos } else { car.pos },
                    },
                )
            },
        )
        .collect();

    // Send one response per knockdown. The deterministic approach direction
    // keeps couch players' ambulances from all appearing at the same angle.
    for (patient, state) in &patients {
        if !state.downed || state.dispatched {
            continue;
        }
        let direction = Vec2::from_angle(state.id.0 as f32 * 2.399_963_1 + 0.4).normalize_or_zero();
        let destination = state.pos - direction * AMBULANCE_OFFSET;
        let pos = state.pos - direction * AMBULANCE_SPAWN_DISTANCE;
        let heading = direction.to_angle();
        commands.spawn((
            Sprite {
                image: asset_server.load(AMBULANCE_FILE),
                custom_size: Some(AMBULANCE_SIZE),
                ..default()
            },
            Transform::from_xyz(pos.x, pos.y, 2.5)
                .with_rotation(Quat::from_rotation_z(heading + std::f32::consts::FRAC_PI_2)),
            MedicalAmbulance {
                patient: *patient,
                pos,
                destination,
                heading,
                parked: false,
                returning: false,
                exit_delay: MEDIC_EXIT_DELAY_SECONDS,
                medics_spawned: false,
            },
        ));
        commands.entity(*patient).insert(MedicalDispatched);
    }

    let statics = world
        .as_deref()
        .map(CollisionWorld::walk_statics)
        .unwrap_or_default();
    let ambulance_positions: HashMap<Entity, Vec2> = ambulances
        .iter()
        .map(|(entity, ambulance, _)| (entity, ambulance.pos))
        .collect();

    // Drive the ambulance into its nearby parking spot, then have two
    // paramedics leave it and approach the patient on foot.
    for (entity, mut ambulance, mut transform) in &mut ambulances {
        let Some(patient) = patients.get(&ambulance.patient) else {
            commands.entity(entity).despawn();
            continue;
        };
        if !patient.downed && !ambulance.returning {
            commands.entity(entity).despawn();
            continue;
        }
        if !ambulance.parked && dt > 0.0 {
            let delta = ambulance.destination - ambulance.pos;
            if delta.length() <= AMBULANCE_STOP_DISTANCE {
                ambulance.parked = true;
            } else {
                let goal = delta.normalize_or_zero();
                let local_statics = nearby_statics(ambulance.pos, &statics, 500.0);
                let direction = steer_around_obstacles(
                    ambulance.pos,
                    ambulance.destination,
                    AMBULANCE_RADIUS,
                    goal,
                    &local_statics,
                );
                ambulance.pos = step_ambulance_toward(
                    ambulance.pos,
                    direction,
                    delta.length(),
                    AMBULANCE_SPEED * dt,
                );
                ambulance.pos = resolve_circle(ambulance.pos, AMBULANCE_RADIUS, &local_statics);
                ambulance.heading = direction.to_angle();
                if ambulance.pos.distance(ambulance.destination) <= AMBULANCE_STOP_DISTANCE {
                    ambulance.parked = true;
                }
            }
        }
        if ambulance.parked && !ambulance.medics_spawned && dt > 0.0 {
            ambulance.exit_delay = (ambulance.exit_delay - dt).max(0.0);
            if ambulance.exit_delay <= 0.0 {
                let side = Vec2::from_angle(ambulance.heading + std::f32::consts::FRAC_PI_2);
                for offset in [-1.0, 1.0] {
                    let pos = ambulance.pos + side * (offset * 31.0);
                    commands.spawn((
                        Sprite {
                            image: asset_server.load(MEDIC_BODY_FILE),
                            custom_size: Some(MEDIC_SIZE),
                            ..default()
                        },
                        Transform::from_xyz(pos.x, pos.y, 3.3),
                        MedicalMedic {
                            patient: ambulance.patient,
                            pos,
                            vel: Vec2::ZERO,
                            heading: (patient.pos - pos).to_angle(),
                            revive_progress: 0.0,
                            ambulance: entity,
                            returning: false,
                        },
                    ));
                }
                ambulance.medics_spawned = true;
            }
        }
        transform.translation.x = ambulance.pos.x;
        transform.translation.y = ambulance.pos.y;
        transform.rotation = Quat::from_rotation_z(ambulance.heading + std::f32::consts::FRAC_PI_2);
    }

    let mut revived = HashSet::new();
    for (entity, mut medic, mut transform) in &mut medics {
        let patient = patients.get(&medic.patient);
        if patient.is_none() {
            commands.entity(entity).despawn();
            continue;
        }
        let patient = patient.expect("patient presence checked");
        if medic.returning || revived.contains(&medic.patient) {
            medic.returning = true;
            let Some(ambulance_pos) = ambulance_positions.get(&medic.ambulance).copied() else {
                commands.entity(entity).despawn();
                continue;
            };
            let delta = ambulance_pos - medic.pos;
            let distance = delta.length();
            if distance <= MEDIC_RETURN_RANGE {
                commands.entity(entity).despawn();
                continue;
            }
            if dt > 0.0 {
                let goal = delta.normalize_or_zero();
                let local_statics = nearby_statics(medic.pos, &statics, 400.0);
                let direction = steer_around_obstacles(
                    medic.pos,
                    ambulance_pos,
                    WALKER_RADIUS,
                    goal,
                    &local_statics,
                );
                let desired = direction * MEDIC_SPEED;
                let blend = 1.0 - (-MEDIC_ACCELERATION * dt / MEDIC_SPEED).exp();
                medic.vel = medic.vel.lerp(desired, blend);
                let velocity = medic.vel;
                medic.pos += velocity * dt;
                medic.pos = resolve_circle(medic.pos, WALKER_RADIUS, &local_statics);
                if medic.vel.length_squared() > 4.0 {
                    medic.heading = medic.vel.to_angle();
                }
            }
        } else if !patient.downed {
            commands.entity(entity).despawn();
        } else {
            let delta = patient.pos - medic.pos;
            let distance = delta.length();
            if distance <= MEDIC_REVIVE_RANGE {
                medic.vel = Vec2::ZERO;
                medic.revive_progress += dt;
                if medic.revive_progress >= MEDIC_REVIVE_SECONDS {
                    revived.insert(medic.patient);
                }
            } else {
                medic.revive_progress = 0.0;
                if dt > 0.0 {
                    let goal = delta.normalize_or_zero();
                    let local_statics = nearby_statics(medic.pos, &statics, 400.0);
                    let direction = steer_around_obstacles(
                        medic.pos,
                        patient.pos,
                        WALKER_RADIUS,
                        goal,
                        &local_statics,
                    );
                    let desired = direction * MEDIC_SPEED;
                    let blend = 1.0 - (-MEDIC_ACCELERATION * dt / MEDIC_SPEED).exp();
                    medic.vel = medic.vel.lerp(desired, blend);
                    let velocity = medic.vel;
                    medic.pos += velocity * dt;
                    medic.pos = resolve_circle(medic.pos, WALKER_RADIUS, &local_statics);
                    if medic.vel.length_squared() > 4.0 {
                        medic.heading = medic.vel.to_angle();
                    }
                }
            }
        }
        transform.translation.x = medic.pos.x;
        transform.translation.y = medic.pos.y;
        transform.rotation =
            Quat::from_rotation_z(medic.heading + crate::walk::WALKER_BASE_ROTATION);
    }

    for patient in &revived {
        if let Ok((_, player, _, mut car, mut feet, mut status, _, _)) = players.get_mut(*patient) {
            status.health = status.max_health;
            car.vel = Vec2::ZERO;
            car.speed = 0.0;
            feet.vel = Vec2::ZERO;
            commands.entity(*patient).remove::<Downed>();
            emit_revived(bus.as_deref(), player.id);
        }
    }
    for (_, mut medic, _) in &mut medics {
        if revived.contains(&medic.patient) {
            medic.returning = true;
        }
    }
    for (ambulance_entity, mut ambulance, _) in &mut ambulances {
        if revived.contains(&ambulance.patient) {
            ambulance.returning = true;
        }
        if ambulance.returning
            && !medics
                .iter()
                .any(|(_, medic, _)| medic.ambulance == ambulance_entity)
        {
            commands.entity(ambulance_entity).despawn();
        }
    }
    for (patient, state) in &patients {
        if !state.downed
            && (state.dispatched || revived.contains(patient))
            && !ambulances
                .iter()
                .any(|(_, ambulance, _)| ambulance.patient == *patient)
            && !medics.iter().any(|(_, medic, _)| medic.patient == *patient)
        {
            commands.entity(*patient).remove::<MedicalDispatched>();
        }
    }
}

fn step_ambulance_toward(pos: Vec2, direction: Vec2, target_distance: f32, max_step: f32) -> Vec2 {
    pos + direction * target_distance.min(max_step)
}

#[cfg(test)]
mod ambulance_motion_tests {
    use super::*;

    #[test]
    fn ambulance_clamps_its_last_step_to_the_destination() {
        let close = step_ambulance_toward(Vec2::ZERO, Vec2::X, 15.0, 23.0);
        assert_eq!(close, Vec2::new(15.0, 0.0));

        let farther = step_ambulance_toward(Vec2::ZERO, Vec2::X, 50.0, 23.0);
        assert_eq!(farther, Vec2::new(23.0, 0.0));
    }

    #[test]
    fn ambulance_steering_uses_the_collision_resolved_path_around_a_tree() {
        let tree = crate::collision::StaticCollider {
            shape: crate::collision::StaticShape::Circle {
                pos: Vec2::new(80.0, 0.0),
                radius: 20.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        };
        let direction = steer_around_obstacles(
            Vec2::ZERO,
            Vec2::new(300.0, 0.0),
            AMBULANCE_RADIUS,
            Vec2::X,
            &[tree],
        );
        let next = step_ambulance_toward(Vec2::ZERO, direction, 300.0, 20.0);
        let resolved = resolve_circle(next, AMBULANCE_RADIUS, &[tree]);
        assert!(resolved.x > 0.0, "ambulance should make forward progress");
        assert!(
            resolved.distance(tree_center(&tree)) >= AMBULANCE_RADIUS + 20.0 - 0.01,
            "ambulance should not remain embedded in the tree"
        );
    }

    fn tree_center(collider: &crate::collision::StaticCollider) -> Vec2 {
        match collider.shape {
            crate::collision::StaticShape::Circle { pos, .. } => pos,
            crate::collision::StaticShape::Rect { .. } => unreachable!(),
        }
    }
}

fn nearby_statics(
    pos: Vec2,
    statics: &[crate::collision::StaticCollider],
    radius: f32,
) -> Vec<crate::collision::StaticCollider> {
    statics
        .iter()
        .copied()
        .filter(|collider| match collider.shape {
            crate::collision::StaticShape::Circle {
                pos: obstacle,
                radius: r,
            } => pos.distance_squared(obstacle) <= (radius + r).powi(2),
            crate::collision::StaticShape::Rect {
                pos: obstacle,
                half,
                ..
            } => pos.distance_squared(obstacle) <= (radius + half.length()).powi(2),
        })
        .collect()
}

fn steer_around_obstacles(
    pos: Vec2,
    target: Vec2,
    radius: f32,
    goal: Vec2,
    statics: &[crate::collision::StaticCollider],
) -> Vec2 {
    if statics.is_empty() {
        return goal;
    }
    let mut best = goal;
    let mut best_score = f32::NEG_INFINITY;
    for step in -5..=5 {
        let direction = goal.rotate(Vec2::from_angle(step as f32 * 0.24));
        let predicted = pos + direction * radius * 2.5;
        let corrected = resolve_circle(predicted, radius, statics);
        let safe_direction = (corrected - pos).normalize_or_zero();
        let score = safe_direction.dot(goal) * 100.0 - corrected.distance(predicted) * 4.0;
        if score > best_score {
            best_score = score;
            best = safe_direction;
        }
    }
    if pos.distance_squared(target) <= 1.0 {
        Vec2::ZERO
    } else {
        best
    }
}

fn emit_revived(bus: Option<&crate::bus::BusResource>, player: PlayerId) {
    let Some(bus) = bus else {
        return;
    };
    if let Err(error) = bus.0.emit(
        "player.revived",
        serde_json::json!({ "player_id": player.0 }),
        "medical",
        false,
    ) {
        bevy::log::warn!("medical: could not emit player.revived: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    #[test]
    fn approach_direction_is_deterministic_and_normalized() {
        let direction =
            Vec2::from_angle(PlayerId(2).0 as f32 * 2.399_963_1 + 0.4).normalize_or_zero();
        assert!((direction.length() - 1.0).abs() < 1e-6);
        assert_eq!(
            direction,
            Vec2::from_angle(PlayerId(2).0 as f32 * 2.399_963_1 + 0.4).normalize_or_zero()
        );
    }

    #[test]
    fn medical_art_exists_in_root_assets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent")
            .join("assets");
        for asset in [MEDIC_BODY_FILE, AMBULANCE_FILE, UNCONSCIOUS_MESSAGE_FILE] {
            assert!(root.join(asset).is_file(), "missing medical art: {asset}");
        }
    }

    #[test]
    fn a_medic_restores_full_health_and_revives_in_place() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                500,
            )))
            .add_plugins((crate::downed::DownedPlugin, MedicalPlugin));
        let pos = Vec2::new(120.0, -40.0);
        let patient = app
            .world_mut()
            .spawn((
                Player { id: PlayerId(0) },
                AvatarMode::Driving,
                DriveState {
                    pos,
                    speed: 0.0,
                    ..default()
                },
                WalkState { pos, ..default() },
                PlayerStatus {
                    health: 0.0,
                    max_health: 100.0,
                },
                Downed::fresh(pos),
                MedicalDispatched,
            ))
            .id();
        let ambulance = app
            .world_mut()
            .spawn((
                Sprite::default(),
                Transform::from_xyz(pos.x + 120.0, pos.y, 2.5),
                MedicalAmbulance {
                    patient,
                    pos: pos + Vec2::new(120.0, 0.0),
                    destination: pos + Vec2::new(120.0, 0.0),
                    heading: 0.0,
                    parked: true,
                    returning: false,
                    exit_delay: 0.0,
                    medics_spawned: true,
                },
            ))
            .id();
        app.world_mut().spawn((
            Sprite::default(),
            Transform::from_xyz(pos.x, pos.y, 3.3),
            MedicalMedic {
                patient,
                ambulance,
                pos,
                vel: Vec2::ZERO,
                heading: 0.0,
                revive_progress: 0.0,
                returning: false,
            },
        ));

        app.world_mut().spawn((
            Sprite::default(),
            Transform::from_xyz(pos.x, pos.y, 3.3),
            MedicalMedic {
                patient,
                ambulance,
                pos: pos + Vec2::new(0.0, 8.0),
                vel: Vec2::ZERO,
                heading: 0.0,
                revive_progress: 0.0,
                returning: false,
            },
        ));

        for _ in 0..80 {
            app.update();
        }

        let entity = app.world().entity(patient);
        assert!(entity.get::<Downed>().is_none(), "player is still down");
        assert_eq!(entity.get::<PlayerStatus>().expect("status").health, 100.0);
        assert_eq!(entity.get::<DriveState>().expect("car").pos, pos);
        assert!(
            entity.get::<MedicalDispatched>().is_none(),
            "response marker should clear after the crew returns"
        );
        let ambulance_count = app
            .world_mut()
            .query::<&MedicalAmbulance>()
            .iter(app.world())
            .count();
        assert_eq!(
            ambulance_count, 0,
            "ambulance should leave after the medics return"
        );
        let medic_count = app
            .world_mut()
            .query::<&MedicalMedic>()
            .iter(app.world())
            .count();
        assert_eq!(
            medic_count, 0,
            "medics should return to the ambulance before despawning"
        );
    }
}
