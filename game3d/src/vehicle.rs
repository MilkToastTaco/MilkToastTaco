//! A drivable rigid-body vehicle with four raycast suspension contacts.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_2;
use std::fs;

use avian3d::prelude::*;
use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfMaterialName;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::configuration::GameConfiguration;
use crate::editor::EditorState;
use crate::gamepad_input::{button_just_pressed, button_pressed, left_stick, trigger_axis};
use crate::maps::{TerrainHeights, find_maps_dir};
use crate::player::{
    BODY_LENGTH, BODY_RADIUS, LookAngles, Player, PlayerVelocity, STAND_OFFSET, UiKeyboardBlocked,
};
use crate::temperature::PlayerTemperature;
use crate::terrain::{HeightSource, TerrainChunk, TerrainConfig};
use crate::vehicle_definitions::{VehicleCatalog, VehicleDefinition, VehicleModelDefinition};
use crate::vehicle_menu::{VehicleKind, VehicleMenu, VehicleSpawnRequested};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

#[derive(SystemParam)]
pub(crate) struct VehicleInteractionInput<'w, 's> {
    gamepads: Query<'w, 's, &'static Gamepad>,
    radial: Res<'w, crate::inventory::RadialMenu>,
    editor: Res<'w, EditorState>,
    keyboard_blocked: Res<'w, UiKeyboardBlocked>,
    depot_terminal: Option<Res<'w, crate::depots::DepotTerminalMenu>>,
}

const ENTRY_DISTANCE: f32 = 3.2;
pub(crate) const REST_HEIGHT: f32 = 0.85;
const SUSPENSION_TRAVEL: f32 = 0.35;
const SPAWN_EXTRA_CLEARANCE: f32 = 0.25;
const PARKING_HOLD_SPEED: f32 = 0.25;
const RESTORE_EXTRA_CLEARANCE: f32 = 1.0;
const HANDBRAKE_BRAKING_MULTIPLIER: f32 = 1.5;
const HANDBRAKE_FORCE_LIMIT_MULTIPLIER: f32 = 1.5;
const HANDBRAKE_REAR_LATERAL_GRIP: f32 = 0.25;
const VEHICLE_MODEL: &str = "3D/vehicles/kei_truck_generic1.glb";
const MODEL_WHEELBASE: f32 = 5.315_353;
const MODEL_TRACK: f32 = 4.0;
// The authored wheel node's effective radius is approximately 0.9513 m.
const WHEEL_MODEL_RADIUS: f32 = 0.9513;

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

/// Hold the handbrake with Space or the controller's south face button.
fn handbrake_input(keys: &ButtonInput<KeyCode>, gamepad_pressed: bool) -> bool {
    keys.pressed(KeyCode::Space) || gamepad_pressed
}

/// Give a restored driven vehicle room to clear the ground before physics resumes.
fn restored_vehicle_position(position: Vec3, is_driving: bool) -> Vec3 {
    if is_driving {
        position + Vec3::Y * RESTORE_EXTRA_CLEARANCE
    } else {
        position
    }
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

#[derive(Clone, Debug, PartialEq)]
struct SavedVehicleInstance {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    position: Vec3,
    rotation: Quat,
    linear_velocity: Vec3,
    angular_velocity: Vec3,
    is_driving: bool,
    fuel_tank: Option<Value>,
}

#[derive(Resource, Default)]
struct PendingVehicleRestore {
    kei_truck: Option<SavedVehicle>,
    instances: Vec<SavedVehicleInstance>,
}

#[derive(Resource, Default)]
pub(crate) struct NextVehicleInstanceId(pub(crate) u64);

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
    rest_height: f32,
    suspension_travel: f32,
    collider_width: f32,
    collider_height: f32,
    collider_length: f32,
    angular_damping: f32,
    linear_damping: f32,
    fuel_type: Option<String>,
    fuel_usage_l_per_100km: Option<f32>,
    model: Option<VehicleModelDefinition>,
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
            rest_height: REST_HEIGHT,
            suspension_travel: SUSPENSION_TRAVEL,
            collider_width: 1.85,
            collider_height: 0.65,
            collider_length: 3.7,
            angular_damping: 0.8,
            linear_damping: 0.03,
            fuel_type: None,
            fuel_usage_l_per_100km: None,
            model: None,
        }
    }
}

impl VehicleConfig {
    pub(crate) fn from_definition(definition: &VehicleDefinition) -> Result<Self, String> {
        let runtime = definition
            .runtime
            .as_ref()
            .ok_or_else(|| format!("vehicle '{}' has no runtime definition", definition.id))?;
        if runtime.vehicle_type != "wheeled" {
            return Err(format!(
                "vehicle '{}' uses unsupported runtime type '{}'",
                definition.id, runtime.vehicle_type
            ));
        }
        if runtime.model.asset.trim().is_empty() {
            return Err(format!(
                "vehicle '{}' has no runtime model asset",
                definition.id
            ));
        }
        if runtime
            .model
            .wheel_nodes
            .iter()
            .any(|name| name.trim().is_empty())
        {
            return Err(format!(
                "vehicle '{}' has an empty wheel node name",
                definition.id
            ));
        }
        if runtime.chassis.mass_kg.is_none()
            && definition
                .mass
                .as_ref()
                .and_then(|mass| mass.curb_kg)
                .is_some_and(|mass| mass <= 0.0)
        {
            return Err(format!(
                "vehicle '{}' must have a positive curb mass",
                definition.id
            ));
        }

        let mut config = Self::default();
        config.wheelbase = runtime.model.wheelbase_m;
        config.track = runtime.model.track_m;
        config.wheel_radius = runtime.model.wheel_radius_m;
        config.acceleration = runtime.handling.acceleration_m_s2;
        config.braking = runtime.handling.braking_m_s2;
        config.reverse_speed = runtime.handling.reverse_speed_m_s;
        config.top_speed = runtime.handling.top_speed_m_s;
        config.steering_degrees = runtime.handling.steering_angle_degrees;
        config.steering_rate = runtime.handling.steering_rate_degrees_s;
        config.steering_center_rate = runtime.handling.steering_center_rate_degrees_s;
        config.steering_center_speed = runtime.handling.steering_center_speed_m_s;
        config.spring_frequency = runtime.suspension.spring_frequency_hz;
        config.spring_damping = runtime.suspension.damping_ratio;
        config.mass = runtime
            .chassis
            .mass_kg
            .or_else(|| definition.mass.as_ref().and_then(|mass| mass.curb_kg))
            .unwrap_or(config.mass);
        config.tyre_grip = runtime.handling.tyre_grip;
        config.wheel_spin_mass_fraction = runtime.handling.wheel_spin_mass_fraction;
        config.wheel_spin_decay = runtime.handling.wheel_spin_decay_s;
        config.rest_height = runtime.suspension.rest_height_m;
        config.suspension_travel = runtime.suspension.travel_m;
        config.collider_width = runtime.chassis.collider_width_m;
        config.collider_height = runtime.chassis.collider_height_m;
        config.collider_length = runtime.chassis.collider_length_m;
        config.angular_damping = runtime.chassis.angular_damping;
        config.linear_damping = runtime.chassis.linear_damping;
        config.fuel_type.clone_from(&definition.fuel_type);
        config.fuel_usage_l_per_100km = definition.fuel_usage_l_per_100km;
        config.model = Some(runtime.model.clone());
        Ok(config)
    }

    pub(crate) fn steering_limit_radians(&self) -> f32 {
        self.steering_degrees.to_radians()
    }

    pub(crate) fn acceleration_mps2(&self) -> f32 {
        self.acceleration
    }

    pub(crate) fn wheelbase_m(&self) -> f32 {
        self.wheelbase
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
        field!(rest_height, 0.1, 5.0);
        field!(suspension_travel, 0.05, 2.0);
        config.collider_width = config.track + 0.25;
        config.collider_length = config.wheelbase + 1.0;
        config
    }
}

#[derive(Component)]
pub struct Vehicle;

/// Identity, definition and persistent player ownership for a catalog vehicle.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(crate) struct VehicleInstance {
    pub(crate) instance_id: u64,
    pub(crate) definition_id: String,
    pub(crate) owner_player_id: u64,
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub(crate) struct NetworkVehicleDriver {
    pub(crate) player_id: u64,
}

#[derive(Component)]
pub(crate) struct VehiclePlayerOccupancy {
    pub(crate) vehicle_id: u64,
}

#[derive(Component, Clone)]
pub(crate) struct ReplicatedVehicle {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    driver_player_id: Option<u64>,
    target: Transform,
    linear_velocity: Vec3,
    angular_velocity: Vec3,
    steering: f32,
    wheel_lengths: [f32; 4],
    wheel_spin: [f32; 4],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct VehicleNetworkState {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    driver_player_id: Option<u64>,
    #[serde(default)]
    traffic: bool,
    #[serde(default)]
    fuel_tank: Option<Value>,
    position: [f32; 3],
    rotation: [f32; 4],
    linear_velocity: [f32; 3],
    angular_velocity: [f32; 3],
    steering: f32,
    wheel_lengths: [f32; 4],
    wheel_spin: [f32; 4],
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct VehicleInteractionRequest {
    instance_id: u64,
    enter: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct VehicleDespawn {
    instance_id: u64,
}

#[derive(Resource, Default)]
pub(crate) struct PendingVehicleNetworkStates {
    states: BTreeMap<u64, VehicleNetworkState>,
    warned_missing: BTreeSet<String>,
}

#[derive(Default)]
struct VehicleNetworkStateLog(Option<String>);

#[derive(Default)]
pub(crate) struct VehicleNetworkBroadcast {
    elapsed_seconds: f32,
    last_error: Option<String>,
}

#[derive(Default)]
struct VehicleStateSendTimer(f32);

type ClientVehicleStateQueryData<'w> = (
    Entity,
    &'w Transform,
    &'w VehicleInstance,
    &'w LinearVelocity,
    &'w AngularVelocity,
    &'w VehicleState,
);

type ClientVehicleInteractionQueryData<'w> = (
    Entity,
    &'w Transform,
    &'w VehicleInstance,
    Option<&'w NetworkVehicleDriver>,
    Option<&'w ReplicatedVehicle>,
);

#[derive(Component)]
pub(crate) struct KeiTruck;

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
            wheel_lengths: [config.rest_height - config.wheel_radius; 4],
            wheel_spin: [0.0; 4],
            wheel_slip: [0.0; 4],
            grip: [1.0; 4],
            contacts: [None; 4],
            steering: 0.0,
        }
    }
}

