//! A small drivable vehicle with four independently sampled terrain contacts.

use std::f32::consts::FRAC_PI_2;
use std::fs;

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};

use crate::editor::EditorState;
use crate::maps::{find_maps_dir, TerrainHeights};
use crate::player::{LookAngles, Player, PlayerVelocity, STAND_OFFSET};
use crate::terrain::{DensityVolume, HeightSource, TerrainConfig};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const ENTRY_DISTANCE: f32 = 3.2;
const REST_HEIGHT: f32 = 0.85;
const MAX_STEP: f32 = 1.0 / 120.0;

#[derive(Resource, Default)]
pub struct Driving {
    pub vehicle: Option<Entity>,
    pub interaction_handled: bool,
}

#[derive(Resource, Clone)]
pub(crate) struct VehicleConfig {
    wheelbase: f32,
    track: f32,
    wheel_radius: f32,
    acceleration: f32,
    braking: f32,
    reverse_speed: f32,
    top_speed: f32,
    steering_degrees: f32,
    spring_frequency: f32,
    spring_damping: f32,
}

impl Default for VehicleConfig {
    fn default() -> Self {
        Self {
            wheelbase: 2.7,
            track: 1.6,
            wheel_radius: 0.38,
            acceleration: 7.0,
            braking: 12.0,
            reverse_speed: 7.0,
            top_speed: 25.0,
            steering_degrees: 32.0,
            spring_frequency: 3.0,
            spring_damping: 0.8,
        }
    }
}

impl VehicleConfig {
    fn load() -> Self {
        let path = find_maps_dir()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("data"))
            .join("vehicles3d")
            .join("starter.xml");
        let mut config = Self::default();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                warn!(
                    "Could not read vehicle data {}: {error}; using defaults",
                    path.display()
                );
                return config;
            }
        };
        let document = match roxmltree::Document::parse(&text) {
            Ok(document) => document,
            Err(error) => {
                warn!(
                    "Invalid vehicle data {}: {error}; using defaults",
                    path.display()
                );
                return config;
            }
        };
        let root = document.root_element();
        if root.tag_name().name() != "vehicle" {
            warn!("Invalid vehicle root in {}; using defaults", path.display());
            return config;
        }
        macro_rules! field {
            ($name:ident, $min:expr, $max:expr) => {
                if let Some(raw) = root.attribute(stringify!($name)) {
                    match raw.parse::<f32>() {
                        Ok(value) if value.is_finite() && ($min..=$max).contains(&value) => {
                            config.$name = value
                        }
                        _ => warn!("Invalid vehicle {}={raw}; using default", stringify!($name)),
                    }
                }
            };
        }
        field!(wheelbase, 1.0, 6.0);
        field!(track, 0.8, 3.0);
        field!(wheel_radius, 0.15, 0.8);
        field!(acceleration, 0.1, 30.0);
        field!(braking, 0.1, 40.0);
        field!(reverse_speed, 0.1, 20.0);
        field!(top_speed, 1.0, 70.0);
        field!(steering_degrees, 1.0, 50.0);
        field!(spring_frequency, 0.5, 6.0);
        field!(spring_damping, 0.1, 2.0);
        config
    }
}

#[derive(Component)]
pub struct Vehicle;

#[derive(Component)]
pub struct VehicleState {
    pub yaw: f32,
    speed: f32,
    vertical_speed: f32,
    pitch: f32,
    roll: f32,
    wheel_heights: [f32; 4],
    wheel_spin: f32,
    steering: f32,
}

#[derive(Component)]
struct Wheel {
    index: usize,
}

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Driving>()
            .insert_resource(VehicleConfig::load())
            .add_systems(Startup, spawn_vehicle)
            .add_systems(Update, animate_wheels.after(drive_vehicles));
    }
}

