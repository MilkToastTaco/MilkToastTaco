//! A drivable rigid-body vehicle with four raycast suspension contacts.

use std::f32::consts::{FRAC_PI_2, PI};
use std::fs;

use avian3d::prelude::*;
use bevy::ecs::system::SystemParam;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use bevy_egui::{egui, EguiContexts};
use serde_json::Value;

use crate::editor::EditorState;
use crate::gamepad_input::{button_just_pressed, left_stick, trigger_axis};
use crate::maps::{find_maps_dir, TerrainHeights};
use crate::player::{
    LookAngles, Player, PlayerVelocity, UiKeyboardBlocked, BODY_LENGTH, BODY_RADIUS, STAND_OFFSET,
};
use crate::terrain::{HeightSource, TerrainChunk, TerrainConfig};
use crate::vehicle_menu::{VehicleKind, VehicleMenu, VehicleSpawnRequested};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

#[derive(SystemParam)]
pub(crate) struct VehicleInteractionInput<'w, 's> {
    gamepads: Query<'w, 's, &'static Gamepad>,
    radial: Res<'w, crate::inventory::RadialMenu>,
    editor: Res<'w, EditorState>,
    keyboard_blocked: Res<'w, UiKeyboardBlocked>,
}

const ENTRY_DISTANCE: f32 = 3.2;
pub(crate) const REST_HEIGHT: f32 = 0.85;
const SUSPENSION_TRAVEL: f32 = 0.35;
const SPAWN_EXTRA_CLEARANCE: f32 = 0.25;
const VEHICLE_MODEL: &str = "3D/vehicles/kei_truck_generic1.glb";
const MODEL_WHEELBASE: f32 = 5.315_353;
const MODEL_TRACK: f32 = 4.0;
// The authored wheel node's effective radius is approximately 0.9513 m.
const WHEEL_MODEL_RADIUS: f32 = 0.9513;
const FORD_F150_MODEL: &str = "3D/vehicles/thunclejr_ford_f150_test.glb";
// Dimensions are measured between the named wheel nodes in the authored GLB.
const FORD_F150_MODEL_WHEELBASE: f32 = 3.3969;
const FORD_F150_MODEL_TRACK: f32 = 1.5248;
const FORD_F150_WHEEL_MODEL_RADIUS: f32 = 0.3581;
const FORD_F150_MODEL_WHEEL_CENTER_Y: f32 = 0.16924;
const FORD_F150_MODEL_FRONT_AXLE_Z: f32 = 2.09541;
const FORD_F150_MODEL_REAR_AXLE_Z: f32 = -1.30143;
const FORD_F150_MODEL_AXLE_CENTER_Z: f32 =
    -(FORD_F150_MODEL_FRONT_AXLE_Z + FORD_F150_MODEL_REAR_AXLE_Z) * 0.5;
const FORD_F150_SPAWN_X: f32 = 4.0;

fn throttle_input(keys: &ButtonInput<KeyCode>, trigger: f32) -> f32 {
    ((keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp)) as i8 as f32
        - (keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown)) as i8 as f32
        + trigger)
        .clamp(-1.0, 1.0)
}

fn steering_input(keys: &ButtonInput<KeyCode>, stick_x: f32) -> f32 {
    ((keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft)) as i8 as f32
        - (keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight)) as i8 as f32
        - stick_x)
        .clamp(-1.0, 1.0)
}

#[derive(Resource, Default)]
pub struct Driving {
    pub vehicle: Option<Entity>,
    pub interaction_handled: bool,
}

#[derive(Resource, Default)]
pub(crate) struct VehicleResetRequest(bool);

#[derive(Clone, Copy, Debug, PartialEq)]
struct SavedVehicle {
    position: Vec3,
    rotation: Quat,
    linear_velocity: Vec3,
    angular_velocity: Vec3,
    is_driving: bool,
}

#[derive(Resource, Default)]
struct PendingVehicleRestore(Option<SavedVehicle>);

#[derive(Resource, Clone)]
pub(crate) struct VehicleConfig {
    pub(crate) wheelbase: f32,
    pub(crate) track: f32,
    pub(crate) wheel_radius: f32,
    acceleration: f32,
    braking: f32,
    reverse_speed: f32,
    top_speed: f32,
    steering_degrees: f32,
    steering_rate: f32,
    steering_center_rate: f32,
    steering_center_speed: f32,
    spring_frequency: f32,
    spring_damping: f32,
    pub(crate) mass: f32,
    tyre_grip: f32,
    wheel_spin_mass_fraction: f32,
    wheel_spin_decay: f32,
}

#[derive(Component, Clone)]
pub(crate) struct VehicleConfigComponent(pub(crate) VehicleConfig);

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
            steering_rate: 90.0,
            steering_center_rate: 90.0,
            steering_center_speed: 10.0,
            spring_frequency: 3.0,
            spring_damping: 0.8,
            mass: 1200.0,
            tyre_grip: 1.2,
            wheel_spin_mass_fraction: 0.1,
            wheel_spin_decay: 6.0,
        }
    }
}

impl VehicleConfig {
    fn for_ford_f150(&self) -> Self {
        let mut config = self.clone();
        config.wheelbase = FORD_F150_MODEL_WHEELBASE;
        config.track = FORD_F150_MODEL_TRACK;
        config.wheel_radius = FORD_F150_WHEEL_MODEL_RADIUS;
        config
    }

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
        field!(steering_rate, 1.0, 720.0);
        field!(steering_center_rate, 1.0, 720.0);
        field!(steering_center_speed, 0.5, 70.0);
        field!(spring_frequency, 0.5, 6.0);
        field!(spring_damping, 0.1, 2.0);
        field!(mass, 200.0, 10000.0);
        field!(tyre_grip, 0.1, 3.0);
        field!(wheel_spin_mass_fraction, 0.01, 2.0);
        field!(wheel_spin_decay, 0.1, 30.0);
        config
    }
}

#[derive(Component)]
pub struct Vehicle;

#[derive(Component)]
pub(crate) struct KeiTruck;

#[derive(Component)]
pub(crate) struct FordF150;

#[derive(Component)]
struct FordF150Model;

#[derive(Component)]
pub struct VehicleState {
    pub yaw: f32,
    speed: f32,
    wheel_lengths: [f32; 4],
    wheel_spin: [f32; 4],
    wheel_slip: [f32; 4],
    pub(crate) grip: [f32; 4],
    steering: f32,
    pub(crate) contacts: [Option<WheelContact>; 4],
}