fn save_kei_truck_state(world: &World) -> Result<Value, String> {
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

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let kei_truck = save_kei_truck_state(world)?;
    let mut instances = Vec::new();
    for entity in world.iter_entities() {
        let Some(instance) = entity.get::<VehicleInstance>() else {
            continue;
        };
        if entity.get::<crate::traffic::TrafficVehicle>().is_some() {
            continue;
        }
        let transform = entity
            .get::<Transform>()
            .ok_or_else(|| format!("vehicle instance {} has no transform", instance.instance_id))?;
        let linear = entity.get::<LinearVelocity>().ok_or_else(|| {
            format!(
                "vehicle instance {} has no linear velocity",
                instance.instance_id
            )
        })?;
        let angular = entity.get::<AngularVelocity>().ok_or_else(|| {
            format!(
                "vehicle instance {} has no angular velocity",
                instance.instance_id
            )
        })?;
        let driving = world
            .get_resource::<Driving>()
            .ok_or_else(|| "vehicle driving state is not initialized".to_string())?;
        instances.push(serde_json::json!({
            "instance_id": instance.instance_id,
            "definition_id": instance.definition_id,
            "owner_player_id": instance.owner_player_id,
            "position": transform.translation.to_array(),
            "rotation": transform.rotation.to_array(),
            "linear_velocity": linear.0.to_array(),
            "angular_velocity": angular.0.to_array(),
            "driving": driving.vehicle == Some(entity.id()),
            "fuel_tank": entity.get::<crate::liquids::LiquidContainer>().map(|tank| tank.to_value()),
        }));
    }
    instances.sort_by_key(|instance| {
        instance
            .get("instance_id")
            .and_then(Value::as_u64)
            .unwrap_or_default()
    });
    Ok(serde_json::json!({
        "version": 2,
        "kei_truck": kei_truck,
        "vehicles": instances,
    }))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    if let Some(instances) = state.get("vehicles").and_then(Value::as_array) {
        let kei_truck = state
            .get("kei_truck")
            .ok_or_else(|| "saved vehicle data has no legacy vehicle state".to_string())?;
        world.init_resource::<PendingVehicleRestore>();
        let mut parsed = Vec::with_capacity(instances.len());
        let mut instance_ids = BTreeSet::new();
        for value in instances {
            let instance_id = value
                .get("instance_id")
                .and_then(Value::as_u64)
                .filter(|id| *id > 0)
                .ok_or_else(|| "saved vehicle instance id is invalid".to_string())?;
            if !instance_ids.insert(instance_id) {
                return Err(format!(
                    "saved vehicle instance id {instance_id} is duplicated"
                ));
            }
            let definition_id = value
                .get("definition_id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| "saved vehicle definition id is invalid".to_string())?
                .to_string();
            let owner_player_id = value
                .get("owner_player_id")
                .and_then(Value::as_u64)
                .filter(|id| *id > 0)
                .ok_or_else(|| "saved vehicle owner id is invalid".to_string())?;
            let saved = parse_saved_vehicle(value)?;
            parsed.push(SavedVehicleInstance {
                instance_id,
                definition_id,
                owner_player_id,
                position: saved.position,
                rotation: saved.rotation,
                linear_velocity: saved.linear_velocity,
                angular_velocity: saved.angular_velocity,
                is_driving: saved.is_driving,
                fuel_tank: value
                    .get("fuel_tank")
                    .filter(|tank| !tank.is_null())
                    .cloned(),
            });
        }
        load_legacy_kei_truck_state(world, kei_truck)?;
        clear_existing_vehicle_instances(world);
        let Some(mut pending) = world.get_resource_mut::<PendingVehicleRestore>() else {
            return Err("vehicle restore queue is not initialized".to_string());
        };
        pending.instances = parsed;
        return Ok(());
    }
    if state.get("spawned").and_then(Value::as_bool) != Some(false) {
        parse_saved_vehicle(state)?;
    }
    world.init_resource::<PendingVehicleRestore>();
    clear_existing_vehicle_instances(world);
    if let Some(mut pending) = world.get_resource_mut::<PendingVehicleRestore>() {
        pending.instances.clear();
    }
    load_legacy_kei_truck_state(world, state)
}

fn clear_existing_vehicle_instances(world: &mut World) {
    let entities = world
        .iter_entities()
        .filter_map(|entity| entity.get::<VehicleInstance>().map(|_| entity.id()))
        .collect::<Vec<_>>();
    if entities.is_empty() {
        return;
    }
    let was_driving = world
        .get_resource::<Driving>()
        .and_then(|driving| driving.vehicle)
        .is_some_and(|active| entities.contains(&active));
    for entity in entities {
        world.despawn(entity);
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
}

fn load_legacy_kei_truck_state(world: &mut World, state: &Value) -> Result<(), String> {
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
            pending.kei_truck = None;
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
        pending.kei_truck = Some(saved);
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
    transform.translation = restored_vehicle_position(saved.position, saved.is_driving);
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
            .init_resource::<NextVehicleInstanceId>()
            .init_resource::<Messages<VehicleSpawnRequested>>()
            .insert_resource(VehicleConfig::load())
            .add_systems(
                FixedPostUpdate,
                drive_vehicles
                    .after(PhysicsSystems::Prepare)
                    .before(PhysicsSystems::StepSimulation),
            )
            .add_systems(
                FixedPostUpdate,
                hold_stationary_vehicle.after(PhysicsSystems::StepSimulation),
            )
            .add_systems(
                Update,
                (
                    spawn_vehicle,
                    spawn_defined_vehicles,
                    sync_vehicle_physics,
                    send_client_vehicle_interaction,
                    send_client_vehicle_state,
                    animate_wheels,
                    release_disconnected_vehicle_drivers,
                    interpolate_replicated_vehicles,
                ),
            )
            .init_resource::<PendingVehicleNetworkStates>();
        app.add_systems(EguiPrimaryContextPass, (vehicle_hint, vehicle_hud));
    }
}

/// Send owner-simulated vehicle states to the host.
#[allow(clippy::too_many_arguments)]
fn send_client_vehicle_state(
    time: Res<Time>,
    session: Res<crate::multiplayer::MultiplayerSession>,
    driving: Res<Driving>,
    vehicles: Query<ClientVehicleStateQueryData<'_>, With<Vehicle>>,
    mut error_log: Local<VehicleNetworkStateLog>,
    mut send_timer: Local<VehicleStateSendTimer>,
) {
    if !session.is_client() {
        send_timer.0 = 0.0;
        error_log.0 = None;
        return;
    }

    let Some(vehicle) = driving.vehicle else {
        send_timer.0 = 0.0;
        return;
    };
    send_timer.0 += time.delta_secs().max(0.0);
    if send_timer.0 < crate::multiplayer::PLAYER_STATE_SYNC_INTERVAL_SECONDS {
        return;
    }
    send_timer.0 = 0.0;
    let Ok((_, transform, instance, velocity, angular_velocity, state)) = vehicles.get(vehicle)
    else {
        return;
    };
    let state = VehicleNetworkState {
        instance_id: instance.instance_id,
        definition_id: instance.definition_id.clone(),
        owner_player_id: instance.owner_player_id,
        driver_player_id: Some(session.local_player_id()),
        traffic: false,
        fuel_tank: None,
        position: transform.translation.to_array(),
        rotation: transform.rotation.to_array(),
        linear_velocity: velocity.0.to_array(),
        angular_velocity: angular_velocity.0.to_array(),
        steering: state.steering,
        wheel_lengths: state.wheel_lengths,
        wheel_spin: state.wheel_spin,
    };
    if !valid_vehicle_network_state(&state) {
        crate::logging::warning("multiplayer", "Skipping an invalid local vehicle state.");
        return;
    }
    if let Err(error) = session.send_to_host("vehicle.state", &state) {
        if error_log.0.as_deref() != Some(&error) {
            crate::logging::warning(
                "multiplayer",
                &format!("Could not send vehicle state: {error}"),
            );
            error_log.0 = Some(error);
        }
    } else {
        error_log.0 = None;
    }
}

/// Send joined-client vehicle entry and exit requests from the regular input update.
#[allow(clippy::too_many_arguments)]
fn send_client_vehicle_interaction(
    keys: Res<ButtonInput<KeyCode>>,
    input: VehicleInteractionInput,
    session: Res<crate::multiplayer::MultiplayerSession>,
    driving: Res<Driving>,
    players: Query<&Transform, (With<Player>, Without<Vehicle>)>,
    vehicles: Query<ClientVehicleInteractionQueryData<'_>, With<Vehicle>>,
    excavators: Query<(), With<crate::excavator::Excavator>>,
    mut error_log: Local<Option<String>>,
) {
    if !session.is_client() {
        *error_log = None;
        return;
    }
    if input.editor.open
        || input.radial.open
        || input.keyboard_blocked.0
        || input
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
    {
        return;
    }

    let gamepad_interact = button_just_pressed(&input.gamepads, GamepadButton::West);
    let interaction_pressed = match driving.vehicle {
        Some(entity) if excavators.get(entity).is_ok() => {
            keys.just_pressed(KeyCode::KeyF) || gamepad_interact
        }
        _ => keys.just_pressed(KeyCode::KeyE) || gamepad_interact,
    };
    if !interaction_pressed {
        return;
    }

    let request = if let Some(entity) = driving.vehicle {
        vehicles
            .get(entity)
            .ok()
            .map(|(_, _, instance, _, _)| VehicleInteractionRequest {
                instance_id: instance.instance_id,
                enter: false,
            })
    } else {
        players.single().ok().and_then(|player| {
            vehicles
                .iter()
                .filter(|(_, transform, _, network_driver, replica)| {
                    vehicle_is_available_to_client(
                        *network_driver,
                        replica.and_then(|replica| replica.driver_player_id),
                    ) && transform.translation.distance(player.translation) <= ENTRY_DISTANCE
                })
                .min_by(|a, b| {
                    a.1.translation
                        .distance_squared(player.translation)
                        .total_cmp(&b.1.translation.distance_squared(player.translation))
                })
                .map(|(_, _, instance, _, _)| VehicleInteractionRequest {
                    instance_id: instance.instance_id,
                    enter: true,
                })
        })
    };
    let Some(request) = request else {
        return;
    };
    if let Err(error) = session.send_to_host("vehicle.interact.request", &request) {
        if error_log.as_deref() != Some(&error) {
            crate::logging::warning(
                "multiplayer",
                &format!("Could not send vehicle interaction: {error}"),
            );
            *error_log = Some(error);
        }
    } else {
        *error_log = None;
    }
}

/// Accept only host-authorized requests and buffer host vehicle snapshots.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn handle_vehicle_network_messages(
    mut incoming: MessageReader<crate::multiplayer::MultiplayerMessage>,
    session: Res<crate::multiplayer::MultiplayerSession>,
    driving: Res<Driving>,
    mut commands: Commands,
    mut pending: ResMut<PendingVehicleNetworkStates>,
    mut avatars: Query<
        (Entity, &mut Transform, Option<&VehiclePlayerOccupancy>),
        (With<crate::multiplayer::NetworkAvatar>, Without<Vehicle>),
    >,
    mut vehicles: Query<
        (
            Entity,
            &mut Transform,
            &mut LinearVelocity,
            &mut AngularVelocity,
            &VehicleConfigComponent,
            &VehicleInstance,
            &mut VehicleState,
            Option<&mut NetworkVehicleDriver>,
        ),
        (With<Vehicle>, Without<crate::multiplayer::NetworkAvatar>),
    >,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    spatial: SpatialQuery,
    terrain_colliders: Query<Entity, Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    traffic_replicas: Query<(Entity, &VehicleInstance), With<crate::traffic::TrafficVehicle>>,
    traffic_vehicles: Query<(), With<crate::traffic::TrafficVehicle>>,
) {
    for message in incoming.read() {
        if session.is_client() && message.topic == "vehicle.despawn" && message.is_from_host() {
            match message.decode::<VehicleDespawn>() {
                Ok(despawn) if despawn.instance_id > 0 => {
                    pending.states.remove(&despawn.instance_id);
                    if let Some((entity, _)) = traffic_replicas
                        .iter()
                        .find(|(_, instance)| instance.instance_id == despawn.instance_id)
                    {
                        commands.entity(entity).despawn();
                    }
                }
                Ok(_) => crate::logging::warning(
                    "multiplayer",
                    "Ignoring an invalid traffic vehicle removal.",
                ),
                Err(error) => crate::logging::warning(
                    "multiplayer",
                    &format!("Ignoring invalid traffic vehicle removal: {error}"),
                ),
            }
            continue;
        }
        if session.is_client() && message.topic == "vehicle.state" && message.is_from_host() {
            match message.decode::<VehicleNetworkState>() {
                Ok(state) if valid_vehicle_network_state(&state) => {
                    pending.states.insert(state.instance_id, state);
                }
                Ok(_) => crate::logging::warning(
                    "multiplayer",
                    "Ignoring an invalid host vehicle state.",
                ),
                Err(error) => crate::logging::warning(
                    "multiplayer",
                    &format!("Ignoring invalid host vehicle state: {error}"),
                ),
            }
            continue;
        }

        if !session.is_host()
            || message.is_from_host()
            || session.player(message.from_player_id).is_none()
        {
            continue;
        }

        match message.topic.as_str() {
            "vehicle.state" => {
                let state = match message.decode::<VehicleNetworkState>() {
                    Ok(state) if valid_vehicle_network_state(&state) => state,
                    Ok(_) => {
                        crate::logging::warning(
                            "multiplayer",
                            "Ignoring invalid client vehicle state.",
                        );
                        continue;
                    }
                    Err(error) => {
                        crate::logging::warning(
                            "multiplayer",
                            &format!("Ignoring invalid client vehicle state: {error}"),
                        );
                        continue;
                    }
                };
                if state.driver_player_id != Some(message.from_player_id) {
                    continue;
                }
                let Some((
                    _,
                    mut transform,
                    mut velocity,
                    mut angular_velocity,
                    _,
                    _,
                    mut vehicle_state,
                    Some(_),
                )) = vehicles
                    .iter_mut()
                    .find(|(_, _, _, _, _, instance, _, _)| {
                        instance.instance_id == state.instance_id
                    })
                    .filter(|(_, _, _, _, _, instance, _, driver)| {
                        authorized_vehicle_state(
                            &state,
                            message.from_player_id,
                            instance,
                            driver.as_ref().map(|driver| driver.player_id),
                        )
                    })
                else {
                    continue;
                };
                transform.translation = Vec3::from_array(state.position);
                transform.rotation = Quat::from_array(state.rotation).normalize();
                velocity.0 = Vec3::from_array(state.linear_velocity);
                angular_velocity.0 = Vec3::from_array(state.angular_velocity);
                vehicle_state.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
                vehicle_state.speed = velocity.0.dot(transform.rotation * Vec3::NEG_Z);
                vehicle_state.steering = state.steering;
                vehicle_state.wheel_lengths = state.wheel_lengths;
                vehicle_state.wheel_spin = state.wheel_spin;
                vehicle_state.contacts = [None; 4];
                vehicle_state.wheel_slip = [0.0; 4];
                vehicle_state.grip = [1.0; 4];
            }
            "vehicle.interact.request" => {
                let request = match message.decode::<VehicleInteractionRequest>() {
                    Ok(request) => request,
                    Err(error) => {
                        crate::logging::warning(
                            "multiplayer",
                            &format!("Ignoring invalid vehicle interaction request: {error}"),
                        );
                        continue;
                    }
                };
                let Some(avatar_entity) = session.avatar_entity(message.from_player_id) else {
                    continue;
                };
                let Ok((_, mut avatar_transform, occupancy)) = avatars.get_mut(avatar_entity)
                else {
                    continue;
                };

                if request.enter {
                    if occupancy.is_some() {
                        continue;
                    }
                    let Some((vehicle_entity, vehicle_transform, _, _, _, _, _, network_driver)) =
                        vehicles.iter_mut().find(|(_, _, _, _, _, instance, _, _)| {
                            instance.instance_id == request.instance_id
                        })
                    else {
                        continue;
                    };
                    if network_driver.is_some()
                        || traffic_vehicles.get(vehicle_entity).is_ok()
                        || driving.vehicle == Some(vehicle_entity)
                        || vehicle_transform
                            .translation
                            .distance(avatar_transform.translation)
                            > ENTRY_DISTANCE
                    {
                        continue;
                    }
                    commands
                        .entity(vehicle_entity)
                        .insert(NetworkVehicleDriver {
                            player_id: message.from_player_id,
                        });
                    commands
                        .entity(avatar_entity)
                        .insert(VehiclePlayerOccupancy {
                            vehicle_id: request.instance_id,
                        });
                    commands.entity(avatar_entity).insert(Visibility::Hidden);
                } else {
                    let Some((vehicle_entity, vehicle_transform, velocity, _, config, _, _, _)) =
                        vehicles
                            .iter_mut()
                            .find(|(_, _, _, _, _, instance, _, driver)| {
                                instance.instance_id == request.instance_id
                                    && driver.as_ref().is_some_and(|driver| {
                                        driver.player_id == message.from_player_id
                                    })
                            })
                    else {
                        continue;
                    };
                    if velocity.0.length() > 1.0 {
                        continue;
                    }
                    let side =
                        Quat::from_rotation_y(vehicle_transform.rotation.to_euler(EulerRot::YXZ).0)
                            * Vec3::X
                            * (config.0.track * 0.5 + 1.0);
                    let world_mode = world_settings
                        .as_ref()
                        .is_some_and(|settings| settings.enabled);
                    let filter = SpatialQueryFilter::from_excluded_entities([avatar_entity]);
                    let exit_position = [
                        vehicle_transform.translation + side,
                        vehicle_transform.translation - side,
                    ]
                    .into_iter()
                    .find_map(|candidate| {
                        ground_at(candidate, &terrain, &heights, world_mode, chunks.as_deref())
                            .and_then(|ground| {
                                let position =
                                    Vec3::new(candidate.x, ground + STAND_OFFSET, candidate.z);
                                let blocked = spatial.shape_intersections(
                                    &Collider::capsule(BODY_RADIUS, BODY_LENGTH),
                                    position,
                                    Quat::IDENTITY,
                                    &filter,
                                );
                                blocked
                                    .iter()
                                    .all(|entity| terrain_colliders.get(*entity).is_ok())
                                    .then_some(position)
                            })
                    });
                    let Some(exit_position) = exit_position else {
                        continue;
                    };
                    avatar_transform.translation = exit_position;
                    commands
                        .entity(vehicle_entity)
                        .remove::<NetworkVehicleDriver>();
                    commands
                        .entity(avatar_entity)
                        .remove::<VehiclePlayerOccupancy>();
                    commands.entity(avatar_entity).insert(Visibility::Visible);
                }
            }
            _ => {}
        }
    }
}