fn wheel_offset(config: &VehicleConfig, index: usize) -> Vec3 {
    Vec3::new(
        if index.is_multiple_of(2) {
            -config.track * 0.5
        } else {
            config.track * 0.5
        },
        0.0,
        if index < 2 {
            -config.wheelbase * 0.5
        } else {
            config.wheelbase * 0.5
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_vehicle(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    config: Res<VehicleConfig>,
    heights: Res<TerrainHeights>,
    density: Option<Res<DensityVolume>>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
) {
    let ground = if world.as_ref().is_some_and(|w| w.enabled) {
        chunks
            .as_ref()
            .and_then(|c| c.sample_render_height(0.0, 0.0))
    } else {
        density.as_ref().and_then(|d| d.surface_height(0.0, 0.0))
    }
    .unwrap_or_else(|| heights.height(0.0, 0.0));
    let body_material = materials.add(Color::srgb(0.75, 0.12, 0.08));
    let wheel_material = materials.add(Color::srgb(0.035, 0.035, 0.04));
    let body_mesh = meshes.add(Cuboid::new(
        config.track + 0.25,
        0.65,
        config.wheelbase + 1.0,
    ));
    let cabin_mesh = meshes.add(Cuboid::new(
        config.track * 0.85,
        0.7,
        config.wheelbase * 0.48,
    ));
    let wheel_mesh = meshes.add(Cylinder::new(config.wheel_radius, 0.28));
    commands
        .spawn((
            Vehicle,
            VehicleState {
                yaw: 0.0,
                speed: 0.0,
                vertical_speed: 0.0,
                pitch: 0.0,
                roll: 0.0,
                wheel_heights: [ground; 4],
                wheel_spin: 0.0,
                steering: 0.0,
            },
            Transform::from_xyz(0.0, ground + REST_HEIGHT, 0.0),
            Visibility::default(),
        ))
        .with_children(|parent| {
            parent.spawn((
                Mesh3d(body_mesh),
                MeshMaterial3d(body_material.clone()),
                Transform::default(),
            ));
            parent.spawn((
                Mesh3d(cabin_mesh),
                MeshMaterial3d(body_material),
                Transform::from_xyz(0.0, 0.65, 0.15),
            ));
            for index in 0..4 {
                parent.spawn((
                    Wheel { index },
                    Mesh3d(wheel_mesh.clone()),
                    MeshMaterial3d(wheel_material.clone()),
                    Transform::from_translation(wheel_offset(&config, index) - Vec3::Y * 0.45)
                        .with_rotation(Quat::from_rotation_z(FRAC_PI_2)),
                ));
            }
        });
}

/// Shared surface lookup follows the walker's loaded-map/world policy.
fn ground_at(
    position: Vec3,
    config: &TerrainConfig,
    heights: &TerrainHeights,
    density: Option<&DensityVolume>,
    world_mode: bool,
    chunks: Option<&WorldChunkNeighborhood>,
) -> Option<f32> {
    if world_mode {
        chunks.and_then(|c| c.sample_render_height(position.x, position.z))
    } else if position.x.abs() > config.size.x * 0.5 || position.z.abs() > config.size.y * 0.5 {
        None
    } else if let Some(density) = density {
        density.surface_height(position.x, position.z)
    } else {
        Some(heights.height(position.x, position.z))
    }
}

/// Each wheel supplies a unilateral spring force while within suspension travel.
fn suspension_step(
    y: &mut f32,
    velocity: &mut f32,
    contact_heights: [f32; 4],
    wheel_offsets_y: [f32; 4],
    frequency: f32,
    damping: f32,
    dt: f32,
) {
    const GRAVITY: f32 = 9.81;
    const DROOP: f32 = 0.35;
    let omega = frequency * std::f32::consts::TAU;
    let support = contact_heights
        .iter()
        .zip(wheel_offsets_y)
        .map(|(ground, offset)| {
            let compression = ground + REST_HEIGHT - (*y + offset);
            if compression >= -DROOP {
                (GRAVITY + omega * omega * compression - 2.0 * damping * omega * *velocity).max(0.0)
            } else {
                0.0
            }
        })
        .sum::<f32>()
        * 0.25;
    let acceleration = support - GRAVITY;
    *velocity += acceleration * dt;
    *y += *velocity * dt;
}

fn speed_step(speed: f32, throttle: f32, config: &VehicleConfig, dt: f32) -> f32 {
    let opposing = speed.abs() > 0.1 && throttle * speed < 0.0;
    let force = if opposing {
        config.braking
    } else {
        config.acceleration
    };
    let next = if throttle == 0.0 {
        speed.signum() * (speed.abs() - 1.2 * dt).max(0.0)
    } else {
        speed + throttle * force * dt
    };
    next.clamp(-config.reverse_speed, config.top_speed)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drive_vehicles(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    editor: Res<EditorState>,
    driving: Res<Driving>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    density: Option<Res<DensityVolume>>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut vehicles: Query<(Entity, &mut Transform, &mut VehicleState), With<Vehicle>>,
) {
    if editor.open {
        return;
    }
    let world_mode = world.as_ref().is_some_and(|w| w.enabled);
    let sample = |p| {
        ground_at(
            p,
            &terrain,
            &heights,
            density.as_deref(),
            world_mode,
            chunks.as_deref(),
        )
    };
    let dt = time.delta_secs().min(0.1);
    let steps = (dt / MAX_STEP).ceil().max(1.0) as usize;
    let step = dt / steps as f32;
    for (entity, mut transform, mut state) in &mut vehicles {
        let active = driving.vehicle == Some(entity);
        let throttle = if active {
            (keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp)) as i8 as f32
                - (keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown)) as i8 as f32
        } else {
            0.0
        };
        let steer = if active {
            (keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft)) as i8 as f32
                - (keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight)) as i8 as f32
        } else {
            0.0
        };
        state.steering = steer * config.steering_degrees.to_radians();
        for _ in 0..steps {
            state.speed = speed_step(state.speed, throttle, &config, step);
            state.yaw += state.speed / config.wheelbase * state.steering.tan() * step;
            let rotation = Quat::from_rotation_y(state.yaw);
            let next = transform.translation + rotation * Vec3::NEG_Z * state.speed * step;
            let mut contacts = [0.0; 4];
            let mut valid = true;
            for (index, contact) in contacts.iter_mut().enumerate() {
                let point = next + rotation * wheel_offset(&config, index);
                if let Some(height) = sample(point) {
                    *contact = height;
                } else {
                    valid = false;
                    break;
                }
            }
            if !valid {
                state.speed = 0.0;
                break;
            }
            transform.translation.x = next.x;
            transform.translation.z = next.z;
            state.wheel_heights = contacts;
            let mut vertical_speed = state.vertical_speed;
            let body_rotation = Quat::from_rotation_y(state.yaw)
                * Quat::from_rotation_x(state.pitch)
                * Quat::from_rotation_z(state.roll);
            let wheel_offsets_y =
                std::array::from_fn(|index| (body_rotation * wheel_offset(&config, index)).y);
            suspension_step(
                &mut transform.translation.y,
                &mut vertical_speed,
                contacts,
                wheel_offsets_y,
                config.spring_frequency,
                config.spring_damping,
                step,
            );
            state.vertical_speed = vertical_speed;
            let pitch = ((contacts[0] + contacts[1] - contacts[2] - contacts[3]) * 0.5
                / config.wheelbase)
                .atan();
            let roll = ((contacts[1] + contacts[3] - contacts[0] - contacts[2]) * 0.5
                / config.track)
                .atan();
            let blend = 1.0 - (-8.0 * step).exp();
            state.pitch += (pitch - state.pitch) * blend;
            state.roll += (roll - state.roll) * blend;
            state.wheel_spin += state.speed * step / config.wheel_radius;
        }
        transform.rotation = Quat::from_rotation_y(state.yaw)
            * Quat::from_rotation_x(state.pitch)
            * Quat::from_rotation_z(state.roll);
    }
}