impl VehicleState {
    pub(crate) fn new(config: &VehicleConfig) -> Self {
        Self {
            yaw: 0.0,
            speed: 0.0,
            wheel_lengths: [REST_HEIGHT - config.wheel_radius; 4],
            wheel_spin: [0.0; 4],
            wheel_slip: [0.0; 4],
            grip: [1.0; 4],
            contacts: [None; 4],
            steering: 0.0,
        }
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let Some(vehicle) = world
        .iter_entities()
        .find_map(|entity| entity.get::<KeiTruck>().map(|_| entity.id()))
    else {
        return Ok(serde_json::json!({"spawned": false}));
    };
    let transform = world
        .get::<Transform>(vehicle)
        .ok_or_else(|| "vehicle has no transform".to_string())?;
    let linear = world
        .get::<LinearVelocity>(vehicle)
        .ok_or_else(|| "vehicle has no linear velocity".to_string())?;
    let angular = world
        .get::<AngularVelocity>(vehicle)
        .ok_or_else(|| "vehicle has no angular velocity".to_string())?;
    let driving = world
        .get_resource::<Driving>()
        .ok_or_else(|| "vehicle driving state is not initialized".to_string())?;
    Ok(serde_json::json!({
        "spawned": true,
        "position": transform.translation.to_array(),
        "rotation": transform.rotation.to_array(),
        "linear_velocity": linear.0.to_array(),
        "angular_velocity": angular.0.to_array(),
        "driving": driving.vehicle == Some(vehicle),
    }))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    if state.get("spawned").and_then(Value::as_bool) == Some(false) {
        let vehicles: Vec<Entity> = world
            .iter_entities()
            .filter_map(|entity| entity.get::<KeiTruck>().map(|_| entity.id()))
            .collect();
        let active_vehicle = world
            .get_resource::<Driving>()
            .and_then(|driving| driving.vehicle);
        let was_driving = active_vehicle.is_some_and(|active| vehicles.contains(&active));
        for vehicle in &vehicles {
            world.despawn(*vehicle);
        }
        if was_driving {
            if let Some(mut driving) = world.get_resource_mut::<Driving>() {
                driving.vehicle = None;
                driving.interaction_handled = false;
            }
            let player = world
                .iter_entities()
                .find_map(|entity| entity.get::<Player>().map(|_| entity.id()));
            if let Some(player) = player {
                world.entity_mut(player).remove::<ColliderDisabled>();
            }
        }
        if let Some(mut pending) = world.get_resource_mut::<PendingVehicleRestore>() {
            pending.0 = None;
        }
        return Ok(());
    }

    let saved = parse_saved_vehicle(state)?;
    let vehicle = world
        .iter_entities()
        .find_map(|entity| entity.get::<KeiTruck>().map(|_| entity.id()));
    if let Some(vehicle) = vehicle {
        apply_saved_vehicle_state(world, vehicle, saved)?;
    } else {
        let Some(mut pending) = world.get_resource_mut::<PendingVehicleRestore>() else {
            return Err("vehicle restore queue is not initialized".to_string());
        };
        pending.0 = Some(saved);
    }
    Ok(())
}

fn parse_saved_vehicle(state: &Value) -> Result<SavedVehicle, String> {
    let position = saved_vec3(state, "position")?;
    let linear_velocity = saved_vec3(state, "linear_velocity")?;
    let angular_velocity = saved_vec3(state, "angular_velocity")?;
    let rotation_values = state
        .get("rotation")
        .and_then(Value::as_array)
        .filter(|values| values.len() == 4)
        .ok_or_else(|| "saved vehicle rotation is invalid".to_string())?;
    let mut rotation = [0.0; 4];
    for (index, value) in rotation_values.iter().enumerate() {
        rotation[index] = value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or_else(|| "saved vehicle rotation is invalid".to_string())?;
    }
    let rotation = Quat::from_array(rotation);
    if rotation.length_squared() < 1e-8 {
        return Err("saved vehicle rotation is invalid".to_string());
    }
    Ok(SavedVehicle {
        position,
        rotation: rotation.normalize(),
        linear_velocity,
        angular_velocity,
        is_driving: state
            .get("driving")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn apply_saved_vehicle_state(
    world: &mut World,
    vehicle: Entity,
    saved: SavedVehicle,
) -> Result<(), String> {
    if world.get::<Transform>(vehicle).is_none()
        || world.get::<LinearVelocity>(vehicle).is_none()
        || world.get::<AngularVelocity>(vehicle).is_none()
        || world.get::<VehicleState>(vehicle).is_none()
    {
        return Err("vehicle is missing required physics components".to_string());
    }

    let Some(mut transform) = world.get_mut::<Transform>(vehicle) else {
        return Err("vehicle has no transform".to_string());
    };
    transform.translation = saved.position;
    transform.rotation = saved.rotation;
    let Some(mut velocity) = world.get_mut::<LinearVelocity>(vehicle) else {
        return Err("vehicle has no linear velocity".to_string());
    };
    velocity.0 = saved.linear_velocity;
    let Some(mut velocity) = world.get_mut::<AngularVelocity>(vehicle) else {
        return Err("vehicle has no angular velocity".to_string());
    };
    velocity.0 = saved.angular_velocity;
    {
        let Some(mut vehicle_state) = world.get_mut::<VehicleState>(vehicle) else {
            return Err("vehicle has no runtime state".to_string());
        };
        vehicle_state.yaw = saved.rotation.to_euler(EulerRot::YXZ).0;
        vehicle_state.speed = saved.linear_velocity.dot(saved.rotation * -Vec3::Z);
        vehicle_state.wheel_spin = [0.0; 4];
        vehicle_state.wheel_slip = [0.0; 4];
        vehicle_state.contacts = [None; 4];
        vehicle_state.grip = [1.0; 4];
        vehicle_state.steering = 0.0;
    }
    world.entity_mut(vehicle).insert(if saved.is_driving {
        RigidBody::Dynamic
    } else {
        RigidBody::Static
    });
    if let Some(mut driving) = world.get_resource_mut::<Driving>() {
        driving.vehicle = saved.is_driving.then_some(vehicle);
        driving.interaction_handled = false;
    }
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<Player>().map(|_| entity.id()));
    if let Some(player) = player {
        let mut entity = world.entity_mut(player);
        if saved.is_driving {
            entity.insert(ColliderDisabled);
        } else {
            entity.remove::<ColliderDisabled>();
        }
    }
    Ok(())
}

fn saved_vec3(state: &Value, key: &str) -> Result<Vec3, String> {
    let values = state
        .get(key)
        .and_then(Value::as_array)
        .filter(|values| values.len() == 3)
        .ok_or_else(|| format!("saved vehicle {key} is invalid"))?;
    let mut components = [0.0; 3];
    for (index, value) in values.iter().enumerate() {
        components[index] = value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("saved vehicle {key} is invalid"))?;
    }
    Ok(Vec3::from_array(components))
}

#[derive(Clone, Copy)]
pub(crate) struct WheelContact {
    pub entity: Entity,
    pub point: Vec3,
    pub load: f32,
    pub ground_speed: f32,
    pub slip_speed: f32,
}

#[derive(Component)]
struct Wheel {
    vehicle: Entity,
    index: usize,
    mount_offset: Vec3,
    spin_axis: Vec3,
    base_rotation: Quat,
    base_scale: Vec3,
}

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Driving>()
            .init_resource::<VehicleResetRequest>()
            .init_resource::<PendingVehicleRestore>()
            .init_resource::<Messages<VehicleSpawnRequested>>()
            .insert_resource(VehicleConfig::load())
            .add_systems(
                FixedPostUpdate,
                drive_vehicles
                    .after(PhysicsSystems::Prepare)
                    .before(PhysicsSystems::StepSimulation),
            )
            .add_systems(Update, (spawn_vehicle, spawn_ford_f150, animate_wheels));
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

fn vehicle_model_transform(config: &VehicleConfig) -> Transform {
    // The model's length is on X and track on Z; gameplay vehicles face -Z.
    Transform::from_rotation(Quat::from_rotation_y(-FRAC_PI_2)).with_scale(Vec3::new(
        config.wheelbase / MODEL_WHEELBASE,
        config.wheel_radius / WHEEL_MODEL_RADIUS,
        config.track / MODEL_TRACK,
    ))
}

fn ford_f150_model_transform(config: &VehicleConfig) -> Transform {
    // Keep the authored scale and align its wheel centers with the suspension rest position.
    Transform::from_translation(Vec3::new(
        0.0,
        -(REST_HEIGHT - config.wheel_radius) - FORD_F150_MODEL_WHEEL_CENTER_Y,
        -FORD_F150_MODEL_AXLE_CENTER_Z,
    ))
    .with_rotation(Quat::from_rotation_y(PI))
}

fn wheel_index_from_name(name: &str) -> Option<usize> {
    match name {
        "wheel_fl" | "tire_front_left" | "rim_front_left" => Some(0),
        "wheel_fr" | "tire_front_right" | "rim_front_right" => Some(1),
        "wheel_rl" | "tire_rear_left" | "rim_rear_left" => Some(2),
        "wheel_rr" | "tire_rear_right" | "rim_rear_right" => Some(3),
        _ => None,
    }
}

// Sample the chassis footprint so the parked vehicle starts at suspension rest.
pub(crate) fn vehicle_spawn_height(
    config: &VehicleConfig,
    mut ground_at: impl FnMut(Vec3) -> Option<f32>,
) -> Option<f32> {
    let half_width = (config.track + 0.25) * 0.5;
    let half_length = (config.wheelbase + 1.0) * 0.5;
    let mut highest = f32::NEG_INFINITY;
    for x in [-half_width, 0.0, half_width] {
        for z in [-half_length, 0.0, half_length] {
            highest = highest.max(ground_at(Vec3::new(x, 0.0, z))?);
        }
    }
    Some(highest + REST_HEIGHT)
}

#[allow(clippy::too_many_arguments)]
fn spawn_vehicle(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut requests: MessageReader<VehicleSpawnRequested>,
    mut pending_restore: ResMut<PendingVehicleRestore>,
    existing: Query<(), With<KeiTruck>>,
    mut driving: ResMut<Driving>,
    players: Query<Entity, With<Player>>,
) {
    let requested = requests
        .read()
        .any(|request| request.0 == VehicleKind::KeiTruck);
    if !existing.is_empty() {
        if pending_restore.0.take().is_some() {
            crate::logging::warning(
                "vehicle",
                "Skipped a saved Kei Truck restore because one is already spawned",
            );
        }
        return;
    }
    let restore = pending_restore.0.take();
    if restore.is_none() && !requested {
        return;
    }
    let world_mode = world.as_ref().is_some_and(|w| w.enabled);
    let spawn_height = vehicle_spawn_height(&config, |position| {
        let position = if world_mode {
            position
        } else {
            Vec3::new(
                position
                    .x
                    .clamp(-terrain.size.x * 0.5, terrain.size.x * 0.5),
                position.y,
                position
                    .z
                    .clamp(-terrain.size.y * 0.5, terrain.size.y * 0.5),
            )
        };
        ground_at(position, &terrain, &heights, world_mode, chunks.as_deref())
            .or_else(|| (!world_mode).then(|| heights.height(position.x, position.z)))
    });
    let Some(spawn_height) = spawn_height.or_else(|| restore.map(|saved| saved.position.y)) else {
        crate::logging::warning(
            "vehicle",
            "No loaded terrain under the vehicle spawn footprint",
        );
        return;
    };
    let position = restore
        .map(|saved| saved.position)
        .unwrap_or(Vec3::new(0.0, spawn_height, 0.0));
    let rotation = restore
        .map(|saved| saved.rotation)
        .unwrap_or(Quat::IDENTITY);
    let linear_velocity = restore
        .map(|saved| saved.linear_velocity)
        .unwrap_or(Vec3::ZERO);
    let angular_velocity = restore
        .map(|saved| saved.angular_velocity)
        .unwrap_or(Vec3::ZERO);
    let is_driving = restore.is_some_and(|saved| saved.is_driving);
    let mut state = VehicleState::new(&config);
    state.yaw = rotation.to_euler(EulerRot::YXZ).0;
    state.speed = linear_velocity.dot(rotation * Vec3::NEG_Z);
    let vehicle_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(VEHICLE_MODEL));
    let chassis = commands
        .spawn((
            KeiTruck,
            Vehicle,
            VehicleConfigComponent(config.as_ref().clone()),
            state,
            if is_driving {
                RigidBody::Dynamic
            } else {
                RigidBody::Static
            },
            Collider::cuboid(config.track + 0.25, 0.65, config.wheelbase + 1.0),
            ColliderDensity(
                config.mass / ((config.track + 0.25) * 0.65 * (config.wheelbase + 1.0)),
            ),
            AngularDamping(0.8),
            LinearDamping(0.03),
            LinearVelocity(linear_velocity),
            AngularVelocity(angular_velocity),
            Transform::from_translation(position).with_rotation(rotation),
            Visibility::default(),
        ))
        .id();
    commands.entity(chassis).with_children(|parent| {
        parent
            .spawn((
                WorldAssetRoot(vehicle_scene.clone()),
                vehicle_model_transform(&config),
            ))
            .observe(bind_vehicle_wheels);
    });
    if let Some(saved) = restore {
        driving.vehicle = saved.is_driving.then_some(chassis);
        driving.interaction_handled = false;
        if let Ok(player) = players.single() {
            if saved.is_driving {
                commands.entity(player).insert(ColliderDisabled);
            } else {
                commands.entity(player).remove::<ColliderDisabled>();
            }
        } else {
            crate::logging::warning(
                "vehicle",
                "Restored the Kei Truck without finding the player entity",
            );
        }
    }
    crate::logging::note(
        "vehicle",
        if restore.is_some() {
            "Kei Truck restored from save"
        } else {
            "Kei Truck spawned from the Vehicles menu"
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_ford_f150(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut requests: MessageReader<VehicleSpawnRequested>,
    existing: Query<(), With<FordF150>>,
) {
    let requested = requests
        .read()
        .any(|request| request.0 == VehicleKind::FordF150);
    if !requested || !existing.is_empty() {
        return;
    }

    let vehicle_config = VehicleConfig::for_ford_f150(&config);
    let world_mode = world.as_ref().is_some_and(|settings| settings.enabled);
    let spawn_height = vehicle_spawn_height(&vehicle_config, |relative_position| {
        let position = relative_position + Vec3::X * FORD_F150_SPAWN_X;
        let position = if world_mode {
            position
        } else {
            Vec3::new(
                position
                    .x
                    .clamp(-terrain.size.x * 0.5, terrain.size.x * 0.5),
                position.y,
                position
                    .z
                    .clamp(-terrain.size.y * 0.5, terrain.size.y * 0.5),
            )
        };
        ground_at(position, &terrain, &heights, world_mode, chunks.as_deref())
            .or_else(|| (!world_mode).then(|| heights.height(position.x, position.z)))
    });
    let Some(spawn_height) = spawn_height else {
        crate::logging::warning(
            "vehicle",
            "No loaded terrain under the Ford F-150 spawn footprint",
        );
        return;
    };

    let state = VehicleState::new(&vehicle_config);
    let vehicle_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(FORD_F150_MODEL));
    let chassis = commands
        .spawn((
            FordF150,
            Vehicle,
            VehicleConfigComponent(vehicle_config.clone()),
            state,
            RigidBody::Static,
            Collider::cuboid(
                vehicle_config.track + 0.25,
                0.65,
                vehicle_config.wheelbase + 1.0,
            ),
            ColliderDensity(
                vehicle_config.mass
                    / ((vehicle_config.track + 0.25) * 0.65 * (vehicle_config.wheelbase + 1.0)),
            ),
            AngularDamping(0.8),
            LinearDamping(0.03),
            LinearVelocity(Vec3::ZERO),
            AngularVelocity(Vec3::ZERO),
            Transform::from_xyz(FORD_F150_SPAWN_X, spawn_height, 0.0),
            Visibility::default(),
        ))
        .id();
    commands.entity(chassis).with_children(|parent| {
        parent
            .spawn((
                FordF150Model,
                WorldAssetRoot(vehicle_scene),
                ford_f150_model_transform(&vehicle_config),
            ))
            .observe(bind_vehicle_wheels);
    });
    crate::logging::note("vehicle", "Ford F-150 spawned from the Vehicles menu");
}

#[allow(clippy::too_many_arguments)]
fn bind_vehicle_wheels(
    scene_ready: On<WorldInstanceReady>,
    mut commands: Commands,
    children: Query<&Children>,
    names: Query<(&Name, &Transform)>,
    parents: Query<&ChildOf>,
    vehicles: Query<(), With<Vehicle>>,
    vehicle_configs: Query<&VehicleConfigComponent>,
    ford_f150_models: Query<(), With<FordF150Model>>,
    model_transforms: Query<&Transform>,
) {
    let Ok(parent) = parents.get(scene_ready.entity) else {
        warn!("Vehicle model instance has no parent vehicle");
        return;
    };
    let vehicle = parent.parent();
    if vehicles.get(vehicle).is_err() {
        warn!("Vehicle model instance is not attached to a vehicle");
        return;
    }
    let Ok(config) = vehicle_configs.get(vehicle) else {
        warn!("Vehicle model instance has no vehicle configuration");
        return;
    };
    let config = &config.0;
    let Ok(model_transform) = model_transforms.get(scene_ready.entity) else {
        warn!("Vehicle model instance has no transform");
        return;
    };
    let is_ford_f150 = ford_f150_models.get(scene_ready.entity).is_ok();
    let model_wheel_radius = if is_ford_f150 {
        FORD_F150_WHEEL_MODEL_RADIUS
    } else {
        WHEEL_MODEL_RADIUS
    };

    let mut found = [false; 4];
    let mut tire_positions = [None; 4];
    if is_ford_f150 {
        for descendant in children.iter_descendants(scene_ready.entity) {
            let Ok((name, transform)) = names.get(descendant) else {
                continue;
            };
            if name.as_str().starts_with("tire_") {
                if let Some(index) = wheel_index_from_name(name.as_str()) {
                    tire_positions[index] = Some(transform.translation);
                }
            }
        }
    }
    for descendant in children.iter_descendants(scene_ready.entity) {
        let Ok((name, transform)) = names.get(descendant) else {
            continue;
        };
        let Some(index) = wheel_index_from_name(name.as_str()) else {
            continue;
        };
        let is_tire_or_legacy_wheel =
            name.as_str().starts_with("tire_") || name.as_str().starts_with("wheel_");
        found[index] |= is_tire_or_legacy_wheel;
        let mount_offset = if is_ford_f150 && name.as_str().starts_with("rim_") {
            tire_positions[index]
                .map(|tire| {
                    model_transform.rotation
                        * (model_transform.scale * (transform.translation - tire))
                })
                .unwrap_or(Vec3::ZERO)
        } else {
            Vec3::ZERO
        };
        // Detach wheel meshes so suspension animation stays independent of the body transform.
        commands.entity(vehicle).add_child(descendant);
        commands.entity(descendant).insert((
            Wheel {
                vehicle,
                index,
                mount_offset,
                spin_axis: if is_ford_f150 { Vec3::X } else { Vec3::Y },
                base_rotation: model_transform.rotation * transform.rotation,
                base_scale: transform.scale * Vec3::splat(config.wheel_radius / model_wheel_radius),
            },
            Transform::from_translation(
                wheel_offset(config, index) + mount_offset
                    - Vec3::Y * (REST_HEIGHT - config.wheel_radius),
            )
            .with_rotation(model_transform.rotation * transform.rotation)
            .with_scale(transform.scale * Vec3::splat(config.wheel_radius / model_wheel_radius)),
        ));
    }

    let expected_names = if is_ford_f150 {
        [
            "tire_front_left",
            "tire_front_right",
            "tire_rear_left",
            "tire_rear_right",
        ]
    } else {
        ["wheel_fl", "wheel_fr", "wheel_rl", "wheel_rr"]
    };
    let missing = expected_names
        .into_iter()
        .zip(found)
        .filter_map(|(name, found)| (!found).then_some(name))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        warn!(
            "Vehicle model is missing wheel nodes: {}",
            missing.join(", ")
        );
    }
}

/// Shared surface lookup follows the walker's loaded-map/world policy.
pub(crate) fn ground_at(
    position: Vec3,
    config: &TerrainConfig,
    heights: &TerrainHeights,
    world_mode: bool,
    chunks: Option<&WorldChunkNeighborhood>,
) -> Option<f32> {
    if world_mode {
        chunks.and_then(|c| c.sample_render_height(position.x, position.z))
    } else if position.x.abs() > config.size.x * 0.5 || position.z.abs() > config.size.y * 0.5 {
        None
    } else {
        Some(heights.height(position.x, position.z))
    }
}

fn spring_force(compression: f32, velocity: f32, config: &VehicleConfig) -> f32 {
    let omega = config.spring_frequency * std::f32::consts::TAU;
    let corner_mass = config.mass * 0.25;
    (corner_mass * (omega * omega * compression - 2.0 * config.spring_damping * omega * velocity))
        .max(0.0)
}

fn steering_step(angle: f32, input: f32, speed: f32, dt: f32, config: &VehicleConfig) -> f32 {
    let lock = config.steering_degrees.to_radians();
    let target = input.clamp(-1.0, 1.0) * lock;
    let rate = if input == 0.0 {
        // Ignore small residual physics velocities when the car is parked.
        let speed_factor =
            ((speed.abs() - 0.1) / (config.steering_center_speed - 0.1)).clamp(0.0, 1.0);
        config.steering_center_rate * speed_factor
    } else {
        config.steering_rate
    };
    let step = rate.to_radians() * dt;
    (angle + (target - angle).clamp(-step, step)).clamp(-lock, lock)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drive_vehicles(
    time: Res<Time<Fixed>>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    editor: Res<EditorState>,
    driving: Res<Driving>,
    vehicle_menu: Res<VehicleMenu>,
    spatial: SpatialQuery,
    mut vehicles: Query<
        (Entity, &VehicleConfigComponent, &mut VehicleState, Forces),
        With<Vehicle>,
    >,
) {
    if editor.open {
        return;
    }
    let dt = time.delta_secs().max(0.001);
    for (entity, vehicle_config, mut state, mut forces) in &mut vehicles {
        let config = &vehicle_config.0;
        let occupied = driving.vehicle == Some(entity);
        if !occupied {
            state.contacts = [None; 4];
            continue;
        }
        let active = !vehicle_menu.open;
        let throttle = if active {
            throttle_input(&keys, trigger_axis(&gamepads))
        } else {
            0.0
        };
        let steer = if active {
            let stick = left_stick(&gamepads);
            steering_input(&keys, stick.x)
        } else {
            0.0
        };
        let position = forces.position().0;
        let rotation = forces.rotation().0;
        let up = rotation * Vec3::Y;
        let forward = rotation * Vec3::NEG_Z;
        state.yaw = rotation.to_euler(EulerRot::YXZ).0;
        state.speed = forces.linear_velocity().dot(forward);
        state.steering = steering_step(state.steering, steer, state.speed, dt, config);
        let rest = (REST_HEIGHT - config.wheel_radius).max(0.05);
        let max_length = rest + SUSPENSION_TRAVEL;
        let filter = SpatialQueryFilter::from_excluded_entities([entity]);
        state.contacts = [None; 4];
        let Ok(down) = Dir3::new(-up) else {
            continue;
        };
        for index in 0..4 {
            let origin = position + rotation * wheel_offset(config, index);
            let Some(hit) = spatial.cast_ray(
                origin,
                down,
                max_length + config.wheel_radius,
                true,
                &filter,
            ) else {
                state.wheel_lengths[index] = max_length;
                state.wheel_slip[index] = (state.wheel_slip[index]
                    + throttle * config.acceleration * dt)
                    .clamp(-config.top_speed, config.top_speed);
                state.wheel_spin[index] += state.wheel_slip[index] * dt / config.wheel_radius;
                continue;
            };
            if hit.normal.dot(up) < 0.2 {
                state.wheel_lengths[index] = max_length;
                continue;
            }
            let length = (hit.distance - config.wheel_radius).clamp(0.0, max_length);
            state.wheel_lengths[index] = length;
            let point = origin - up * hit.distance;
            let velocity = forces.velocity_at_point(point);
            let load = spring_force(rest - length, velocity.dot(up), config);
            if load <= 0.0 {
                continue;
            }
            forces.apply_force_at_point(up * load, origin);

            let steer_rotation = if index < 2 {
                Quat::from_rotation_y(state.steering)
            } else {
                Quat::IDENTITY
            };
            let wheel_forward = rotation * steer_rotation * Vec3::NEG_Z;
            let tangent_forward =
                (wheel_forward - hit.normal * wheel_forward.dot(hit.normal)).normalize_or_zero();
            let tangent_right = tangent_forward.cross(hit.normal).normalize_or_zero();
            let forward_speed = velocity.dot(tangent_forward);
            let side_speed = velocity.dot(tangent_right);
            let corner_mass = config.mass * 0.25;
            let braking = !active || throttle * state.speed < -0.1;
            let longitudinal = if braking || throttle == 0.0 {
                let deceleration = if braking { config.braking } else { 1.2 };
                -forward_speed.signum()
                    * (deceleration * corner_mass).min(forward_speed.abs() * corner_mass / dt)
            } else if (throttle > 0.0 && state.speed >= config.top_speed)
                || (throttle < 0.0 && state.speed <= -config.reverse_speed)
            {
                0.0
            } else {
                throttle * config.acceleration * corner_mass
            };
            let lateral = -side_speed * corner_mass * 6.0;
            let tyre_force = (tangent_forward * longitudinal + tangent_right * lateral)
                .clamp_length_max(load * config.tyre_grip * state.grip[index]);
            forces.apply_force_at_point(tyre_force, point);
            let excess = if !braking && throttle != 0.0 {
                longitudinal - tyre_force.dot(tangent_forward)
            } else {
                0.0
            };
            if excess.abs() > 0.01 {
                state.wheel_slip[index] = (state.wheel_slip[index]
                    + excess * dt / (corner_mass * config.wheel_spin_mass_fraction))
                    .clamp(-config.top_speed, config.top_speed);
            } else {
                state.wheel_slip[index] *= (-config.wheel_spin_decay * dt).exp();
            }
            let slip_speed = state.wheel_slip[index];
            state.wheel_spin[index] += (forward_speed + slip_speed) * dt / config.wheel_radius;
            state.contacts[index] = Some(WheelContact {
                entity: hit.entity,
                point,
                load,
                ground_speed: forward_speed,
                slip_speed,
            });
        }
    }
}

fn animate_wheels(
    vehicles: Query<(&VehicleState, &VehicleConfigComponent), With<Vehicle>>,
    mut wheels: Query<(&Wheel, &mut Transform), Without<Vehicle>>,
) {
    for (wheel, mut transform) in &mut wheels {
        let Ok((state, vehicle_config)) = vehicles.get(wheel.vehicle) else {
            continue;
        };
        let config = &vehicle_config.0;
        let steer = if wheel.index < 2 { state.steering } else { 0.0 };
        let steer_rotation = Quat::from_rotation_y(steer);
        transform.translation = wheel_offset(config, wheel.index)
            + steer_rotation * wheel.mount_offset
            - Vec3::Y * state.wheel_lengths[wheel.index];
        transform.rotation = steer_rotation
            * wheel.base_rotation
            * Quat::from_axis_angle(wheel.spin_axis, -state.wheel_spin[wheel.index]);
        transform.scale = wheel.base_scale;
    }
}

/// Keep only the occupied vehicle in the dynamic physics simulation.
pub(crate) fn sync_vehicle_physics(
    mut commands: Commands,
    driving: Res<Driving>,
    mut vehicles: Query<
        (
            Entity,
            &RigidBody,
            &mut LinearVelocity,
            &mut AngularVelocity,
            &mut VehicleState,
        ),
        With<Vehicle>,
    >,
) {
    for (entity, body, mut velocity, mut angular_velocity, mut state) in &mut vehicles {
        let active = driving.vehicle == Some(entity);
        let is_dynamic = matches!(body, RigidBody::Dynamic);
        if active == is_dynamic {
            continue;
        }
        let mut entity_commands = commands.entity(entity);
        entity_commands.insert(if active {
            RigidBody::Dynamic
        } else {
            RigidBody::Static
        });
        if active {
            entity_commands.remove::<Sleeping>();
        }
        velocity.0 = Vec3::ZERO;
        angular_velocity.0 = Vec3::ZERO;
        state.speed = 0.0;
        state.contacts = [None; 4];
        state.wheel_slip = [0.0; 4];
        state.grip = [1.0; 4];
    }
}

/// Enter or exit a nearby vehicle with E.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn interact_vehicle(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    input: VehicleInteractionInput,
    mut driving: ResMut<Driving>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut look: ResMut<LookAngles>,
    spatial: SpatialQuery,
    terrain_colliders: Query<Entity, Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    excavators: Query<(), With<crate::excavator::Excavator>>,
    vehicles: Query<
        (
            Entity,
            &Transform,
            &VehicleState,
            &LinearVelocity,
            &VehicleConfigComponent,
        ),
        (With<Vehicle>, Without<Player>),
    >,
    mut players: Query<
        (Entity, &mut Transform, &mut PlayerVelocity),
        (With<Player>, Without<Vehicle>),
    >,
) {
    driving.interaction_handled = false;
    let gamepad_interact = button_just_pressed(&input.gamepads, GamepadButton::West);
    let interaction_pressed = match driving.vehicle {
        Some(entity) if excavators.get(entity).is_ok() => {
            keys.just_pressed(KeyCode::KeyF) || gamepad_interact
        }
        _ => keys.just_pressed(KeyCode::KeyE) || gamepad_interact,
    };
    if input.editor.open || input.radial.open || !interaction_pressed || input.keyboard_blocked.0 {
        return;
    }
    let Ok((player_entity, mut player, mut velocity)) = players.single_mut() else {
        return;
    };
    if let Some(entity) = driving.vehicle {
        driving.interaction_handled = true;
        let Ok((_, vehicle, state, body_velocity, config)) = vehicles.get(entity) else {
            driving.vehicle = None;
            return;
        };
        if body_velocity.0.length() > 1.0 {
            return;
        }
        let side = Quat::from_rotation_y(state.yaw) * Vec3::X * (config.0.track * 0.5 + 1.0);
        let world_mode = world.as_ref().is_some_and(|w| w.enabled);
        let exit = [vehicle.translation + side, vehicle.translation - side]
            .into_iter()
            .find_map(|candidate| {
                ground_at(candidate, &terrain, &heights, world_mode, chunks.as_deref()).and_then(
                    |ground| {
                        let position =
                            Vec3::new(candidate.x, ground + STAND_OFFSET + 0.02, candidate.z);
                        let filter = SpatialQueryFilter::from_excluded_entities([player_entity]);
                        let blocked = spatial.shape_intersections(
                            &Collider::capsule(BODY_RADIUS, BODY_LENGTH),
                            position,
                            Quat::IDENTITY,
                            &filter,
                        );
                        blocked
                            .iter()
                            .all(|entity| terrain_colliders.get(*entity).is_ok())
                            .then_some((candidate, ground))
                    },
                )
            });
        if let Some((candidate, ground)) = exit {
            player.translation = Vec3::new(candidate.x, ground + STAND_OFFSET, candidate.z);
            velocity.0 = Vec3::ZERO;
            look.yaw = state.yaw;
            commands.entity(player_entity).remove::<ColliderDisabled>();
            driving.vehicle = None;
            crate::logging::note("vehicle", "Player exited vehicle");
        }
    } else if let Some((entity, _, _, _, _)) = vehicles
        .iter()
        .filter(|(_, transform, _, _, _)| {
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
        commands.entity(player_entity).insert(ColliderDisabled);
        crate::logging::note("vehicle", "Player entered vehicle");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn vehicle_hint(
    mut contexts: EguiContexts,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    editor: Res<EditorState>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    vehicle_menu: Res<VehicleMenu>,
    driving: Res<Driving>,
    mut reset: ResMut<VehicleResetRequest>,
    vehicles: Query<(Entity, &Transform, &LinearVelocity), With<Vehicle>>,
    excavators: Query<(), With<crate::excavator::Excavator>>,
    players: Query<&Transform, (With<Player>, Without<Vehicle>)>,
) {
    if editor.open || vehicle_menu.open {
        return;
    }
    let speed_kmh = driving.vehicle.and_then(|entity| {
        vehicles
            .get(entity)
            .ok()
            .map(|(_, _, velocity)| vehicle_speed_kmh(velocity.0))
    });
    let text = if let Some(entity) = driving.vehicle {
        vehicles.get(entity).ok().map(|(_, _, velocity)| {
            if excavators.get(entity).is_ok() {
                "W/S or RT/LT: drive  |  A/D or left stick: steer  |  C/Y: camera  |  Q/E: body  |  Num 8/2: boom  |  Num 6/4: stick  |  Num 9/7: bucket  |  F/X: exit"
            } else if velocity.0.length() > 1.0 {
                "W/S or RT/LT: drive  |  A/D or left stick: steer  |  C/Y: camera  |  B: right vehicle  |  Stop to exit (E/X)"
            } else {
                "W/S or RT/LT: drive  |  A/D or left stick: steer  |  C/Y: camera  |  B: right vehicle  |  E/X: exit"
            }
        })
    } else {
        players.single().ok().and_then(|player| {
            vehicles
                .iter()
                .any(|(_, vehicle, _)| {
                    vehicle.translation.distance(player.translation) <= ENTRY_DISTANCE
                })
                .then_some(
                    if world_settings
                        .as_ref()
                        .is_some_and(|settings| settings.enabled)
                    {
                        "E/X: enter vehicle"
                    } else {
                        "E/X: enter vehicle  |  F2: World Editor"
                    },
                )
        })
    };
    if let (Some(text), Ok(ctx)) = (text, contexts.ctx_mut()) {
        let in_vehicle = driving.vehicle.is_some();
        if in_vehicle
            && !ctx.egui_wants_keyboard_input()
            && (keys.just_pressed(KeyCode::KeyR)
                || button_just_pressed(&gamepads, GamepadButton::East))
        {
            reset.0 = true;
        }
        egui::Area::new(egui::Id::new("vehicle_hint"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -20.0])
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::window(ui.style()).show(ui, |ui| {
                    ui.label(text);
                    if let Some(speed_kmh) = speed_kmh {
                        ui.label(format!("Speed: {speed_kmh:.0} km/h"));
                    }
                });
            });
    }
}

fn vehicle_speed_kmh(velocity: Vec3) -> f32 {
    Vec3::new(velocity.x, 0.0, velocity.z).length() * 3.6
}

// Reset only the occupied vehicle, keeping its horizontal heading and using
// nearby collision surfaces rather than a heightmap that could skip a cave.
#[allow(clippy::type_complexity)]
pub(crate) fn reset_vehicle(
    mut commands: Commands,
    mut request: ResMut<VehicleResetRequest>,
    driving: Res<Driving>,
    spatial: SpatialQuery,
    mut vehicles: Query<
        (
            &VehicleConfigComponent,
            &mut Transform,
            &mut LinearVelocity,
            &mut AngularVelocity,
            &mut VehicleState,
        ),
        With<Vehicle>,
    >,
) {
    if !std::mem::take(&mut request.0) {
        return;
    }
    let Some(entity) = driving.vehicle else {
        return;
    };
    let Ok((config, mut transform, mut velocity, mut angular_velocity, mut state)) =
        vehicles.get_mut(entity)
    else {
        crate::logging::warning(
            "vehicle",
            "Cannot right the occupied vehicle: it is unavailable",
        );
        return;
    };
    let forward = transform.rotation * Vec3::NEG_Z;
    let horizontal = Vec2::new(forward.x, forward.z);
    let yaw = if horizontal.length_squared() > 0.0001 {
        (-horizontal.x).atan2(-horizontal.y)
    } else {
        state.yaw
    };
    let upright = Quat::from_rotation_y(yaw);
    let mut height = transform.translation.y + 0.5;
    let filter = SpatialQueryFilter::from_excluded_entities([entity]);
    for index in 0..4 {
        let origin =
            transform.translation + upright * wheel_offset(&config.0, index) + Vec3::Y * 0.5;
        if let Some(hit) = spatial.cast_ray(origin, Dir3::NEG_Y, 5.0, true, &filter) {
            if hit.normal.y > 0.2 {
                height = height.max(origin.y - hit.distance + REST_HEIGHT + SPAWN_EXTRA_CLEARANCE);
            }
        }
    }
    transform.translation.y = height;
    transform.rotation = upright;
    velocity.0 = Vec3::ZERO;
    angular_velocity.0 = Vec3::ZERO;
    state.yaw = yaw;
    state.speed = 0.0;
    state.steering = 0.0;
    state.wheel_slip = [0.0; 4];
    state.grip = [1.0; 4];
    state.wheel_lengths = [(REST_HEIGHT - config.0.wheel_radius) + SUSPENSION_TRAVEL; 4];
    commands.entity(entity).remove::<Sleeping>();
    crate::logging::note("vehicle", "Righted the occupied vehicle");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{build_chunk_mesh, source_for};
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    #[test]
    fn vehicle_speed_readout_uses_horizontal_speed_in_kilometres_per_hour() {
        assert_eq!(vehicle_speed_kmh(Vec3::new(3.0, 40.0, 4.0)), 18.0);
    }

    #[test]
    fn gamepad_throttle_and_steering_preserve_keyboard_controls() {
        let mut keys = ButtonInput::default();
        assert_eq!(throttle_input(&keys, 0.75), 0.75);
        assert_eq!(throttle_input(&keys, -0.5), -0.5);
        keys.press(KeyCode::KeyW);
        assert_eq!(throttle_input(&keys, 0.75), 1.0);

        keys.reset_all();
        assert_eq!(steering_input(&keys, 0.8), -0.8);
        keys.press(KeyCode::KeyA);
        assert!((steering_input(&keys, 0.8) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn vehicles_are_not_spawned_during_startup() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins((VehiclePlugin, crate::excavator::ExcavatorPlugin));
        app.add_systems(Startup, || {});
        app.world_mut().run_schedule(Startup);

        assert!(!app
            .world()
            .iter_entities()
            .any(|entity| entity.get::<Vehicle>().is_some()));
    }

    #[test]
    fn vehicle_plugin_initializes_spawn_requests_without_the_garage_menu() {
        let mut app = App::new();
        app.add_plugins(VehiclePlugin);

        assert!(app
            .world()
            .contains_resource::<Messages<VehicleSpawnRequested>>());
    }

    fn driving_app(height: f32, ground: bool) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )))
        .insert_resource(Time::<Fixed>::from_hz(120.0))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<EditorState>()
        .init_resource::<VehicleConfig>()
        .init_resource::<Driving>()
        .init_resource::<VehicleMenu>()
        .init_resource::<VehicleResetRequest>()
        .add_systems(Update, reset_vehicle)
        .add_systems(Update, sync_vehicle_physics)
        .add_systems(
            FixedPostUpdate,
            drive_vehicles
                .after(PhysicsSystems::Prepare)
                .before(PhysicsSystems::StepSimulation),
        );
        if ground {
            app.world_mut().spawn((
                RigidBody::Static,
                Collider::cuboid(100.0, 1.0, 100.0),
                Transform::from_xyz(0.0, -0.5, 0.0),
            ));
        }
        let config = VehicleConfig::default();
        let entity = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(config.clone()),
                Transform::from_xyz(0.0, height, 0.0),
                RigidBody::Dynamic,
                Collider::cuboid(config.track + 0.25, 0.65, config.wheelbase + 1.0),
                ColliderDensity(
                    config.mass / ((config.track + 0.25) * 0.65 * (config.wheelbase + 1.0)),
                ),
                AngularDamping(0.8),
                LinearDamping(0.03),
                VehicleState {
                    yaw: 0.0,
                    speed: 0.0,
                    wheel_lengths: [REST_HEIGHT - config.wheel_radius; 4],
                    contacts: [None; 4],
                    wheel_spin: [0.0; 4],
                    wheel_slip: [0.0; 4],
                    grip: [1.0; 4],
                    steering: 0.0,
                },
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(entity);
        app.finish();
        app.cleanup();
        (app, entity)
    }

    #[test]
    fn vehicle_save_round_trip_restores_transform_motion_and_occupancy() {
        let mut world = World::new();
        world.spawn((
            crate::excavator::Excavator,
            Vehicle,
            Transform::from_xyz(8.0, 1.0, 0.0),
        ));
        let vehicle = world
            .spawn((
                KeiTruck,
                Vehicle,
                VehicleState {
                    yaw: 0.0,
                    speed: 0.0,
                    wheel_lengths: [REST_HEIGHT; 4],
                    wheel_spin: [0.0; 4],
                    wheel_slip: [0.0; 4],
                    grip: [1.0; 4],
                    contacts: [None; 4],
                    steering: 0.0,
                },
                Transform::from_xyz(2.0, 3.0, 4.0),
                RigidBody::Dynamic,
                LinearVelocity(Vec3::new(5.0, 0.0, 0.0)),
                AngularVelocity(Vec3::new(0.0, 0.0, 0.5)),
            ))
            .id();
        world.insert_resource(Driving {
            vehicle: Some(vehicle),
            interaction_handled: false,
        });
        let saved = save_state(&world).unwrap();
        world.get_mut::<Transform>(vehicle).unwrap().translation = Vec3::ZERO;
        world.get_mut::<LinearVelocity>(vehicle).unwrap().0 = Vec3::ZERO;
        world.resource_mut::<Driving>().vehicle = None;

        load_state(&mut world, &saved).unwrap();

        assert_eq!(
            world.get::<Transform>(vehicle).unwrap().translation,
            Vec3::new(2.0, 3.0, 4.0)
        );
        assert_eq!(
            world.get::<LinearVelocity>(vehicle).unwrap().0,
            Vec3::new(5.0, 0.0, 0.0)
        );
        assert_eq!(world.resource::<Driving>().vehicle, Some(vehicle));
        assert_eq!(
            *world.get::<RigidBody>(vehicle).unwrap(),
            RigidBody::Dynamic
        );
    }

    #[test]
    fn vehicle_save_round_trip_handles_a_world_without_a_kei_truck() {
        let mut world = World::new();
        let saved = save_state(&world).unwrap();
        assert_eq!(saved, serde_json::json!({"spawned": false}));
        load_state(&mut world, &saved).unwrap();
    }

    #[test]
    fn legacy_vehicle_save_queues_a_restore_when_no_kei_truck_exists() {
        let mut world = World::new();
        world.insert_resource(PendingVehicleRestore::default());
        let saved = serde_json::json!({
            "position": [2.0, 3.0, 4.0],
            "rotation": [0.0, 0.0, 0.0, 1.0],
            "linear_velocity": [5.0, 0.0, 0.0],
            "angular_velocity": [0.0, 0.0, 0.5],
            "driving": false,
        });

        load_state(&mut world, &saved).unwrap();

        assert_eq!(
            world
                .resource::<PendingVehicleRestore>()
                .0
                .unwrap()
                .position,
            Vec3::new(2.0, 3.0, 4.0)
        );
    }

    fn frames(app: &mut App, count: usize) {
        for _ in 0..count {
            app.update();
        }
    }

    #[test]
    fn driving_on_terrain_records_loaded_wheel_tracks() {
        let (mut app, _) = driving_app(2.0, false);
        crate::tire_tracks::install_driving_test_tracks(&mut app);
        frames(&mut app, 240);
        assert_eq!(crate::tire_tracks::driving_test_track_count(&app), 0);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        frames(&mut app, 180);
        assert!(crate::tire_tracks::driving_test_track_count(&app) > 0);
    }

    #[test]
    fn disabled_tire_tracks_do_not_record_new_marks() {
        let (mut app, _) = driving_app(2.0, false);
        crate::tire_tracks::install_driving_test_tracks(&mut app);
        frames(&mut app, 240);
        app.world_mut()
            .resource_mut::<crate::configuration::GameConfiguration>()
            .tire_tracks_enabled = false;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        frames(&mut app, 180);
        assert_eq!(crate::tire_tracks::driving_test_track_count(&app), 0);
    }

    #[test]
    fn steering_moves_gradually_and_reverses_without_jumping() {
        let config = VehicleConfig::default();
        let lock = config.steering_degrees.to_radians();
        let first = steering_step(0.0, 1.0, 0.0, 0.1, &config);
        assert!(first > 0.0 && first < lock);
        let full = steering_step(first, 1.0, 0.0, 1.0, &config);
        assert!((full - lock).abs() < 1e-6);
        let reversed = steering_step(full, -1.0, 0.0, 0.1, &config);
        assert!(reversed > 0.0 && reversed < full);
        assert!((steering_step(full, -1.0, 0.0, 2.0, &config) + lock).abs() < 1e-6);

        let small_steps = (0..10).fold(0.0, |angle, _| {
            steering_step(angle, 1.0, 0.0, 0.01, &config)
        });
        assert!((small_steps - first).abs() < 1e-6);
    }

    #[test]
    fn loaded_wheels_spin_when_drive_force_exceeds_grip() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 240);
        app.world_mut()
            .get_mut::<VehicleState>(vehicle)
            .unwrap()
            .grip = [0.35; 4];
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        frames(&mut app, 60);
        let state = app.world().get::<VehicleState>(vehicle).unwrap();
        assert!(state
            .contacts
            .iter()
            .flatten()
            .any(|contact| contact.load > 0.0 && contact.slip_speed.abs() > 0.5));
        assert!(state.wheel_spin.iter().any(|rotation| rotation.abs() > 1.0));
    }

    #[test]
    fn steering_holds_at_rest_and_centers_faster_with_speed_in_either_direction() {
        let config = VehicleConfig::default();
        let angle = config.steering_degrees.to_radians();
        assert_eq!(steering_step(angle, 0.0, 0.0, 1.0, &config), angle);
        assert_eq!(steering_step(angle, 0.0, 0.1, 1.0, &config), angle);
        let slow = steering_step(angle, 0.0, 2.0, 0.1, &config);
        let fast = steering_step(angle, 0.0, 10.0, 0.1, &config);
        assert!(fast > 0.0 && fast < slow && slow < angle);
        assert_eq!(fast, steering_step(angle, 0.0, -10.0, 0.1, &config));
        assert_eq!(steering_step(-angle, 0.0, 10.0, 1.0, &config), 0.0);
    }

    #[test]
    fn parked_car_keeps_steering_after_releasing_input() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 240);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyA);
        frames(&mut app, 6);
        let angle = app.world().get::<VehicleState>(vehicle).unwrap().steering;
        assert!(angle > 0.0 && angle < VehicleConfig::default().steering_degrees.to_radians());
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::KeyA);
        frames(&mut app, 60);
        assert!((app.world().get::<VehicleState>(vehicle).unwrap().steering - angle).abs() < 1e-5);
    }

    #[test]
    fn spawn_clears_the_highest_part_of_the_footprint() {
        let config = VehicleConfig::default();
        let height = vehicle_spawn_height(&config, |position| {
            Some(if position.x > 0.0 && position.z < 0.0 {
                4.0
            } else {
                1.0
            })
        })
        .unwrap();
        assert!((height - (4.0 + REST_HEIGHT)).abs() < f32::EPSILON);
        assert!(vehicle_spawn_height(&config, |_| None).is_none());
    }

    #[test]
    fn reset_rights_only_the_occupied_body_and_clears_momentum() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 120);
        let yaw = 0.7;
        {
            let mut transform = app.world_mut().get_mut::<Transform>(vehicle).unwrap();
            transform.rotation =
                Quat::from_rotation_y(yaw) * Quat::from_rotation_z(std::f32::consts::PI);
        }
        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::new(1.0, 0.0, 2.0);
        app.world_mut()
            .get_mut::<AngularVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::splat(1.0);
        app.world_mut().resource_mut::<VehicleResetRequest>().0 = true;
        app.update();
        let transform = app.world().get::<Transform>(vehicle).unwrap();
        assert!((transform.rotation * Vec3::Y - Vec3::Y).length() < 1e-4);
        assert!(
            (transform.rotation * Vec3::NEG_Z - Quat::from_rotation_y(yaw) * Vec3::NEG_Z).length()
                < 0.02
        );
        assert!(transform.translation.y > 0.9);
        assert_eq!(
            app.world().get::<LinearVelocity>(vehicle).unwrap().0,
            Vec3::ZERO
        );
        assert_eq!(
            app.world().get::<AngularVelocity>(vehicle).unwrap().0,
            Vec3::ZERO
        );
        frames(&mut app, 120);
        let transform = app.world().get::<Transform>(vehicle).unwrap();
        assert!(transform.translation.y > 0.6 && transform.translation.y < 1.1);
        assert!((transform.rotation * Vec3::Y).y > 0.98);

        app.world_mut().resource_mut::<Driving>().vehicle = None;
        let before = *app.world().get::<Transform>(vehicle).unwrap();
        app.world_mut().resource_mut::<VehicleResetRequest>().0 = true;
        app.world_mut().run_schedule(Update);
        assert_eq!(*app.world().get::<Transform>(vehicle).unwrap(), before);
    }

    #[test]
    fn vehicle_settles_on_raycast_suspension_then_drives_and_steers() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 240);
        let settled = app.world().get::<Transform>(vehicle).unwrap().translation;
        assert!(settled.y > 0.6 && settled.y < 1.0, "{settled:?}");
        assert!(
            app.world()
                .get::<LinearVelocity>(vehicle)
                .unwrap()
                .0
                .length()
                < 0.5
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyA);
        frames(&mut app, 90);
        let transform = *app.world().get::<Transform>(vehicle).unwrap();
        let state = app.world().get::<VehicleState>(vehicle).unwrap();
        assert!(transform.translation.z < -1.0);
        assert!(state.yaw > 0.0);
        assert!(state.wheel_spin.iter().any(|spin| *spin > 0.0));
    }

    #[test]
    fn airborne_wheels_do_not_apply_drive_force() {
        let (mut app, vehicle) = driving_app(20.0, false);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        frames(&mut app, 60);
        let transform = app.world().get::<Transform>(vehicle).unwrap();
        assert!(transform.translation.y < 19.0);
        assert!(transform.translation.z.abs() < 0.01);
    }

    #[test]
    fn chassis_collides_with_a_wall_and_can_reverse() {
        let (mut app, vehicle) = driving_app(2.0, true);
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(20.0, 5.0, 0.5),
            Transform::from_xyz(0.0, 2.0, -6.0),
        ));
        frames(&mut app, 180);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        frames(&mut app, 180);
        let position = app.world().get::<Transform>(vehicle).unwrap().translation;
        assert!(position.z > -5.0, "{position:?}");
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::KeyW);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyS);
        frames(&mut app, 90);
        let reversed = app.world().get::<Transform>(vehicle).unwrap().translation;
        assert!(
            reversed.z > position.z + 0.5,
            "{position:?} -> {reversed:?}"
        );
    }

    #[test]
    fn parked_vehicle_stays_near_spawn_on_the_default_hills() {
        let (mut app, vehicle) = driving_app(2.0, false);
        app.world_mut().resource_mut::<Driving>().vehicle = None;
        app.update();
        assert!(matches!(
            app.world().get::<RigidBody>(vehicle),
            Some(RigidBody::Static)
        ));
        let terrain = TerrainConfig::default();
        let source = source_for(&terrain);
        app.world_mut()
            .get_mut::<Transform>(vehicle)
            .unwrap()
            .translation
            .y = vehicle_spawn_height(&VehicleConfig::default(), |position| {
            Some(source.height(position.x, position.z))
        })
        .unwrap();
        for x in 1..=3 {
            for z in 1..=3 {
                let mesh = build_chunk_mesh(&terrain, &source, IVec2::new(x, z));
                if let Some(collider) = Collider::trimesh_from_mesh(&mesh) {
                    app.world_mut()
                        .spawn((RigidBody::Static, collider, Transform::default()));
                }
            }
        }
        frames(&mut app, 600);
        let pos = app.world().get::<Transform>(vehicle).unwrap().translation;
        assert!(Vec2::new(pos.x, pos.z).length() < 2.0, "{pos:?}");
        assert!(pos.y.is_finite() && pos.y > -1.0, "{pos:?}");
    }

    #[test]
    fn occupied_vehicle_reactivates_and_exited_vehicle_freezes() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 120);
        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::new(1.0, 0.0, 0.0);
        app.world_mut()
            .get_mut::<AngularVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::Y;
        app.world_mut().resource_mut::<Driving>().vehicle = None;
        app.update();
        assert!(matches!(
            app.world().get::<RigidBody>(vehicle),
            Some(RigidBody::Static)
        ));
        assert_eq!(
            app.world().get::<LinearVelocity>(vehicle).unwrap().0,
            Vec3::ZERO
        );
        assert_eq!(
            app.world().get::<AngularVelocity>(vehicle).unwrap().0,
            Vec3::ZERO
        );
        let contacts = &app.world().get::<VehicleState>(vehicle).unwrap().contacts;
        assert!(contacts.iter().all(Option::is_none));
        let parked = *app.world().get::<Transform>(vehicle).unwrap();
        frames(&mut app, 120);
        assert_eq!(*app.world().get::<Transform>(vehicle).unwrap(), parked);

        app.world_mut().entity_mut(vehicle).insert(Sleeping);
        app.world_mut().resource_mut::<Driving>().vehicle = Some(vehicle);
        app.update();
        assert!(matches!(
            app.world().get::<RigidBody>(vehicle),
            Some(RigidBody::Dynamic)
        ));
        assert!(app.world().get::<Sleeping>(vehicle).is_none());
    }

    #[test]
    fn maximum_suspension_tuning_remains_stable() {
        let (mut app, vehicle) = driving_app(2.0, true);
        {
            let mut config = app.world_mut().resource_mut::<VehicleConfig>();
            config.spring_frequency = 6.0;
            config.spring_damping = 2.0;
        }
        frames(&mut app, 600);
        let pos = app.world().get::<Transform>(vehicle).unwrap().translation;
        let velocity = app.world().get::<LinearVelocity>(vehicle).unwrap().0;
        assert!(pos.y > 0.5 && pos.y < 1.3, "{pos:?}");
        assert!(velocity.length() < 1.0, "{velocity:?}");
    }

    #[test]
    fn springs_push_but_do_not_pull() {
        let config = VehicleConfig::default();
        assert!(spring_force(0.1, 0.0, &config) > 0.0);
        assert_eq!(spring_force(-0.2, 0.0, &config), 0.0);
        assert!(spring_force(0.1, -1.0, &config) > spring_force(0.1, 0.0, &config));
    }

    #[test]
    fn wheel_layout_places_front_ahead_and_left_on_left() {
        let config = VehicleConfig::default();
        assert!(wheel_offset(&config, 0).z < 0.0);
        assert!(wheel_offset(&config, 0).x < 0.0);
        assert!(wheel_offset(&config, 3).z > 0.0);
        assert!(wheel_offset(&config, 3).x > 0.0);
    }

    #[test]
    fn vehicle_model_orientation_and_dimensions_match_physics() {
        let config = VehicleConfig::default();
        let transform = vehicle_model_transform(&config);
        assert!((transform.rotation * -Vec3::X + Vec3::Z).length() < 1e-5);
        assert!((transform.rotation * Vec3::Z + Vec3::X).length() < 1e-5);
        assert!((transform.scale.x * MODEL_WHEELBASE - config.wheelbase).abs() < 1e-5);
        assert!((transform.scale.z * MODEL_TRACK - config.track).abs() < 1e-5);
        assert!((transform.scale.y * WHEEL_MODEL_RADIUS - config.wheel_radius).abs() < 1e-6);
        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets")
            .join(VEHICLE_MODEL);
        assert!(
            model.is_file(),
            "missing vehicle model: {}",
            model.display()
        );
    }

    #[test]
    fn ford_f150_model_orientation_and_dimensions_match_physics() {
        let config = VehicleConfig::default().for_ford_f150();
        let transform = ford_f150_model_transform(&config);
        assert!((transform.rotation * Vec3::Z + Vec3::Z).length() < 1e-5);
        assert_eq!(transform.scale, Vec3::ONE);
        let front_axle_z = transform.translation.z
            + (transform.rotation * Vec3::Z * FORD_F150_MODEL_FRONT_AXLE_Z).z;
        let rear_axle_z = transform.translation.z
            + (transform.rotation * Vec3::Z * FORD_F150_MODEL_REAR_AXLE_Z).z;
        assert!((front_axle_z + config.wheelbase * 0.5).abs() < 1e-3);
        assert!((rear_axle_z - config.wheelbase * 0.5).abs() < 1e-3);
        assert!((config.track - FORD_F150_MODEL_TRACK).abs() < 1e-5);
        assert!((config.wheel_radius - FORD_F150_WHEEL_MODEL_RADIUS).abs() < 1e-6);
        assert!((config.wheelbase - FORD_F150_MODEL_WHEELBASE).abs() < 1e-5);
        assert!(
            (transform.translation.y + FORD_F150_MODEL_WHEEL_CENTER_Y + REST_HEIGHT
                - config.wheel_radius)
                .abs()
                < 1e-5
        );
        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets")
            .join(FORD_F150_MODEL);
        assert!(
            model.is_file(),
            "missing vehicle model: {}",
            model.display()
        );
    }

    #[test]
    fn vehicle_model_wheel_names_map_to_physics_corners() {
        assert_eq!(wheel_index_from_name("wheel_fl"), Some(0));
        assert_eq!(wheel_index_from_name("wheel_fr"), Some(1));
        assert_eq!(wheel_index_from_name("wheel_rl"), Some(2));
        assert_eq!(wheel_index_from_name("wheel_rr"), Some(3));
        assert_eq!(wheel_index_from_name("tire_front_left"), Some(0));
        assert_eq!(wheel_index_from_name("rim_front_left"), Some(0));
        assert_eq!(wheel_index_from_name("tire_front_right"), Some(1));
        assert_eq!(wheel_index_from_name("rim_front_right"), Some(1));
        assert_eq!(wheel_index_from_name("tire_rear_left"), Some(2));
        assert_eq!(wheel_index_from_name("rim_rear_left"), Some(2));
        assert_eq!(wheel_index_from_name("tire_rear_right"), Some(3));
        assert_eq!(wheel_index_from_name("rim_rear_right"), Some(3));
        assert_eq!(wheel_index_from_name("cab"), None);
        assert_eq!(wheel_index_from_name("tray"), None);
    }

    #[test]
    fn detached_wheel_scale_preserves_round_tyres() {
        let config = VehicleConfig::default();
        let base_scale = Vec3::new(0.620746, 0.170532, 0.620746);
        let wheel_scale = base_scale * (config.wheel_radius / WHEEL_MODEL_RADIUS);
        assert!((wheel_scale.x - wheel_scale.z).abs() < 1e-6);
        assert!(
            (wheel_scale.x * WHEEL_MODEL_RADIUS - config.wheel_radius * base_scale.x).abs() < 1e-6
        );
    }
}