/// Publish each catalog vehicle's current host view and validated driver.
type NetworkStateVehicleQueryData<'w> = (
    Entity,
    &'w Transform,
    &'w LinearVelocity,
    &'w AngularVelocity,
    &'w VehicleInstance,
    &'w VehicleState,
    Option<&'w NetworkVehicleDriver>,
    Option<&'w crate::traffic::TrafficVehicle>,
    Option<&'w crate::liquids::LiquidContainer>,
);

pub(crate) fn publish_vehicle_network_states(
    time: Res<Time>,
    session: Res<crate::multiplayer::MultiplayerSession>,
    driving: Res<Driving>,
    vehicles: Query<NetworkStateVehicleQueryData<'_>, With<Vehicle>>,
    mut broadcast: Local<VehicleNetworkBroadcast>,
) {
    if !session.is_host() {
        broadcast.elapsed_seconds = 0.0;
        broadcast.last_error = None;
        return;
    }
    broadcast.elapsed_seconds += time.delta_secs().max(0.0);
    if broadcast.elapsed_seconds < 0.1 {
        return;
    }
    broadcast.elapsed_seconds = 0.0;

    for (
        entity,
        transform,
        velocity,
        angular_velocity,
        instance,
        state,
        network_driver,
        traffic,
        tank,
    ) in &vehicles
    {
        let state = VehicleNetworkState {
            instance_id: instance.instance_id,
            definition_id: instance.definition_id.clone(),
            owner_player_id: instance.owner_player_id,
            driver_player_id: network_driver
                .map(|driver| driver.player_id)
                .or_else(|| (driving.vehicle == Some(entity)).then_some(1)),
            traffic: traffic.is_some(),
            fuel_tank: tank.map(crate::liquids::LiquidContainer::to_value),
            position: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            linear_velocity: velocity.0.to_array(),
            angular_velocity: angular_velocity.0.to_array(),
            steering: state.steering,
            wheel_lengths: state.wheel_lengths,
            wheel_spin: state.wheel_spin,
        };
        if !valid_vehicle_network_state(&state) {
            continue;
        }
        if let Err(error) = session.broadcast_gameplay("vehicle.state", &state) {
            if broadcast.last_error.as_deref() != Some(&error) {
                crate::logging::warning(
                    "multiplayer",
                    &format!("Could not broadcast vehicle state: {error}"),
                );
                broadcast.last_error = Some(error);
            }
            break;
        }
        broadcast.last_error = None;
    }
}

/// Create and update client-side vehicle replicas from the host's snapshots.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn apply_remote_vehicle_states(
    mut commands: Commands,
    session: Res<crate::multiplayer::MultiplayerSession>,
    asset_server: Res<AssetServer>,
    catalog: Option<Res<VehicleCatalog>>,
    mut pending: ResMut<PendingVehicleNetworkStates>,
    mut driving: ResMut<Driving>,
    players: Query<Entity, With<Player>>,
    mut vehicles: Query<
        (
            Entity,
            &mut ReplicatedVehicle,
            &mut Transform,
            &mut VehicleState,
            Option<&mut crate::liquids::LiquidContainer>,
        ),
        With<Vehicle>,
    >,
    mut remote_avatars: Query<(&crate::multiplayer::NetworkAvatar, &mut Visibility)>,
) {
    if !session.is_client() {
        return;
    }

    let mut local_vehicle = None;
    let mut occupied_players = BTreeSet::new();
    let states = pending.states.values().cloned().collect::<Vec<_>>();
    for state in &states {
        if let Some(driver_id) = state.driver_player_id {
            occupied_players.insert(driver_id);
        }
        if state.driver_player_id == Some(session.local_player_id()) {
            local_vehicle = vehicles
                .iter()
                .find(|(_, replica, _, _, _)| replica.instance_id == state.instance_id)
                .map(|(entity, _, _, _, _)| entity);
        }
        if let Some((entity, mut replica, _, _, tank)) = vehicles
            .iter_mut()
            .find(|(_, replica, _, _, _)| replica.instance_id == state.instance_id)
        {
            replica.definition_id.clone_from(&state.definition_id);
            replica.owner_player_id = state.owner_player_id;
            replica.driver_player_id = state.driver_player_id;
            replica.target = state_transform(state);
            replica.linear_velocity = Vec3::from_array(state.linear_velocity);
            replica.angular_velocity = Vec3::from_array(state.angular_velocity);
            replica.steering = state.steering;
            replica.wheel_lengths = state.wheel_lengths;
            replica.wheel_spin = state.wheel_spin;
            if let Some(definition) = catalog.as_deref().and_then(|catalog| {
                catalog
                    .vehicles
                    .iter()
                    .find(|definition| definition.id == state.definition_id)
            }) {
                match vehicle_fuel_tank(
                    definition.fuel_capacity_liters,
                    definition.fuel_type.as_deref(),
                    state.fuel_tank.as_ref(),
                ) {
                    Ok(Some(updated)) => match tank {
                        Some(mut current) if *current != updated => *current = updated,
                        None => {
                            commands.entity(entity).insert(updated);
                        }
                        _ => {}
                    },
                    Ok(None) => {}
                    Err(error) => crate::logging::warning(
                        "vehicle",
                        &format!("Invalid replicated fuel tank: {error}"),
                    ),
                }
            }
        } else if let Some(catalog) = catalog.as_deref() {
            let Some(definition) = catalog
                .vehicles
                .iter()
                .find(|definition| definition.id == state.definition_id)
            else {
                if pending.warned_missing.insert(state.definition_id.clone()) {
                    crate::logging::warning(
                        "multiplayer",
                        &format!(
                            "Ignoring host vehicle '{}' because this client lacks its definition",
                            state.definition_id
                        ),
                    );
                }
                continue;
            };
            pending.warned_missing.remove(&state.definition_id);
            let config = match VehicleConfig::from_definition(definition) {
                Ok(config) => config,
                Err(error) => {
                    crate::logging::warning(
                        "multiplayer",
                        &format!("Could not create replicated vehicle: {error}"),
                    );
                    continue;
                }
            };
            let Some(model) = config.model.as_ref() else {
                continue;
            };
            let transform = state_transform(state);
            let mut vehicle_state = VehicleState::new(&config);
            vehicle_state.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
            vehicle_state.speed =
                Vec3::from_array(state.linear_velocity).dot(transform.rotation * Vec3::NEG_Z);
            vehicle_state.steering = state.steering;
            vehicle_state.wheel_lengths = state.wheel_lengths;
            vehicle_state.wheel_spin = state.wheel_spin;
            let entity = commands
                .spawn((
                    VehicleInstance {
                        instance_id: state.instance_id,
                        definition_id: state.definition_id.clone(),
                        owner_player_id: state.owner_player_id,
                    },
                    ReplicatedVehicle {
                        instance_id: state.instance_id,
                        definition_id: state.definition_id.clone(),
                        owner_player_id: state.owner_player_id,
                        driver_player_id: state.driver_player_id,
                        target: transform,
                        linear_velocity: Vec3::from_array(state.linear_velocity),
                        angular_velocity: Vec3::from_array(state.angular_velocity),
                        steering: state.steering,
                        wheel_lengths: state.wheel_lengths,
                        wheel_spin: state.wheel_spin,
                    },
                    Vehicle,
                    VehicleConfigComponent(config.clone()),
                    vehicle_state,
                    RigidBody::Kinematic,
                    Collider::cuboid(
                        config.collider_width,
                        config.collider_height,
                        config.collider_length,
                    ),
                    ColliderDensity(
                        config.mass
                            / (config.collider_width
                                * config.collider_height
                                * config.collider_length),
                    ),
                    AngularDamping(config.angular_damping),
                    LinearDamping(config.linear_damping),
                    LinearVelocity(Vec3::from_array(state.linear_velocity)),
                    AngularVelocity(Vec3::from_array(state.angular_velocity)),
                    transform,
                    Visibility::default(),
                ))
                .id();
            match vehicle_fuel_tank(
                definition.fuel_capacity_liters,
                definition.fuel_type.as_deref(),
                state.fuel_tank.as_ref(),
            ) {
                Ok(Some(tank)) => {
                    commands.entity(entity).insert(tank);
                }
                Ok(None) => {}
                Err(error) => crate::logging::warning(
                    "vehicle",
                    &format!("Invalid replicated fuel tank: {error}"),
                ),
            }
            let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(model.asset.clone()));
            commands.entity(entity).with_children(|parent| {
                let mut visual = parent.spawn((
                    WorldAssetRoot(scene),
                    defined_vehicle_model_transform(&config),
                ));
                visual.observe(bind_vehicle_wheels);
                if state.traffic {
                    visual.insert(TrafficBodyColor(crate::traffic::traffic_body_color(
                        state.instance_id,
                    )));
                    visual.observe(color_traffic_body);
                }
            });
            if state.traffic {
                commands
                    .entity(entity)
                    .insert(crate::traffic::TrafficVehicle);
            }
        }
    }

    driving.vehicle = local_vehicle;
    if let Ok(player) = players.single() {
        if local_vehicle.is_some() {
            commands.entity(player).insert(ColliderDisabled);
        } else {
            commands.entity(player).remove::<ColliderDisabled>();
        }
    }
    for (avatar, mut visibility) in &mut remote_avatars {
        *visibility = if occupied_players.contains(&avatar.player_id) {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
    }
}