fn animate_wheels(
    config: Res<VehicleConfig>,
    vehicles: Query<(&Transform, &VehicleState), With<Vehicle>>,
    mut wheels: Query<(&Wheel, &ChildOf, &mut Transform), Without<Vehicle>>,
) {
    for (wheel, parent, mut transform) in &mut wheels {
        let Ok((body, state)) = vehicles.get(parent.parent()) else {
            continue;
        };
        let offset = wheel_offset(&config, wheel.index);
        let wheel_world_y = state.wheel_heights[wheel.index] + config.wheel_radius;
        let tilted_offset = body.rotation * offset;
        let local_y = ((wheel_world_y - body.translation.y - tilted_offset.y)
            / (body.rotation * Vec3::Y).y.max(0.5))
        .clamp(-0.75, 0.1);
        transform.translation = offset + Vec3::Y * local_y;
        let steer = if wheel.index < 2 { state.steering } else { 0.0 };
        transform.rotation = Quat::from_rotation_y(steer)
            * Quat::from_rotation_x(-state.wheel_spin)
            * Quat::from_rotation_z(FRAC_PI_2);
    }
}

/// E is consumed before the editor sees it, but only near/in a vehicle.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn interact_vehicle(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    editor: Res<EditorState>,
    mut driving: ResMut<Driving>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    density: Option<Res<DensityVolume>>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut look: ResMut<LookAngles>,
    vehicles: Query<(Entity, &Transform, &VehicleState), (With<Vehicle>, Without<Player>)>,
    mut players: Query<(&mut Transform, &mut PlayerVelocity), (With<Player>, Without<Vehicle>)>,
) {
    driving.interaction_handled = false;
    if editor.open
        || !keys.just_pressed(KeyCode::KeyE)
        || contexts
            .ctx_mut()
            .map(|ctx| ctx.egui_wants_keyboard_input())
            .unwrap_or(true)
    {
        return;
    }
    let Ok((mut player, mut velocity)) = players.single_mut() else {
        return;
    };
    if let Some(entity) = driving.vehicle {
        driving.interaction_handled = true;
        let Ok((_, vehicle, state)) = vehicles.get(entity) else {
            driving.vehicle = None;
            return;
        };
        if state.speed.abs() > 1.0 {
            return;
        }
        let side = Quat::from_rotation_y(state.yaw) * Vec3::X * (config.track * 0.5 + 1.0);
        let world_mode = world.as_ref().is_some_and(|w| w.enabled);
        let exit = [vehicle.translation + side, vehicle.translation - side]
            .into_iter()
            .find_map(|candidate| {
                ground_at(
                    candidate,
                    &terrain,
                    &heights,
                    density.as_deref(),
                    world_mode,
                    chunks.as_deref(),
                )
                .map(|ground| (candidate, ground))
            });
        if let Some((candidate, ground)) = exit {
            player.translation = Vec3::new(candidate.x, ground + STAND_OFFSET, candidate.z);
            velocity.0 = Vec3::ZERO;
            look.yaw = state.yaw;
            driving.vehicle = None;
            crate::logging::note("vehicle", "Player exited vehicle");
        }
    } else if let Some((entity, _, _)) = vehicles
        .iter()
        .filter(|(_, transform, _)| {
            transform.translation.distance(player.translation) <= ENTRY_DISTANCE
        })
        .min_by(|a, b| {
            a.1.translation
                .distance_squared(player.translation)
                .total_cmp(&b.1.translation.distance_squared(player.translation))
        })
    {
        driving.vehicle = Some(entity);
        driving.interaction_handled = true;
        velocity.0 = Vec3::ZERO;
        crate::logging::note("vehicle", "Player entered vehicle");
    }
}

