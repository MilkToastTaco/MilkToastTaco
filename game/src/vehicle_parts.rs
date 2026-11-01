//! Reusable independently moving and firing vehicle art parts.

use crate::avatar::AvatarMode;
use crate::drive::DriveState;
use crate::gameplay::vehicle_system::vehicle_defs::VehiclePartDef;
use crate::players::{Player, PlayerId, PlayerInputSource};
use crate::usable_items::{Bullet, BULLET_Z};
use crate::vehicles::{PlayerVehicle, VehicleCatalog};
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::prelude::*;
use std::collections::HashSet;

const AIM_DEADZONE: f32 = 0.25;
const PART_Z: f32 = 3.0;
const SHELL_SIZE: Vec2 = Vec2::new(18.0, 8.0);

#[derive(Component)]
struct VehiclePartVisual {
    owner: PlayerId,
    vehicle_generation: u64,
    spec: VehiclePartDef,
    angle: f32,
    cooldown: f32,
    scale: f32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VehiclePartsPlugin;

impl Plugin for VehiclePartsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, articulated_parts_system);
    }
}

fn shortest_angle(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

fn move_angle_toward(from: f32, to: f32, max_step: f32) -> f32 {
    from + shortest_angle(from, to).clamp(-max_step, max_step)
}

#[allow(clippy::too_many_arguments)]
fn articulated_parts_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad)>,
    catalog: Option<Res<VehicleCatalog>>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut shots_fired: MessageWriter<crate::police::ShotsFired>,
    players: Query<(
        &Player,
        &PlayerInputSource,
        &AvatarMode,
        &DriveState,
        &PlayerVehicle,
        Option<&crate::downed::Downed>,
    )>,
    mut parts: Query<(
        Entity,
        &mut VehiclePartVisual,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let Some(catalog) = catalog.as_ref() else {
        return;
    };
    if editor.as_ref().is_some_and(|mode| mode.active) {
        return;
    }
    let dt = time.delta_secs().max(0.0);
    let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    pads.sort_by_key(|(entity, _)| entity.to_bits());

    let mut live_parts = HashSet::new();
    for (player, source, avatar, state, vehicle, downed) in &players {
        let Some(entry) = catalog.get(&vehicle.id) else {
            continue;
        };
        let body_rotation = state.heading + vehicle.visual.base_rotation;
        let active = !avatar.on_foot() && downed.is_none();
        for (entity, mut part, mut transform, mut visibility) in &mut parts {
            if part.owner != player.id {
                continue;
            }
            live_parts.insert(entity);
            if part.vehicle_generation != vehicle.generation
                || !entry
                    .articulated_parts
                    .iter()
                    .any(|spec| spec.id == part.spec.id)
            {
                commands.entity(entity).despawn();
                continue;
            }

            part.cooldown = (part.cooldown - dt).max(0.0);
            if active {
                match *source {
                    PlayerInputSource::Keyboard if part.spec.control == "right_stick" => {
                        let turn =
                            keys.pressed(KeyCode::KeyQ) as i8 - keys.pressed(KeyCode::KeyE) as i8;
                        part.angle +=
                            turn as f32 * part.spec.rotation_speed_deg_s.to_radians() * dt;
                    }
                    PlayerInputSource::Gamepad(n) if part.spec.control == "right_stick" => {
                        if let Some((_, pad)) = pads.get(n) {
                            let stick = Vec2::new(
                                pad.get(GamepadAxis::RightStickX).unwrap_or(0.0),
                                pad.get(GamepadAxis::RightStickY).unwrap_or(0.0),
                            );
                            if stick.length() >= AIM_DEADZONE {
                                let target = stick.y.atan2(stick.x);
                                part.angle = move_angle_toward(
                                    part.angle,
                                    target,
                                    part.spec.rotation_speed_deg_s.to_radians() * dt,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }

            let mount = Vec2::new(part.spec.mount_x, part.spec.mount_y) * part.scale;
            let pivot = state.pos + mount.rotate(Vec2::from_angle(body_rotation));
            transform.translation.x = pivot.x;
            transform.translation.y = pivot.y;
            transform.translation.z = PART_Z;
            transform.rotation = Quat::from_rotation_z(part.angle + std::f32::consts::PI);
            *visibility = if active {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };

            let fire_pressed = match *source {
                PlayerInputSource::Keyboard => keys.just_pressed(KeyCode::Space),
                PlayerInputSource::Gamepad(n) => pads
                    .get(n)
                    .is_some_and(|(_, pad)| pad.just_pressed(GamepadButton::South)),
            };
            if active
                && fire_pressed
                && part.cooldown <= 0.0
                && !part.spec.projectile_image.is_empty()
                && part.spec.projectile_speed > 0.0
            {
                let muzzle = Vec2::new(part.spec.muzzle_x, part.spec.muzzle_y) * part.scale;
                let direction = Vec2::from_angle(part.angle);
                let muzzle_pos =
                    pivot + muzzle.rotate(Vec2::from_angle(part.angle + std::f32::consts::PI));
                let projectile_speed = part.spec.projectile_speed;
                commands.spawn((
                    Sprite {
                        image: asset_server.load(part.spec.projectile_image.clone()),
                        color: Color::WHITE,
                        custom_size: Some(SHELL_SIZE),
                        ..default()
                    },
                    Transform::from_xyz(muzzle_pos.x, muzzle_pos.y, BULLET_Z)
                        .with_rotation(Quat::from_rotation_z(part.angle)),
                    Bullet {
                        vel: direction * projectile_speed,
                        age: 0.0,
                        lifetime: 1.5,
                        damage: part.spec.projectile_damage,
                        owner: player.id.0,
                    },
                ));
                part.cooldown = part.spec.fire_interval_s;
                shots_fired.write(crate::police::ShotsFired {
                    player: player.id,
                    pos: state.pos,
                });
            }
        }
    }

    for (player, _, _, state, vehicle, _) in &players {
        let Some(entry) = catalog.get(&vehicle.id) else {
            continue;
        };
        for spec in &entry.articulated_parts {
            if spec.size_x <= 0.0 || spec.size_y <= 0.0 {
                bevy::log::warn!(
                    "Vehicle '{}' part '{}' has invalid display dimensions",
                    vehicle.id,
                    spec.id
                );
                continue;
            }
            if parts.iter().any(|(_, part, _, _)| {
                part.owner == player.id
                    && part.vehicle_generation == vehicle.generation
                    && part.spec.id == spec.id
            }) {
                continue;
            }
            if live_parts.iter().any(|entity| {
                parts
                    .get(*entity)
                    .is_ok_and(|(_, part, _, _)| part.owner == player.id && part.spec.id == spec.id)
            }) {
                continue;
            }
            let scale = vehicle.visual.scale.max(0.01);
            let pivot = (spec.pivot_x.clamp(0.0, 1.0), spec.pivot_y.clamp(0.0, 1.0));
            let root = commands
                .spawn((
                    Transform::from_xyz(state.pos.x, state.pos.y, PART_Z),
                    Visibility::Hidden,
                    VehiclePartVisual {
                        owner: player.id,
                        vehicle_generation: vehicle.generation,
                        spec: spec.clone(),
                        angle: state.heading,
                        cooldown: 0.0,
                        scale,
                    },
                ))
                .id();
            commands.spawn((
                Sprite {
                    image: asset_server.load(spec.image.clone()),
                    color: Color::WHITE,
                    custom_size: Some(Vec2::new(spec.size_x * scale, spec.size_y * scale)),
                    ..default()
                },
                Transform::from_xyz(
                    (0.5 - pivot.0) * spec.size_x * scale,
                    (pivot.1 - 0.5) * spec.size_y * scale,
                    0.1,
                ),
                ChildOf(root),
            ));
        }
    }
}