fn vehicle_fuel_tank(
    capacity: Option<f32>,
    fuel_type: Option<&str>,
    saved: Option<&Value>,
) -> Result<Option<crate::liquids::LiquidContainer>, String> {
    match (capacity, saved) {
        (Some(capacity), Some(value)) => {
            crate::liquids::LiquidContainer::from_value(value, capacity).map(Some)
        }
        (Some(capacity), None) => {
            let Some(fuel_type) = fuel_type else {
                return crate::liquids::LiquidContainer::new(capacity).map(Some);
            };
            let mut contents = serde_json::Map::new();
            contents.insert(fuel_type.to_string(), Value::from(capacity));
            let mut tank_state = serde_json::Map::new();
            tank_state.insert("contents_liters".to_string(), Value::Object(contents));
            crate::liquids::LiquidContainer::from_value(&Value::Object(tank_state), capacity)
                .map(Some)
        }
        (None, None) => Ok(None),
        (None, Some(_)) => Err("the vehicle has no configured tank capacity".to_string()),
    }
}

const LOW_FUEL_POWER_RESERVE_PERCENT: f32 = 2.0;

/// Fade propulsion linearly from full power at the reserve to zero when empty.
fn vehicle_fuel_power_fraction(
    tank: Option<&crate::liquids::LiquidContainer>,
    fuel_type: Option<&str>,
) -> f32 {
    let Some(tank) = tank else {
        return 1.0;
    };
    let Some(fuel_type) = fuel_type else {
        return 0.0;
    };
    let fuel_percent = tank.amount_liters(fuel_type) / tank.capacity_liters() * 100.0;
    (fuel_percent / LOW_FUEL_POWER_RESERVE_PERCENT).clamp(0.0, 1.0)
}

/// Convert the configured litres-per-100-kilometres rate into fuel for this distance.
fn consume_vehicle_fuel(
    tank: Option<&mut crate::liquids::LiquidContainer>,
    fuel_type: Option<&str>,
    usage_l_per_100km: Option<f32>,
    distance_m: f32,
) {
    if !distance_m.is_finite() || distance_m <= 0.0 {
        return;
    }
    let Some(tank) = tank else {
        return;
    };
    let Some(fuel_type) = fuel_type else {
        return;
    };
    let Some(usage) = usage_l_per_100km.filter(|usage| usage.is_finite() && *usage > 0.0) else {
        return;
    };
    let liters = usage * distance_m / 100_000.0;
    if !liters.is_finite() || liters <= 0.0 {
        return;
    }
    let consumed = liters.min(tank.amount_liters(fuel_type));
    if consumed > 0.0 {
        if let Err(error) = tank.remove_liquid(fuel_type, consumed) {
            crate::logging::warning(
                "vehicle",
                &format!("Could not consume vehicle fuel: {error}"),
            );
        }
    }
}

/// Release a remote vehicle if its driver disconnected or hosting stopped.
fn release_disconnected_vehicle_drivers(
    mut commands: Commands,
    session: Res<crate::multiplayer::MultiplayerSession>,
    drivers: Query<(Entity, &NetworkVehicleDriver)>,
) {
    if session.is_host() {
        for (entity, driver) in &drivers {
            if session.player(driver.player_id).is_none() {
                commands.entity(entity).remove::<NetworkVehicleDriver>();
            }
        }
    } else {
        for (entity, _) in &drivers {
            commands.entity(entity).remove::<NetworkVehicleDriver>();
        }
    }
}

fn interpolate_replicated_vehicles(
    time: Res<Time>,
    session: Res<crate::multiplayer::MultiplayerSession>,
    mut vehicles: Query<
        (
            &mut Transform,
            &mut LinearVelocity,
            &mut AngularVelocity,
            &mut VehicleState,
            &ReplicatedVehicle,
        ),
        With<Vehicle>,
    >,
) {
    let blend = (time.delta_secs() * 12.0).clamp(0.0, 1.0);
    for (mut transform, mut velocity, mut angular_velocity, mut state, replica) in &mut vehicles {
        if session.is_client() && replica.driver_player_id == Some(session.local_player_id()) {
            continue;
        }
        transform.translation = transform
            .translation
            .lerp(replica.target.translation, blend);
        transform.rotation = transform.rotation.slerp(replica.target.rotation, blend);
        velocity.0 = velocity.0.lerp(replica.linear_velocity, blend);
        angular_velocity.0 = angular_velocity.0.lerp(replica.angular_velocity, blend);
        state.yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
        state.steering += (replica.steering - state.steering) * blend;
        for index in 0..4 {
            state.wheel_lengths[index] +=
                (replica.wheel_lengths[index] - state.wheel_lengths[index]) * blend;
            state.wheel_spin[index] +=
                (replica.wheel_spin[index] - state.wheel_spin[index]) * blend;
        }
        state.speed = velocity.0.dot(transform.rotation * Vec3::NEG_Z);
    }
}

fn state_transform(state: &VehicleNetworkState) -> Transform {
    Transform::from_translation(Vec3::from_array(state.position))
        .with_rotation(Quat::from_array(state.rotation).normalize())
}

fn authorized_vehicle_state(
    state: &VehicleNetworkState,
    sender_id: u64,
    instance: &VehicleInstance,
    driver_id: Option<u64>,
) -> bool {
    state.driver_player_id == Some(sender_id)
        && driver_id == Some(sender_id)
        && state.instance_id == instance.instance_id
        && state.definition_id == instance.definition_id
        && state.owner_player_id == instance.owner_player_id
}

fn vehicle_is_available_to_client(
    network_driver: Option<&NetworkVehicleDriver>,
    replicated_driver_id: Option<u64>,
) -> bool {
    network_driver.is_none() && replicated_driver_id.is_none()
}

fn valid_vehicle_network_state(state: &VehicleNetworkState) -> bool {
    let rotation = Quat::from_array(state.rotation);
    state.instance_id > 0
        && state.owner_player_id > 0
        && state.driver_player_id.is_none_or(|player_id| player_id > 0)
        && !state.definition_id.trim().is_empty()
        && state.definition_id.len() <= 96
        && state
            .position
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 1_000_000.0)
        && state.rotation.iter().all(|value| value.is_finite())
        && state
            .linear_velocity
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 1_000.0)
        && state
            .angular_velocity
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 1_000.0)
        && state.steering.is_finite()
        && state.steering.abs() <= 2.0
        && state
            .wheel_lengths
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 10.0)
        && state.wheel_spin.iter().all(|value| value.is_finite())
        && rotation.length_squared().is_finite()
        && (0.25..=4.0).contains(&rotation.length_squared())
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

fn defined_vehicle_model_transform(config: &VehicleConfig) -> Transform {
    let Some(model) = &config.model else {
        return vehicle_model_transform(config);
    };
    let axle_center_z = -(model.front_axle_z_m + model.rear_axle_z_m) * 0.5;
    Transform::from_translation(Vec3::new(
        0.0,
        -(config.rest_height - config.wheel_radius) - model.wheel_center_y_m,
        -axle_center_z,
    ))
    .with_rotation(Quat::from_rotation_y(model.rotation_y_degrees.to_radians()))
}

/// Preserves nested GLTF placement and orientation when a wheel node is detached.
fn compose_model_transform_chain(chain: impl IntoIterator<Item = Transform>) -> Transform {
    chain
        .into_iter()
        .fold(Transform::IDENTITY, |parent, local| Transform {
            translation: parent.translation + parent.rotation * (parent.scale * local.translation),
            rotation: parent.rotation * local.rotation,
            scale: parent.scale * local.scale,
        })
}

fn model_local_transform(
    entity: Entity,
    model_root: Entity,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform>,
) -> Option<Transform> {
    let mut chain = Vec::new();
    let mut current = entity;
    while current != model_root {
        chain.push(*transforms.get(current).ok()?);
        current = parents.get(current).ok()?.parent();
    }
    chain.reverse();
    Some(compose_model_transform_chain(chain))
}

fn wheel_index_from_name(name: &str, model: Option<&VehicleModelDefinition>) -> Option<usize> {
    if let Some(model) = model {
        for index in 0..4 {
            if model.wheel_nodes[index] == name || model.rim_nodes[index].as_deref() == Some(name) {
                return Some(index);
            }
        }
        return None;
    }
    match name {
        "wheel_fl" => Some(0),
        "wheel_fr" => Some(1),
        "wheel_rl" => Some(2),
        "wheel_rr" => Some(3),
        _ => None,
    }
}

fn mesh_position_bounds(mesh: &Mesh) -> Option<(Vec3, Vec3)> {
    let VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?
    else {
        return None;
    };
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for position in positions {
        let position = Vec3::from_array(*position);
        min = min.min(position);
        max = max.max(position);
    }
    (min.is_finite() && max.is_finite()).then_some((min, max))
}

fn transform_mesh_point(transform: &Transform, point: Vec3) -> Vec3 {
    transform.translation + transform.rotation * (transform.scale * point)
}

fn named_mesh_center(
    node: Entity,
    children: &Query<&Children>,
    mesh_handles: &Query<&Mesh3d>,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform>,
    meshes: &Assets<Mesh>,
) -> Option<Vec3> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for entity in std::iter::once(node).chain(children.iter_descendants(node)) {
        let Ok(handle) = mesh_handles.get(entity) else {
            continue;
        };
        let Some(mesh) = meshes.get(&handle.0) else {
            continue;
        };
        let Some((mesh_min, mesh_max)) = mesh_position_bounds(mesh) else {
            continue;
        };
        let Some(transform) = model_local_transform(entity, node, parents, transforms) else {
            continue;
        };
        for corner in 0..8 {
            let point = Vec3::new(
                if corner & 1 == 0 {
                    mesh_min.x
                } else {
                    mesh_max.x
                },
                if corner & 2 == 0 {
                    mesh_min.y
                } else {
                    mesh_max.y
                },
                if corner & 4 == 0 {
                    mesh_min.z
                } else {
                    mesh_max.z
                },
            );
            let point = transform_mesh_point(&transform, point);
            min = min.min(point);
            max = max.max(point);
        }
    }
    (min.is_finite() && max.is_finite()).then_some((min + max) * 0.5)
}

// Sample the chassis footprint so the parked vehicle starts at suspension rest.
pub(crate) fn vehicle_spawn_height(
    config: &VehicleConfig,
    mut ground_at: impl FnMut(Vec3) -> Option<f32>,
) -> Option<f32> {
    let half_width = config.collider_width * 0.5;
    let half_length = config.collider_length * 0.5;
    let mut highest = f32::NEG_INFINITY;
    for x in [-half_width, 0.0, half_width] {
        for z in [-half_length, 0.0, half_length] {
            highest = highest.max(ground_at(Vec3::new(x, 0.0, z))?);
        }
    }
    Some(highest + config.rest_height)
}

/// Spawn a physics-enabled vehicle reserved for the generated-world traffic AI.
pub(crate) fn spawn_traffic_vehicle(
    commands: &mut Commands,
    asset_server: &AssetServer,
    definition: &VehicleDefinition,
    instance_id: u64,
    ground_position: Vec3,
    yaw: f32,
    body_color: Color,
) -> Result<Entity, String> {
    let config = VehicleConfig::from_definition(definition)?;
    let fuel_tank = vehicle_fuel_tank(
        definition.fuel_capacity_liters,
        definition.fuel_type.as_deref(),
        None,
    )?;
    let model = config
        .model
        .as_ref()
        .ok_or_else(|| format!("vehicle '{}' has no model configuration", definition.id))?;
    let position = ground_position + Vec3::Y * config.rest_height;
    let rotation = Quat::from_rotation_y(yaw);
    let mut state = VehicleState::new(&config);
    state.yaw = yaw;
    let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(model.asset.clone()));
    let entity = commands
        .spawn((
            VehicleInstance {
                instance_id,
                definition_id: definition.id.clone(),
                owner_player_id: 1,
            },
            crate::traffic::TrafficVehicle,
            TrafficDriveInput::default(),
            Vehicle,
            VehicleConfigComponent(config.clone()),
            state,
            RigidBody::Dynamic,
            Collider::cuboid(
                config.collider_width,
                config.collider_height,
                config.collider_length,
            ),
            ColliderDensity(
                config.mass
                    / (config.collider_width * config.collider_height * config.collider_length),
            ),
            AngularDamping(config.angular_damping),
            LinearDamping(config.linear_damping),
            LinearVelocity::default(),
            AngularVelocity::default(),
            Transform::from_translation(position).with_rotation(rotation),
            Visibility::default(),
        ))
        .id();
    if let Some(tank) = fuel_tank {
        commands.entity(entity).insert(tank);
    }
    commands.entity(entity).with_children(|parent| {
        parent
            .spawn((
                WorldAssetRoot(scene),
                defined_vehicle_model_transform(&config),
                TrafficBodyColor(body_color),
            ))
            .observe(bind_vehicle_wheels)
            .observe(color_traffic_body);
    });
    Ok(entity)
}