pub(crate) fn vehicle_hint(
    mut contexts: EguiContexts,
    editor: Res<EditorState>,
    driving: Res<Driving>,
    vehicles: Query<(Entity, &Transform, &VehicleState), With<Vehicle>>,
    players: Query<&Transform, (With<Player>, Without<Vehicle>)>,
) {
    if editor.open {
        return;
    }
    let text = if let Some(entity) = driving.vehicle {
        vehicles.get(entity).ok().map(|(_, _, state)| {
            if state.speed.abs() > 1.0 {
                "W/S: drive and brake  |  A/D: steer  |  Stop to exit (E)"
            } else {
                "W/S: drive and brake  |  A/D: steer  |  E: exit"
            }
        })
    } else {
        players.single().ok().and_then(|player| {
            vehicles
                .iter()
                .any(|(_, vehicle, _)| {
                    vehicle.translation.distance(player.translation) <= ENTRY_DISTANCE
                })
                .then_some("E: enter vehicle  |  F2: World Editor")
        })
    };
    if let (Some(text), Ok(ctx)) = (text, contexts.ctx_mut()) {
        egui::Area::new(egui::Id::new("vehicle_hint"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -20.0])
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::window(ui.style()).show(ui, |ui| {
                    ui.label(text);
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::HeightsKind;
    use crate::terrain::source_for;
    use std::time::Duration;

    fn driving_app() -> (App, Entity) {
        let mut app = App::new();
        let terrain = TerrainConfig::default();
        app.insert_resource(TerrainHeights {
            kind: HeightsKind::Noise(source_for(&terrain)),
        })
        .insert_resource(terrain)
        .init_resource::<Time>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<EditorState>()
        .init_resource::<VehicleConfig>()
        .init_resource::<Driving>()
        .add_systems(Update, drive_vehicles);
        let entity = app
            .world_mut()
            .spawn((
                Vehicle,
                Transform::from_xyz(0.0, REST_HEIGHT, 0.0),
                VehicleState {
                    yaw: 0.0,
                    speed: 0.0,
                    vertical_speed: 0.0,
                    pitch: 0.0,
                    roll: 0.0,
                    wheel_heights: [0.0; 4],
                    wheel_spin: 0.0,
                    steering: 0.0,
                },
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(entity);
        (app, entity)
    }

    fn frame(app: &mut App) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(16));
        app.update();
    }

    #[test]
    fn driving_moves_and_steers_but_editor_pauses_it() {
        let (mut app, vehicle) = driving_app();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyA);
        for _ in 0..60 {
            frame(&mut app);
        }
        let transform = *app.world().get::<Transform>(vehicle).unwrap();
        let state = app.world().get::<VehicleState>(vehicle).unwrap();
        assert!(transform.translation.z < -1.0);
        assert!(state.yaw > 0.0);
        assert!(state.wheel_spin > 0.0);
        app.world_mut().resource_mut::<EditorState>().open = true;
        frame(&mut app);
        assert_eq!(
            app.world().get::<Transform>(vehicle).unwrap().translation,
            transform.translation
        );
    }

    #[test]
    fn vehicle_stops_at_map_boundary_instead_of_leaving_loaded_terrain() {
        let (mut app, vehicle) = driving_app();
        app.world_mut()
            .get_mut::<Transform>(vehicle)
            .unwrap()
            .translation
            .z = -48.0;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        for _ in 0..120 {
            frame(&mut app);
        }
        assert!(app.world().get::<Transform>(vehicle).unwrap().translation.z >= -48.65);
        assert_eq!(app.world().get::<VehicleState>(vehicle).unwrap().speed, 0.0);
    }

    #[test]
    fn throttle_brakes_before_reversing_and_coasts_to_a_stop() {
        let config = VehicleConfig::default();
        assert!(speed_step(5.0, -1.0, &config, 0.1) < 5.0);
        assert!(speed_step(5.0, -1.0, &config, 0.1) > 0.0);
        assert_eq!(speed_step(0.05, 0.0, &config, 0.1), 0.0);
        assert_eq!(
            speed_step(-100.0, -1.0, &config, 0.1),
            -config.reverse_speed
        );
    }

    #[test]
    fn suspension_settles_without_exploding() {
        let mut y = 1.0;
        let mut velocity = 0.0;
        for _ in 0..600 {
            suspension_step(
                &mut y,
                &mut velocity,
                [0.0; 4],
                [0.0; 4],
                3.0,
                0.8,
                MAX_STEP,
            );
        }
        assert!((y - 0.85).abs() < 0.001);
        assert!(velocity.abs() < 0.001);
    }

    #[test]
    fn suspension_does_not_pull_an_airborne_car_toward_the_ground() {
        let mut y = 4.0;
        let mut velocity = 0.0;
        suspension_step(
            &mut y,
            &mut velocity,
            [0.0; 4],
            [0.0; 4],
            3.0,
            0.8,
            MAX_STEP,
        );
        assert!((velocity + 9.81 * MAX_STEP).abs() < 0.0001);
        assert!(y < 4.0);
    }

    #[test]
    fn wheel_layout_places_front_ahead_and_left_on_left() {
        let config = VehicleConfig::default();
        assert!(wheel_offset(&config, 0).z < 0.0);
        assert!(wheel_offset(&config, 0).x < 0.0);
        assert!(wheel_offset(&config, 3).z > 0.0);
        assert!(wheel_offset(&config, 3).x > 0.0);
    }
}