#[derive(Component, Clone, Copy)]
struct TrafficBodyColor(Color);

/// Replaces only the named body paint material, leaving the rest of each GLB
/// untouched and keeping the tint local to this traffic vehicle instance.
fn color_traffic_body(
    scene_ready: On<WorldInstanceReady>,
    mut commands: Commands,
    children: Query<&Children>,
    body_colors: Query<&TrafficBodyColor>,
    mesh_materials: Query<(&MeshMaterial3d<StandardMaterial>, &GltfMaterialName)>,
    mut asset_materials: ResMut<Assets<StandardMaterial>>,
) {
    let Ok(body_color) = body_colors.get(scene_ready.entity) else {
        return;
    };
    for descendant in children.iter_descendants(scene_ready.entity) {
        let Ok((material_handle, material_name)) = mesh_materials.get(descendant) else {
            continue;
        };
        if material_name.0 != "body_color" {
            continue;
        }
        let Some(mut material) = asset_materials.get(material_handle.id()).cloned() else {
            continue;
        };
        material.base_color = body_color.0;
        commands
            .entity(descendant)
            .insert(MeshMaterial3d(asset_materials.add(material)));
    }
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
        if pending_restore.kei_truck.take().is_some() {
            crate::logging::warning(
                "vehicle",
                "Skipped a saved Kei Truck restore because one is already spawned",
            );
        }
        return;
    }
    let restore = pending_restore.kei_truck.take();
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
        .map(|saved| restored_vehicle_position(saved.position, saved.is_driving))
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
            Collider::cuboid(
                config.collider_width,
                config.collider_height,
                config.collider_length,
            ),
            ColliderDensity(
                config.mass
                    / (config.collider_width * config.collider_height * config.collider_length),
            ),
            AngularDamping(config.angular_damping),
            LinearDamping(config.linear_damping),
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
fn spawn_defined_vehicles(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut requests: MessageReader<VehicleSpawnRequested>,
    catalog: Option<Res<VehicleCatalog>>,
    players: Query<(Entity, &Transform), With<Player>>,
    instances: Query<&VehicleInstance>,
    mut pending_restore: ResMut<PendingVehicleRestore>,
    mut next_id: ResMut<NextVehicleInstanceId>,
    mut driving: ResMut<Driving>,
    multiplayer: Option<Res<crate::multiplayer::MultiplayerSession>>,
) {
    let mut requested = requests
        .read()
        .filter_map(|request| match &request.0 {
            VehicleKind::Definition(id) => Some(id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut restores = std::mem::take(&mut pending_restore.instances);
    if requested.is_empty() && restores.is_empty() {
        return;
    }

    let Some(catalog) = catalog else {
        pending_restore.instances = restores;
        crate::logging::warning(
            "vehicle",
            "Cannot spawn catalog vehicles because the vehicle catalog is unavailable",
        );
        return;
    };
    let world_mode = world.as_ref().is_some_and(|settings| settings.enabled);
    let local_player_id = multiplayer
        .as_ref()
        .map_or(1, |session| session.local_player_id());
    let player_position = players
        .iter()
        .next()
        .map_or(Vec3::ZERO, |(_, player)| player.translation);
    let mut spawn_counts = std::collections::BTreeMap::<String, usize>::new();
    for instance in &instances {
        *spawn_counts
            .entry(instance.definition_id.clone())
            .or_default() += 1;
    }

    enum SpawnRequest {
        New(String),
        Restore(SavedVehicleInstance),
    }
    let mut jobs = restores
        .drain(..)
        .map(SpawnRequest::Restore)
        .collect::<Vec<_>>();
    jobs.extend(requested.drain(..).map(SpawnRequest::New));

    for job in jobs {
        let (definition_id, saved) = match job {
            SpawnRequest::New(id) => (id, None),
            SpawnRequest::Restore(saved) => (saved.definition_id.clone(), Some(saved)),
        };
        let Some(definition) = catalog
            .vehicles
            .iter()
            .find(|definition| definition.id == definition_id)
        else {
            crate::logging::warning(
                "vehicle",
                &format!("Saved or requested vehicle '{definition_id}' is not in the catalog"),
            );
            continue;
        };
        let vehicle_config = match VehicleConfig::from_definition(definition) {
            Ok(config) => config,
            Err(error) => {
                crate::logging::warning("vehicle", &error);
                continue;
            }
        };
        let Some(model) = vehicle_config.model.as_ref() else {
            crate::logging::warning(
                "vehicle",
                &format!("Vehicle '{definition_id}' has no model configuration"),
            );
            continue;
        };
        let ordinal = spawn_counts.entry(definition_id.clone()).or_default();
        let spawn_x = player_position.x
            + model.spawn_offset_x_m
            + *ordinal as f32 * (vehicle_config.collider_length + 1.0);
        let spawn_z = player_position.z;
        if saved.is_none()
            && !world_mode
            && (spawn_x.abs() + vehicle_config.collider_width * 0.5 > terrain.size.x * 0.5
                || spawn_z.abs() + vehicle_config.collider_length * 0.5 > terrain.size.y * 0.5)
        {
            crate::logging::warning(
                "vehicle",
                &format!("No room remains on this map to spawn '{definition_id}'"),
            );
            continue;
        }
        let is_driving = saved
            .as_ref()
            .is_some_and(|saved| saved.is_driving && saved.owner_player_id == local_player_id);
        let position = if let Some(saved) = &saved {
            restored_vehicle_position(saved.position, is_driving)
        } else {
            let sampled_height = vehicle_spawn_height(&vehicle_config, |offset| {
                let position = Vec3::new(spawn_x + offset.x, offset.y, spawn_z + offset.z);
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
            let Some(height) = sampled_height else {
                crate::logging::warning(
                    "vehicle",
                    &format!("No loaded terrain under '{definition_id}' spawn position"),
                );
                continue;
            };
            Vec3::new(spawn_x, height, spawn_z)
        };
        let rotation = saved
            .as_ref()
            .map_or(Quat::IDENTITY, |saved| saved.rotation);
        let linear_velocity = saved
            .as_ref()
            .map_or(Vec3::ZERO, |saved| saved.linear_velocity);
        let angular_velocity = saved
            .as_ref()
            .map_or(Vec3::ZERO, |saved| saved.angular_velocity);
        let owner_player_id = saved
            .as_ref()
            .map_or(local_player_id, |saved| saved.owner_player_id);
        let instance_id = if let Some(saved) = &saved {
            next_id.0 = next_id.0.max(saved.instance_id);
            saved.instance_id
        } else {
            let Some(instance_id) = next_id.0.checked_add(1) else {
                crate::logging::warning(
                    "vehicle",
                    "Could not spawn another catalog vehicle: instance IDs are exhausted",
                );
                continue;
            };
            next_id.0 = instance_id;
            instance_id
        };
        *ordinal += 1;
        let mut state = VehicleState::new(&vehicle_config);
        state.yaw = rotation.to_euler(EulerRot::YXZ).0;
        state.speed = linear_velocity.dot(rotation * Vec3::NEG_Z);
        let vehicle_scene =
            asset_server.load(GltfAssetLabel::Scene(0).from_asset(model.asset.clone()));
        let chassis = commands
            .spawn((
                VehicleInstance {
                    instance_id,
                    definition_id: definition_id.clone(),
                    owner_player_id,
                },
                Vehicle,
                VehicleConfigComponent(vehicle_config.clone()),
                state,
                if is_driving {
                    RigidBody::Dynamic
                } else {
                    RigidBody::Static
                },
                Collider::cuboid(
                    vehicle_config.collider_width,
                    vehicle_config.collider_height,
                    vehicle_config.collider_length,
                ),
                ColliderDensity(
                    vehicle_config.mass
                        / (vehicle_config.collider_width
                            * vehicle_config.collider_height
                            * vehicle_config.collider_length),
                ),
                AngularDamping(vehicle_config.angular_damping),
                LinearDamping(vehicle_config.linear_damping),
                LinearVelocity(linear_velocity),
                AngularVelocity(angular_velocity),
                Transform::from_translation(position).with_rotation(rotation),
                Visibility::default(),
            ))
            .id();
        let saved_tank = saved.as_ref().and_then(|saved| saved.fuel_tank.as_ref());
        match vehicle_fuel_tank(
            definition.fuel_capacity_liters,
            definition.fuel_type.as_deref(),
            saved_tank,
        ) {
            Ok(Some(tank)) => {
                commands.entity(chassis).insert(tank);
            }
            Ok(None) => {}
            Err(error) => crate::logging::warning(
                "vehicle",
                &format!("Could not restore fuel tank for '{definition_id}': {error}"),
            ),
        }
        commands.entity(chassis).with_children(|parent| {
            parent
                .spawn((
                    WorldAssetRoot(vehicle_scene),
                    defined_vehicle_model_transform(&vehicle_config),
                ))
                .observe(bind_vehicle_wheels);
        });
        if is_driving {
            driving.vehicle = Some(chassis);
            driving.interaction_handled = false;
            if let Some((player, _)) = players.iter().next() {
                commands.entity(player).insert(ColliderDisabled);
            }
        }
        crate::logging::note(
            "vehicle",
            &format!(
                "{} {}",
                if saved.is_some() {
                    "Restored"
                } else {
                    "Spawned"
                },
                definition.name
            ),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_vehicle_wheels(
    scene_ready: On<WorldInstanceReady>,
    mut commands: Commands,
    children: Query<&Children>,
    names: Query<&Name>,
    mesh_handles: Query<&Mesh3d>,
    parents: Query<&ChildOf>,
    vehicles: Query<(), With<Vehicle>>,
    vehicle_configs: Query<&VehicleConfigComponent>,
    transforms: Query<&Transform>,
    meshes: Res<Assets<Mesh>>,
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
    let Ok(model_transform) = transforms.get(scene_ready.entity) else {
        warn!("Vehicle model instance has no transform");
        return;
    };
    let model = config.model.as_ref();
    let model_wheel_radius = model.map_or(WHEEL_MODEL_RADIUS, |model| model.model_wheel_radius_m);

    let mut found = [false; 4];
    let mut tire_positions = [None; 4];
    if let Some(model) = model {
        for descendant in children.iter_descendants(scene_ready.entity) {
            let Ok(name) = names.get(descendant) else {
                continue;
            };
            if let Some(index) = model
                .wheel_nodes
                .iter()
                .position(|wheel_name| wheel_name == name.as_str())
            {
                let Some(transform) =
                    model_local_transform(descendant, scene_ready.entity, &parents, &transforms)
                else {
                    continue;
                };
                let center = named_mesh_center(
                    descendant,
                    &children,
                    &mesh_handles,
                    &parents,
                    &transforms,
                    &meshes,
                )
                .unwrap_or(Vec3::ZERO);
                tire_positions[index] = Some(transform_mesh_point(&transform, center));
            }
        }
    }
    for descendant in children.iter_descendants(scene_ready.entity) {
        let Ok(name) = names.get(descendant) else {
            continue;
        };
        let Some(index) = wheel_index_from_name(name.as_str(), model) else {
            continue;
        };
        let Some(node_transform) =
            model_local_transform(descendant, scene_ready.entity, &parents, &transforms)
        else {
            continue;
        };
        let is_wheel_node = model.map_or_else(
            || name.as_str().starts_with("wheel_"),
            |model| model.wheel_nodes[index] == name.as_str(),
        );
        found[index] |= is_wheel_node;
        let is_rim_node =
            model.is_some_and(|model| model.rim_nodes[index].as_deref() == Some(name.as_str()));
        let mesh_center = named_mesh_center(
            descendant,
            &children,
            &mesh_handles,
            &parents,
            &transforms,
            &meshes,
        )
        .unwrap_or_else(|| {
            warn!(
                "Vehicle wheel node '{}' has no readable position mesh; using its origin",
                name.as_str()
            );
            Vec3::ZERO
        });
        let node_center = transform_mesh_point(&node_transform, mesh_center);
        let mount_offset = if is_rim_node {
            tire_positions[index]
                .map(|tire| {
                    model_transform.rotation * (model_transform.scale * (node_center - tire))
                })
                .unwrap_or(Vec3::ZERO)
        } else {
            Vec3::ZERO
        };
        // A pivot keeps baked mesh offsets centered while the wheel moves and spins.
        let pivot = commands
            .spawn((
                Wheel {
                    vehicle,
                    index,
                    mount_offset,
                    spin_axis: model.map_or(Vec3::Y, |model| {
                        match model.wheel_spin_axis.as_str() {
                            "x" => Vec3::X,
                            "z" => Vec3::Z,
                            _ => Vec3::Y,
                        }
                    }),
                    base_rotation: model_transform.rotation * node_transform.rotation,
                    base_scale: model_transform.scale
                        * node_transform.scale
                        * Vec3::splat(config.wheel_radius / model_wheel_radius),
                },
                Transform::from_translation(
                    wheel_offset(config, index) + mount_offset
                        - Vec3::Y * (config.rest_height - config.wheel_radius),
                )
                .with_rotation(model_transform.rotation * node_transform.rotation)
                .with_scale(
                    model_transform.scale
                        * node_transform.scale
                        * Vec3::splat(config.wheel_radius / model_wheel_radius),
                ),
                Visibility::default(),
            ))
            .id();
        commands.entity(vehicle).add_child(pivot);
        commands.entity(pivot).add_child(descendant);
        commands
            .entity(descendant)
            .insert(Transform::from_translation(-mesh_center));
    }

    let missing = (0..4)
        .filter(|index| !found[*index])
        .map(|index| {
            model.map_or_else(
                || ["wheel_fl", "wheel_fr", "wheel_rl", "wheel_rr"][index].to_string(),
                |model| model.wheel_nodes[index].clone(),
            )
        })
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
    let corner_mass = config.mass * 0.25;
    suspension_spring_force(
        compression,
        velocity,
        corner_mass,
        config.spring_frequency,
        config.spring_damping,
    )
}

/// Shared one-corner spring-damper force used by powered vehicles and trailers.
pub(crate) fn suspension_spring_force(
    compression: f32,
    velocity: f32,
    corner_mass: f32,
    spring_frequency_hz: f32,
    damping_ratio: f32,
) -> f32 {
    let omega = spring_frequency_hz * std::f32::consts::TAU;
    (corner_mass * (omega * omega * compression - 2.0 * damping_ratio * omega * velocity)).max(0.0)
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

type VehicleDrivingQueryData<'w> = (
    Entity,
    &'w VehicleConfigComponent,
    &'w mut VehicleState,
    Forces,
    Option<&'w TrafficDriveInput>,
    Option<&'w mut crate::liquids::LiquidContainer>,
    Option<&'w crate::fuel_bowser::VehicleFuelFillerAvailable>,
);

/// Controller input supplied by the traffic route follower.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TrafficDriveInput {
    pub(crate) throttle: f32,
    pub(crate) steering: f32,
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
    mut vehicles: Query<VehicleDrivingQueryData<'_>, With<Vehicle>>,
) {
    let dt = time.delta_secs().max(0.001);
    for (
        entity,
        vehicle_config,
        mut state,
        mut forces,
        traffic_input,
        mut fuel_tank,
        fuel_filler,
    ) in &mut vehicles
    {
        let config = &vehicle_config.0;
        let locally_driven = driving.vehicle == Some(entity);
        if editor.open && traffic_input.is_none() {
            continue;
        }
        if !locally_driven && traffic_input.is_none() {
            state.contacts = [None; 4];
            continue;
        }
        let velocity = forces.linear_velocity();
        let has_fuel_system = fuel_filler.is_some() && fuel_tank.is_some();
        if has_fuel_system {
            consume_vehicle_fuel(
                fuel_tank.as_deref_mut(),
                config.fuel_type.as_deref(),
                config.fuel_usage_l_per_100km,
                Vec2::new(velocity.x, velocity.z).length() * dt,
            );
        }
        let fuel_power = if has_fuel_system {
            vehicle_fuel_power_fraction(fuel_tank.as_deref(), config.fuel_type.as_deref())
        } else {
            1.0
        };
        let active = traffic_input.is_some() || !vehicle_menu.open;
        let throttle = if let Some(input) = traffic_input {
            input.throttle.clamp(-1.0, 1.0)
        } else if active {
            throttle_input(&keys, trigger_axis(&gamepads))
        } else {
            0.0
        };
        let handbrake = traffic_input.is_none()
            && active
            && handbrake_input(&keys, button_pressed(&gamepads, GamepadButton::South));
        let steer = if let Some(input) = traffic_input {
            input.steering.clamp(-1.0, 1.0)
        } else if active {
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
        let rest = (config.rest_height - config.wheel_radius).max(0.05);
        let max_length = rest + config.suspension_travel;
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
                    + throttle * config.acceleration * fuel_power * dt)
                    .clamp(
                        -config.top_speed * fuel_power,
                        config.top_speed * fuel_power,
                    );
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
            let rear_handbrake = handbrake && index >= 2;
            let braking = !active || handbrake || throttle * state.speed < -0.1;
            let longitudinal = if braking || throttle == 0.0 {
                let deceleration = if handbrake {
                    config.braking * HANDBRAKE_BRAKING_MULTIPLIER
                } else if braking {
                    config.braking
                } else {
                    1.2
                };
                -forward_speed.signum()
                    * (deceleration * corner_mass).min(forward_speed.abs() * corner_mass / dt)
            } else if (throttle > 0.0 && state.speed >= config.top_speed * fuel_power)
                || (throttle < 0.0 && state.speed <= -config.reverse_speed * fuel_power)
            {
                0.0
            } else {
                throttle * config.acceleration * fuel_power * corner_mass
            };
            let lateral = -side_speed
                * corner_mass
                * 6.0
                * if rear_handbrake {
                    HANDBRAKE_REAR_LATERAL_GRIP
                } else {
                    1.0
                };
            // Extra brake capacity and reduced rear grip make a held handbrake skid.
            let tyre_force = (tangent_forward * longitudinal + tangent_right * lateral)
                .clamp_length_max(
                    load * config.tyre_grip
                        * state.grip[index]
                        * if handbrake {
                            HANDBRAKE_FORCE_LIMIT_MULTIPLIER
                        } else {
                            1.0
                        },
                );
            forces.apply_force_at_point(tyre_force, point);
            let excess = if !braking && throttle != 0.0 {
                longitudinal - tyre_force.dot(tangent_forward)
            } else {
                0.0
            };
            if rear_handbrake {
                state.wheel_slip[index] = -forward_speed;
            } else if excess.abs() > 0.01 {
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

/// Holds an occupied, nearly stopped vehicle against small residual drift.
fn hold_stationary_vehicle(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    driving: Res<Driving>,
    mut vehicles: Query<(&mut LinearVelocity, &mut AngularVelocity, &VehicleState), With<Vehicle>>,
) {
    let Some(vehicle) = driving.vehicle else {
        return;
    };
    if throttle_input(&keys, trigger_axis(&gamepads)) != 0.0 {
        return;
    }
    let Ok((mut velocity, mut angular_velocity, state)) = vehicles.get_mut(vehicle) else {
        return;
    };
    let horizontal_speed = Vec2::new(velocity.0.x, velocity.0.z).length();
    if horizontal_speed > PARKING_HOLD_SPEED || !state.contacts.iter().any(Option::is_some) {
        return;
    }
    velocity.0.x = 0.0;
    velocity.0.z = 0.0;
    angular_velocity.0 = Vec3::ZERO;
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
type VehiclePhysicsQueryData<'w> = (
    Entity,
    &'w RigidBody,
    &'w mut LinearVelocity,
    &'w mut AngularVelocity,
    &'w mut VehicleState,
    Option<&'w NetworkVehicleDriver>,
    Option<&'w crate::traffic::TrafficVehicle>,
);

pub(crate) fn sync_vehicle_physics(
    mut commands: Commands,
    driving: Res<Driving>,
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    mut vehicles: Query<VehiclePhysicsQueryData<'_>, With<Vehicle>>,
) {
    for (entity, body, mut velocity, mut angular_velocity, mut state, network_driver, traffic) in
        &mut vehicles
    {
        let is_client = session.as_ref().is_some_and(|session| session.is_client());
        let desired_body = if driving.vehicle == Some(entity) || (traffic.is_some() && !is_client) {
            RigidBody::Dynamic
        } else if is_client || network_driver.is_some() {
            RigidBody::Kinematic
        } else {
            RigidBody::Static
        };
        if *body == desired_body {
            continue;
        }
        commands.entity(entity).insert(desired_body);
        if matches!(desired_body, RigidBody::Dynamic) {
            commands.entity(entity).remove::<Sleeping>();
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
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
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
            Option<&NetworkVehicleDriver>,
            &VehicleInstance,
            Option<&crate::traffic::TrafficVehicle>,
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
    if input.editor.open
        || input.radial.open
        || !interaction_pressed
        || input.keyboard_blocked.0
        || input
            .depot_terminal
            .as_ref()
            .is_some_and(|menu| menu.is_open())
    {
        return;
    }
    if session.as_ref().is_some_and(|session| session.is_client()) {
        return;
    }
    let Ok((player_entity, mut player, mut velocity)) = players.single_mut() else {
        return;
    };
    if let Some(entity) = driving.vehicle {
        driving.interaction_handled = true;
        let Ok((_, vehicle, state, body_velocity, config, _, _, _)) = vehicles.get(entity) else {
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
    } else if let Some((entity, _, _, _, _, _, _, _)) = vehicles
        .iter()
        .filter(|(_, transform, _, _, _, network_driver, _, traffic)| {
            network_driver.is_none()
                && traffic.is_none()
                && transform.translation.distance(player.translation) <= ENTRY_DISTANCE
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
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    mut reset: ResMut<VehicleResetRequest>,
    vehicles: Query<(Entity, &Transform, Option<&crate::traffic::TrafficVehicle>), With<Vehicle>>,
    players: Query<&Transform, (With<Player>, Without<Vehicle>)>,
) {
    if editor.open || vehicle_menu.open {
        return;
    }
    let joined = session.as_ref().is_some_and(|session| session.is_client());
    let text = if driving.vehicle.is_some() {
        None
    } else {
        players.single().ok().and_then(|player| {
            vehicles
                .iter()
                .any(|(_, vehicle, traffic)| {
                    traffic.is_none()
                        && vehicle.translation.distance(player.translation) <= ENTRY_DISTANCE
                })
                .then_some(
                    if joined
                        || world_settings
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
    if let Ok(ctx) = contexts.ctx_mut() {
        let in_vehicle = driving.vehicle.is_some();
        if in_vehicle
            && !joined
            && !ctx.egui_wants_keyboard_input()
            && (keys.just_pressed(KeyCode::KeyR)
                || button_just_pressed(&gamepads, GamepadButton::East))
        {
            reset.0 = true;
        }
        if let Some(text) = text {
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
}

fn vehicle_hud(
    mut contexts: EguiContexts,
    configuration: Res<GameConfiguration>,
    driving: Res<Driving>,
    vehicles: Query<(&LinearVelocity, Option<&crate::liquids::LiquidContainer>), With<Vehicle>>,
    players: Query<&PlayerTemperature, With<Player>>,
) {
    let Some(vehicle) = driving.vehicle else {
        return;
    };
    let Ok((velocity, fuel_tank)) = vehicles.get(vehicle) else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };

    egui::Area::new("mtt_game3d_vehicle_hud".into())
        .anchor(egui::Align2::LEFT_BOTTOM, [12.0, -12.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(190))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_min_width(270.0);
                    ui.label(
                        egui::RichText::new(format!("{:.0} km/h", vehicle_speed_kmh(velocity.0)))
                            .size(38.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    );
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Fuel")
                                .strong()
                                .color(egui::Color32::WHITE),
                        );
                        if let Some((liters, capacity, percent)) = vehicle_fuel_readout(fuel_tank) {
                            ui.add(
                                egui::ProgressBar::new(percent / 100.0)
                                    .fill(egui::Color32::from_rgb(225, 160, 55))
                                    .desired_width(190.0)
                                    .text(format!("{liters:.1} / {capacity:.1} L ({percent:.0}%)")),
                            );
                        } else {
                            ui.label("No tank");
                        }
                    });
                    // Engine temperature is shown as a placeholder until it is simulated.
                    ui.label(
                        egui::RichText::new("Engine Temp: -- °C").color(egui::Color32::LIGHT_GRAY),
                    );
                    if configuration.show_altitude {
                        if let Some(temperature) = players.iter().next() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Altitude: {:.0} m",
                                    temperature.altitude_m()
                                ))
                                .color(egui::Color32::WHITE),
                            );
                        }
                    }
                });
        });
}

/// Return the vehicle tank's current volume, capacity, and fill percentage for the HUD.
fn vehicle_fuel_readout(tank: Option<&crate::liquids::LiquidContainer>) -> Option<(f32, f32, f32)> {
    tank.map(|tank| {
        (
            tank.total_liters(),
            tank.capacity_liters(),
            tank.fill_percent(),
        )
    })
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
                height = height
                    .max(origin.y - hit.distance + config.0.rest_height + SPAWN_EXTRA_CLEARANCE);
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
    state.wheel_lengths =
        [(config.0.rest_height - config.0.wheel_radius) + config.0.suspension_travel; 4];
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

    #[derive(Component)]
    struct MeshCenterTestRoot;

    #[derive(Resource, Default)]
    struct MeshCenterTestResult(Option<Vec3>);

    fn capture_mesh_center(
        roots: Query<Entity, With<MeshCenterTestRoot>>,
        children: Query<&Children>,
        mesh_handles: Query<&Mesh3d>,
        parents: Query<&ChildOf>,
        transforms: Query<&Transform>,
        meshes: Res<Assets<Mesh>>,
        mut result: ResMut<MeshCenterTestResult>,
    ) {
        let Some(root) = roots.iter().next() else {
            return;
        };
        result.0 = named_mesh_center(
            root,
            &children,
            &mesh_handles,
            &parents,
            &transforms,
            &meshes,
        );
    }

    #[test]
    fn vehicle_speed_readout_uses_horizontal_speed_in_kilometres_per_hour() {
        assert_eq!(vehicle_speed_kmh(Vec3::new(3.0, 40.0, 4.0)), 18.0);
    }

    #[test]
    fn vehicle_fuel_readout_shows_current_volume_capacity_and_fill_percent() {
        let tank = crate::liquids::LiquidContainer::from_value(
            &serde_json::json!({"contents_liters": {"petrol": 20.0}}),
            80.0,
        )
        .expect("valid fuel tank");

        assert_eq!(vehicle_fuel_readout(Some(&tank)), Some((20.0, 80.0, 25.0)));
        assert_eq!(vehicle_fuel_readout(None), None);
    }

    #[test]
    fn new_vehicle_tanks_start_full_and_saved_fuel_is_preserved() {
        let full = vehicle_fuel_tank(Some(87.0), Some("petrol"), None)
            .unwrap()
            .unwrap();
        assert_eq!(full.amount_liters("petrol"), 87.0);

        let saved = serde_json::json!({"contents_liters": {"petrol": 23.0}});
        let restored = vehicle_fuel_tank(Some(87.0), Some("petrol"), Some(&saved))
            .unwrap()
            .unwrap();
        assert_eq!(restored.amount_liters("petrol"), 23.0);
    }

    #[test]
    fn fuel_use_scales_with_distance_and_low_fuel_reduces_power() {
        let tank_at_two_percent = crate::liquids::LiquidContainer::from_value(
            &serde_json::json!({"contents_liters": {"petrol": 1.74}}),
            87.0,
        )
        .unwrap();
        assert!(
            (vehicle_fuel_power_fraction(Some(&tank_at_two_percent), Some("petrol")) - 1.0).abs()
                < 0.001
        );

        let tank_at_one_percent = crate::liquids::LiquidContainer::from_value(
            &serde_json::json!({"contents_liters": {"petrol": 0.87}}),
            87.0,
        )
        .unwrap();
        assert!(
            (vehicle_fuel_power_fraction(Some(&tank_at_one_percent), Some("petrol")) - 0.5).abs()
                < 0.001
        );
        let empty_tank = crate::liquids::LiquidContainer::new(87.0).unwrap();
        assert_eq!(
            vehicle_fuel_power_fraction(Some(&empty_tank), Some("petrol")),
            0.0
        );
        assert_eq!(vehicle_fuel_power_fraction(None, None), 1.0);

        let mut tank = vehicle_fuel_tank(Some(87.0), Some("petrol"), None)
            .unwrap()
            .unwrap();
        consume_vehicle_fuel(Some(&mut tank), Some("petrol"), Some(12.8), 1_000.0);
        assert!((tank.amount_liters("petrol") - 86.872).abs() < 0.001);
    }

    #[test]
    fn vehicle_network_snapshots_reject_invalid_identity_and_transforms() {
        let valid = VehicleNetworkState {
            instance_id: 1,
            definition_id: "ford_f150".to_string(),
            owner_player_id: 1,
            driver_player_id: None,
            traffic: false,
            fuel_tank: None,
            position: [1.0, 2.0, 3.0],
            rotation: Quat::IDENTITY.to_array(),
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            steering: 0.0,
            wheel_lengths: [0.5; 4],
            wheel_spin: [0.0; 4],
        };
        assert!(valid_vehicle_network_state(&valid));

        let mut invalid_id = valid.clone();
        invalid_id.instance_id = 0;
        assert!(!valid_vehicle_network_state(&invalid_id));

        let mut invalid_rotation = valid.clone();
        invalid_rotation.rotation = [0.0; 4];
        assert!(!valid_vehicle_network_state(&invalid_rotation));

        let mut invalid_position = valid;
        invalid_position.position[0] = f32::NAN;
        assert!(!valid_vehicle_network_state(&invalid_position));
    }

    #[test]
    fn older_vehicle_network_snapshots_default_to_non_traffic() {
        let mut state = serde_json::to_value(VehicleNetworkState {
            instance_id: 1,
            definition_id: "ford_f150".to_string(),
            owner_player_id: 1,
            driver_player_id: None,
            traffic: false,
            fuel_tank: None,
            position: [1.0, 2.0, 3.0],
            rotation: Quat::IDENTITY.to_array(),
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            steering: 0.0,
            wheel_lengths: [0.5; 4],
            wheel_spin: [0.0; 4],
        })
        .expect("vehicle state serializes");
        state
            .as_object_mut()
            .expect("vehicle state is an object")
            .remove("traffic");
        state.as_object_mut().unwrap().remove("fuel_tank");

        let legacy: VehicleNetworkState =
            serde_json::from_value(state).expect("legacy vehicle state remains compatible");
        assert!(!legacy.traffic);
        assert!(legacy.fuel_tank.is_none());
    }

    #[test]
    fn host_accepts_vehicle_state_only_from_its_current_driver() {
        let instance = VehicleInstance {
            instance_id: 7,
            definition_id: "ford_f150".to_string(),
            owner_player_id: 1,
        };
        let state = VehicleNetworkState {
            instance_id: 7,
            definition_id: "ford_f150".to_string(),
            owner_player_id: 1,
            driver_player_id: Some(2),
            traffic: false,
            fuel_tank: None,
            position: [1.0, 2.0, 3.0],
            rotation: Quat::IDENTITY.to_array(),
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            steering: 0.0,
            wheel_lengths: [0.5; 4],
            wheel_spin: [0.0; 4],
        };

        assert!(authorized_vehicle_state(&state, 2, &instance, Some(2)));
        assert!(!authorized_vehicle_state(&state, 3, &instance, Some(2)));
        assert!(!authorized_vehicle_state(&state, 2, &instance, None));
    }

    #[test]
    fn client_entry_selection_excludes_host_reported_occupied_vehicles() {
        let network_driver = NetworkVehicleDriver { player_id: 2 };

        assert!(vehicle_is_available_to_client(None, None));
        assert!(!vehicle_is_available_to_client(Some(&network_driver), None));
        assert!(!vehicle_is_available_to_client(None, Some(2)));
    }

    #[test]
    fn host_keeps_remote_drivers_kinematic_and_simulates_its_local_driver() {
        let mut session = crate::multiplayer::MultiplayerSession::offline("Host".to_string());
        session.mode = crate::multiplayer::SessionMode::Hosting;
        let mut app = App::new();
        app.insert_resource(session)
            .init_resource::<Driving>()
            .add_systems(Update, sync_vehicle_physics);
        let driven = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(VehicleConfig::default()),
                VehicleState::new(&VehicleConfig::default()),
                NetworkVehicleDriver { player_id: 2 },
                RigidBody::Static,
                LinearVelocity(Vec3::ZERO),
                AngularVelocity(Vec3::ZERO),
            ))
            .id();
        let local = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(VehicleConfig::default()),
                VehicleState::new(&VehicleConfig::default()),
                RigidBody::Static,
                LinearVelocity(Vec3::ZERO),
                AngularVelocity(Vec3::ZERO),
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(local);
        let parked = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(VehicleConfig::default()),
                VehicleState::new(&VehicleConfig::default()),
                RigidBody::Static,
                LinearVelocity(Vec3::ZERO),
                AngularVelocity(Vec3::ZERO),
            ))
            .id();

        app.update();

        assert_eq!(
            app.world().get::<RigidBody>(driven),
            Some(&RigidBody::Kinematic)
        );
        assert_eq!(
            app.world().get::<RigidBody>(local),
            Some(&RigidBody::Dynamic)
        );
        assert_eq!(
            app.world().get::<RigidBody>(parked),
            Some(&RigidBody::Static)
        );
    }

    #[test]
    fn joined_client_simulates_only_its_occupied_vehicle() {
        let mut session = crate::multiplayer::MultiplayerSession::offline("Guest".to_string());
        session.mode = crate::multiplayer::SessionMode::Joined;
        let mut app = App::new();
        app.insert_resource(session)
            .init_resource::<Driving>()
            .add_systems(Update, sync_vehicle_physics);
        let local = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(VehicleConfig::default()),
                VehicleState::new(&VehicleConfig::default()),
                RigidBody::Kinematic,
                LinearVelocity(Vec3::ZERO),
                AngularVelocity(Vec3::ZERO),
            ))
            .id();
        let remote = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleConfigComponent(VehicleConfig::default()),
                VehicleState::new(&VehicleConfig::default()),
                RigidBody::Kinematic,
                LinearVelocity(Vec3::ZERO),
                AngularVelocity(Vec3::ZERO),
            ))
            .id();
        app.world_mut().resource_mut::<Driving>().vehicle = Some(local);

        app.update();

        assert_eq!(
            app.world().get::<RigidBody>(local),
            Some(&RigidBody::Dynamic)
        );
        assert_eq!(
            app.world().get::<RigidBody>(remote),
            Some(&RigidBody::Kinematic)
        );
    }

    #[test]
    fn wheel_mesh_bounds_use_position_data() {
        let mesh = Mesh::new(
            bevy::render::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[2.0, -3.0, 1.0], [4.0, -1.0, 5.0]],
        );

        assert_eq!(
            mesh_position_bounds(&mesh),
            Some((Vec3::new(2.0, -3.0, 1.0), Vec3::new(4.0, -1.0, 5.0)))
        );
    }

    #[test]
    fn named_wheel_center_includes_nested_mesh_transforms() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_resource::<MeshCenterTestResult>()
            .add_systems(Update, capture_mesh_center);
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(
            Mesh::new(
                bevy::render::mesh::PrimitiveTopology::TriangleList,
                bevy::asset::RenderAssetUsages::default(),
            )
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.0, 0.0, 0.0], [2.0, 2.0, 2.0]],
            ),
        );
        let root = app
            .world_mut()
            .spawn((MeshCenterTestRoot, Transform::default()))
            .id();
        let mesh_entity = app
            .world_mut()
            .spawn((Mesh3d(mesh), Transform::from_xyz(2.0, 1.0, 0.0)))
            .id();
        app.world_mut().entity_mut(root).add_child(mesh_entity);

        app.update();

        assert_eq!(
            app.world().resource::<MeshCenterTestResult>().0,
            Some(Vec3::new(3.0, 2.0, 1.0))
        );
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
    fn handbrake_accepts_space_and_controller_a() {
        let mut keys = ButtonInput::default();
        assert!(!handbrake_input(&keys, false));
        assert!(handbrake_input(&keys, true));

        keys.press(KeyCode::Space);
        assert!(handbrake_input(&keys, false));
    }

    #[test]
    fn vehicles_are_not_spawned_during_startup() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins((VehiclePlugin, crate::excavator::ExcavatorPlugin));
        app.add_systems(Startup, || {});
        app.world_mut().run_schedule(Startup);

        assert!(
            !app.world()
                .iter_entities()
                .any(|entity| entity.get::<Vehicle>().is_some())
        );
    }

    #[test]
    fn vehicle_plugin_initializes_spawn_requests_without_the_garage_menu() {
        let mut app = App::new();
        app.add_plugins(VehiclePlugin);

        assert!(
            app.world()
                .contains_resource::<Messages<VehicleSpawnRequested>>()
        );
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
        )
        .add_systems(
            FixedPostUpdate,
            hold_stationary_vehicle.after(PhysicsSystems::StepSimulation),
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
    fn empty_fuel_tank_prevents_vehicle_acceleration() {
        let (mut app, vehicle) = driving_app(2.0, true);
        app.world_mut()
            .get_mut::<VehicleConfigComponent>(vehicle)
            .unwrap()
            .0
            .fuel_type = Some("petrol".to_string());
        app.world_mut()
            .entity_mut(vehicle)
            .insert(crate::liquids::LiquidContainer::new(87.0).unwrap());
        app.world_mut()
            .entity_mut(vehicle)
            .insert(crate::fuel_bowser::VehicleFuelFillerAvailable);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);

        frames(&mut app, 60);

        let velocity = app.world().get::<LinearVelocity>(vehicle).unwrap().0;
        assert!(Vec2::new(velocity.x, velocity.z).length() < 0.1);
    }

    #[test]
    fn moving_vehicle_consumes_configured_fuel_when_it_has_a_filler() {
        let (mut app, vehicle) = driving_app(2.0, true);
        {
            let mut config = app
                .world_mut()
                .get_mut::<VehicleConfigComponent>(vehicle)
                .unwrap();
            config.0.fuel_type = Some("petrol".to_string());
            config.0.fuel_usage_l_per_100km = Some(12.8);
        }
        app.world_mut().entity_mut(vehicle).insert((
            vehicle_fuel_tank(Some(87.0), Some("petrol"), None)
                .unwrap()
                .unwrap(),
            crate::fuel_bowser::VehicleFuelFillerAvailable,
        ));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);

        frames(&mut app, 60);

        let fuel = app
            .world()
            .get::<crate::liquids::LiquidContainer>(vehicle)
            .unwrap()
            .amount_liters("petrol");
        assert!(fuel < 87.0);
        let velocity = app.world().get::<LinearVelocity>(vehicle).unwrap().0;
        assert!(Vec2::new(velocity.x, velocity.z).length() > 0.1);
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
            Vec3::new(2.0, 4.0, 4.0)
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
    fn restore_clearance_only_applies_to_driven_vehicles() {
        let saved_position = Vec3::new(2.0, 3.0, 4.0);
        assert_eq!(
            restored_vehicle_position(saved_position, true),
            Vec3::new(2.0, 4.0, 4.0)
        );
        assert_eq!(
            restored_vehicle_position(saved_position, false),
            saved_position
        );
    }

    #[test]
    fn vehicle_save_round_trip_handles_a_world_without_a_kei_truck() {
        let mut world = World::new();
        let saved = save_state(&world).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({
                "version": 2,
                "kei_truck": {"spawned": false},
                "vehicles": [],
            })
        );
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
                .kei_truck
                .unwrap()
                .position,
            Vec3::new(2.0, 3.0, 4.0)
        );
    }

    #[test]
    fn catalog_vehicle_saves_preserve_multiple_instances_and_player_owners() {
        let mut world = World::new();
        world.insert_resource(Driving::default());
        let tank = crate::liquids::LiquidContainer::from_value(
            &serde_json::json!({"contents_liters": {"petrol": 20.0}}),
            87.0,
        )
        .unwrap();
        world.spawn((
            VehicleInstance {
                instance_id: 7,
                definition_id: "ford_f150".to_string(),
                owner_player_id: 2,
            },
            Transform::from_xyz(12.0, 3.0, 4.0),
            LinearVelocity(Vec3::new(2.0, 0.0, 1.0)),
            AngularVelocity(Vec3::new(0.0, 0.5, 0.0)),
            tank.clone(),
        ));
        world.spawn((
            VehicleInstance {
                instance_id: 8,
                definition_id: "ford_f150".to_string(),
                owner_player_id: 3,
            },
            Transform::from_xyz(20.0, 5.0, 6.0),
            LinearVelocity(Vec3::ZERO),
            AngularVelocity(Vec3::ZERO),
        ));

        let saved = save_state(&world).unwrap();
        let mut restored = World::new();
        load_state(&mut restored, &saved).unwrap();
        let pending = &restored.resource::<PendingVehicleRestore>().instances;

        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].instance_id, 7);
        assert_eq!(pending[0].definition_id, "ford_f150");
        assert_eq!(pending[0].owner_player_id, 2);
        assert_eq!(pending[0].position, Vec3::new(12.0, 3.0, 4.0));
        assert_eq!(
            vehicle_fuel_tank(Some(87.0), Some("petrol"), pending[0].fuel_tank.as_ref()).unwrap(),
            Some(tank)
        );
        assert_eq!(pending[1].instance_id, 8);
        assert_eq!(pending[1].owner_player_id, 3);
        assert!(pending[1].fuel_tank.is_none());
    }

    fn frames(app: &mut App, count: usize) {
        for _ in 0..count {
            app.update();
        }
    }

    #[test]
    fn handbrake_stops_faster_and_locks_rear_wheels() {
        let brake_run = |handbrake: bool| {
            let (mut app, vehicle) = driving_app(2.0, true);
            frames(&mut app, 60);
            app.world_mut()
                .get_mut::<LinearVelocity>(vehicle)
                .unwrap()
                .0 = Vec3::new(0.0, 0.0, -10.0);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(if handbrake {
                    KeyCode::Space
                } else {
                    KeyCode::KeyS
                });
            frames(&mut app, 1);
            let rear_wheel_locked =
                app.world().get::<VehicleState>(vehicle).unwrap().wheel_slip[2].abs() > 5.0;
            frames(&mut app, 29);
            let speed = app
                .world()
                .get::<LinearVelocity>(vehicle)
                .unwrap()
                .0
                .length();
            (speed, rear_wheel_locked)
        };

        let (normal_braking_speed, _) = brake_run(false);
        let (handbrake_speed, rear_wheel_locked) = brake_run(true);
        assert!(
            handbrake_speed < normal_braking_speed,
            "handbrake speed {handbrake_speed} should be below normal braking speed {normal_braking_speed}"
        );
        assert!(rear_wheel_locked);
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
        assert!(
            state
                .contacts
                .iter()
                .flatten()
                .any(|contact| contact.load > 0.0 && contact.slip_speed.abs() > 0.5)
        );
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
    fn occupied_vehicle_holds_against_small_idle_drift() {
        let (mut app, vehicle) = driving_app(2.0, true);
        frames(&mut app, 120);
        assert!(
            app.world()
                .get::<VehicleState>(vehicle)
                .unwrap()
                .contacts
                .iter()
                .any(Option::is_some)
        );
        let start = app.world().get::<Transform>(vehicle).unwrap().translation;
        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::new(PARKING_HOLD_SPEED * 0.8, 0.0, 0.0);
        app.world_mut()
            .get_mut::<AngularVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::new(0.0, 0.2, 0.0);

        frames(&mut app, 60);

        let velocity = app.world().get::<LinearVelocity>(vehicle).unwrap().0;
        let angular_velocity = app.world().get::<AngularVelocity>(vehicle).unwrap().0;
        let end = app.world().get::<Transform>(vehicle).unwrap().translation;
        assert!(
            Vec2::new(velocity.x, velocity.z).length() < 1e-5,
            "{velocity:?}"
        );
        assert_eq!(angular_velocity, Vec3::ZERO);
        assert!(Vec2::new(end.x - start.x, end.z - start.z).length() < 0.05);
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
    fn ford_f150_runtime_definition_drives_model_alignment_and_physics() {
        let data_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("data")
            .join("vehicles3d");
        let catalog = crate::vehicle_definitions::load_vehicle_catalog(&data_root);
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        let definition = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "ford_f150")
            .expect("F-150 runtime definition");
        let config = VehicleConfig::from_definition(definition).unwrap();
        let model_config = config.model.as_ref().unwrap();
        assert_eq!(
            model_config.asset,
            "3D/vehicles/thunclejr_ford_f150_improved_v2.glb"
        );
        assert_eq!(model_config.wheelbase_m, 3.3969);
        assert_eq!(model_config.track_m, 1.5248);
        assert_eq!(model_config.wheel_radius_m, 0.3581);
        let dimensions = definition.dimensions.as_ref().unwrap();
        assert_eq!(dimensions.length_m, Some(5.3));
        assert_eq!(dimensions.width_m, Some(2.0));
        assert_eq!(dimensions.height_m, Some(1.9));
        assert_eq!(dimensions.wheelbase_m, Some(3.3969));
        let transform = defined_vehicle_model_transform(&config);
        assert!((transform.rotation * Vec3::Z + Vec3::Z).length() < 1e-5);
        assert_eq!(transform.scale, Vec3::ONE);
        let front_axle_z = transform.translation.z
            + (transform.rotation * Vec3::Z * model_config.front_axle_z_m).z;
        let rear_axle_z =
            transform.translation.z + (transform.rotation * Vec3::Z * model_config.rear_axle_z_m).z;
        assert!((front_axle_z + config.wheelbase * 0.5).abs() < 1e-3);
        assert!((rear_axle_z - config.wheelbase * 0.5).abs() < 1e-3);
        assert!((config.track - 1.5248).abs() < 1e-5);
        assert!((config.wheel_radius - 0.3581).abs() < 1e-6);
        assert!((config.wheelbase - 3.3969).abs() < 1e-5);
        assert!((config.mass - 1200.0).abs() < f32::EPSILON);
        assert!((config.rest_height - 0.85).abs() < f32::EPSILON);
        assert!((config.top_speed - 41.67).abs() < f32::EPSILON);
        assert!((config.acceleration - 3.5).abs() < f32::EPSILON);
        assert!((config.spring_frequency - 3.22).abs() < f32::EPSILON);
        assert!((config.spring_damping - 0.9).abs() < f32::EPSILON);
        assert!((config.tyre_grip - 0.85).abs() < f32::EPSILON);
        assert!((config.steering_degrees - 28.0).abs() < f32::EPSILON);
        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets")
            .join(&model_config.asset);
        assert!(
            model.is_file(),
            "missing vehicle model: {}",
            model.display()
        );
    }

    #[test]
    fn chevy_1995_pickup_uses_ford_handling_and_three_seats() {
        let data_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("data")
            .join("vehicles3d");
        let catalog = crate::vehicle_definitions::load_vehicle_catalog(&data_root);
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        let definition = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "chevy_1995_pickup")
            .expect("Chevrolet runtime definition");
        let config = VehicleConfig::from_definition(definition).unwrap();
        let runtime = definition.runtime.as_ref().unwrap();
        let seats = definition.seats.as_ref().unwrap();

        assert_eq!(seats.capacity, Some(3));
        assert_eq!(seats.seats.len(), 3);
        assert_eq!(
            runtime.model.asset,
            "3D/vehicles/thunclejr_chevy_1995_v1.glb"
        );
        assert_eq!(runtime.model.wheel_nodes[0], "front_left_tire");
        assert_eq!(
            runtime.model.rim_nodes[0].as_deref(),
            Some("front_left_rim")
        );
        assert!((config.wheelbase - 3.4767).abs() < 1e-4);
        assert!((config.track - 1.5987).abs() < 1e-4);
        assert!((config.wheel_radius - 0.3477).abs() < 1e-4);
        assert_eq!(config.rest_height, 0.85);
        assert_eq!(config.suspension_travel, 0.35);
        assert_eq!(config.top_speed, 41.67);
        assert_eq!(config.acceleration, 3.5);
        assert_eq!(config.spring_frequency, 3.22);

        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets")
            .join(&runtime.model.asset);
        assert!(
            model.is_file(),
            "missing vehicle model: {}",
            model.display()
        );
    }

    #[test]
    fn vehicle_model_wheel_names_map_to_physics_corners() {
        assert_eq!(wheel_index_from_name("wheel_fl", None), Some(0));
        assert_eq!(wheel_index_from_name("wheel_fr", None), Some(1));
        assert_eq!(wheel_index_from_name("wheel_rl", None), Some(2));
        assert_eq!(wheel_index_from_name("wheel_rr", None), Some(3));
        assert_eq!(wheel_index_from_name("tire_front_left", None), None);
        let data_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("data")
            .join("vehicles3d");
        let catalog = crate::vehicle_definitions::load_vehicle_catalog(&data_root);
        let model = &catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "ford_f150")
            .unwrap()
            .runtime
            .as_ref()
            .unwrap()
            .model;
        assert_eq!(
            wheel_index_from_name("front_left_tire", Some(model)),
            Some(0)
        );
        assert_eq!(
            wheel_index_from_name("front_left_rim", Some(model)),
            Some(0)
        );
        assert_eq!(
            wheel_index_from_name("front_right_tire", Some(model)),
            Some(1)
        );
        assert_eq!(
            wheel_index_from_name("front_right_rim", Some(model)),
            Some(1)
        );
        assert_eq!(
            wheel_index_from_name("rear_left_tire", Some(model)),
            Some(2)
        );
        assert_eq!(wheel_index_from_name("rear_left_rim", Some(model)), Some(2));
        assert_eq!(
            wheel_index_from_name("rear_right_tire", Some(model)),
            Some(3)
        );
        assert_eq!(
            wheel_index_from_name("rear_right_rim", Some(model)),
            Some(3)
        );
        assert_eq!(wheel_index_from_name("front_left_door", Some(model)), None);
        assert_eq!(wheel_index_from_name("tub", Some(model)), None);
    }

    #[test]
    fn model_local_transform_preserves_nested_asset_scale_and_orientation() {
        let parent = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0))
            .with_rotation(Quat::from_rotation_y(FRAC_PI_2))
            .with_scale(Vec3::splat(2.0));
        let child = Transform::from_translation(Vec3::Z);
        let composed = compose_model_transform_chain([parent, child]);

        assert!((composed.translation - Vec3::new(3.0, 2.0, 3.0)).length() < 1e-5);
        assert_eq!(composed.scale, Vec3::splat(2.0));
        assert!((composed.rotation * Vec3::Z - Vec3::X).length() < 1e-5);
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
