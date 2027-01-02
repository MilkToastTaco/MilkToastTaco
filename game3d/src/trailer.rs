//! Spawnable, towable Game3D trailers.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::multiplayer::{MultiplayerMessage, MultiplayerSession};
use crate::player::{Player, UiKeyboardBlocked};
use crate::terrain::{HeightSource, TerrainConfig};
use crate::vehicle::{ground_at, Driving, Vehicle, VehicleInstance};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const COUPLING_DISTANCE_M: f32 = 0.4;
const TRAILER_HITCH_NODE: &str = "trailer_attach_point";
const TRAILER_HITCH_TOPIC: &str = "trailer.toggle.request";
const TRAILER_SPAWN_TOPIC: &str = "trailer.spawn.request";
const TRAILER_STATE_TOPIC: &str = "trailer.state";
const TRAILER_SYNC_INTERVAL_S: f32 = 0.1;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TrailerDefinition {
    pub(crate) id: String,
    pub(crate) name: String,
    asset: String,
    hitch_node: String,
    wheel_nodes: [String; 4],
    rim_nodes: [String; 4],
    wheel_radius_m: f32,
    collider_width_m: f32,
    collider_height_m: f32,
    collider_length_m: f32,
    mass_kg: f32,
}

fn valid_network_state(state: &TrailerNetworkState) -> bool {
    state.instance_id > 0
        && !state.definition_id.trim().is_empty()
        && state.owner_player_id > 0
        && state.position.iter().all(|value| value.is_finite())
        && state.rotation.iter().all(|value| value.is_finite())
        && state
            .rotation
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            > 1e-8
        && state.linear_velocity.iter().all(|value| value.is_finite())
        && state.angular_velocity.iter().all(|value| value.is_finite())
        && state
            .truck_hitch_local
            .is_none_or(|values| values.iter().all(|value| value.is_finite()))
        && state
            .trailer_hitch_local
            .is_none_or(|values| values.iter().all(|value| value.is_finite()))
}

#[derive(Resource, Default)]
pub(crate) struct TrailerCatalog {
    definitions: Vec<TrailerDefinition>,
}

impl TrailerCatalog {
    fn load() -> Self {
        let path = crate::vehicle_definitions::find_vehicles3d_dir()
            .parent()
            .map(|data| data.join("trailers3d").join("trailers.xml"))
            .unwrap_or_else(|| PathBuf::from("data/trailers3d/trailers.xml"));
        let xml = match fs::read_to_string(&path) {
            Ok(xml) => xml,
            Err(error) => {
                crate::logging::warning(
                    "trailers",
                    &format!("Could not read {}: {error}", path.display()),
                );
                return Self::default();
            }
        };
        let document = match roxmltree::Document::parse(&xml) {
            Ok(document) => document,
            Err(error) => {
                crate::logging::warning(
                    "trailers",
                    &format!("Could not parse {}: {error}", path.display()),
                );
                return Self::default();
            }
        };
        let mut definitions = Vec::new();
        for node in document
            .root_element()
            .children()
            .filter(roxmltree::Node::is_element)
        {
            if !node.has_tag_name("trailer") {
                continue;
            }
            match parse_definition(node) {
                Ok(definition) => definitions.push(definition),
                Err(error) => crate::logging::warning("trailers", &error),
            }
        }
        Self { definitions }
    }

    pub(crate) fn definitions(&self) -> &[TrailerDefinition] {
        &self.definitions
    }
}

fn parse_definition(node: roxmltree::Node<'_, '_>) -> Result<TrailerDefinition, String> {
    let required = |key: &str| {
        node.attribute(key)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("trailer definition is missing {key}"))
    };
    let number = |key: &str, fallback: f32| {
        node.attribute(key)
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(fallback)
    };
    let wheel_nodes = parse_wheel_names(node, "wheel_nodes")?;
    let rim_nodes = parse_wheel_names(node, "rim_nodes")?;
    let asset = required("asset")?;
    if asset.starts_with('/') || asset.contains("..") {
        return Err(format!("trailer asset path is invalid: {asset}"));
    }
    Ok(TrailerDefinition {
        id: required("id")?,
        name: required("name")?,
        asset,
        hitch_node: required("hitch_node")?,
        wheel_nodes,
        rim_nodes,
        wheel_radius_m: number("wheel_radius_m", 0.25),
        collider_width_m: number("collider_width_m", 1.5),
        collider_height_m: number("collider_height_m", 0.65),
        collider_length_m: number("collider_length_m", 2.8),
        mass_kg: number("mass_kg", 350.0),
    })
}

fn parse_wheel_names(trailer: roxmltree::Node<'_, '_>, tag: &str) -> Result<[String; 4], String> {
    let Some(nodes) = trailer.children().find(|node| node.has_tag_name(tag)) else {
        return Err(format!("trailer definition is missing <{tag}>"));
    };
    let sides = ["front_left", "front_right", "rear_left", "rear_right"];
    let values = sides.map(|side| {
        nodes
            .attribute(side)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
    });
    if values.iter().any(Option::is_none) {
        return Err(format!(
            "trailer <{tag}> must name all four wheel positions"
        ));
    }
    Ok(values.map(|value| value.unwrap_or_default()))
}

#[derive(Component, Clone, Debug)]
struct TrailerInstance {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    attached_to: Option<u64>,
    truck_hitch_local: Option<Vec3>,
    trailer_hitch_local: Option<Vec3>,
    wheel_spin: f32,
    wheel_radius_m: f32,
}

#[derive(Component)]
struct TrailerWheelVisual {
    trailer: Entity,
    base_rotation: Quat,
}

#[derive(Resource, Default)]
struct NextTrailerId(u64);

#[derive(Resource, Default)]
struct PendingTrailerRestore(Vec<SavedTrailer>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedTrailer {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    position: [f32; 3],
    rotation: [f32; 4],
    linear_velocity: [f32; 3],
    angular_velocity: [f32; 3],
    attached_to: Option<u64>,
    truck_hitch_local: Option<[f32; 3]>,
    trailer_hitch_local: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TrailerNetworkState {
    instance_id: u64,
    definition_id: String,
    owner_player_id: u64,
    position: [f32; 3],
    rotation: [f32; 4],
    linear_velocity: [f32; 3],
    angular_velocity: [f32; 3],
    attached_to: Option<u64>,
    truck_hitch_local: Option<[f32; 3]>,
    trailer_hitch_local: Option<[f32; 3]>,
}

#[derive(Resource, Default)]
struct PendingTrailerNetworkStates(BTreeMap<u64, TrailerNetworkState>);

#[derive(Resource, Default)]
struct TrailerNetworkTimer(f32);

#[derive(Clone, Debug, Message)]
pub(crate) struct TrailerSpawnRequested {
    pub(crate) definition_id: String,
    pub(crate) owner_player_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, Message)]
struct TrailerCouplingRequest {
    vehicle_id: u64,
    trailer_id: u64,
    attach: bool,
    requester_id: Option<u64>,
}

pub(crate) struct TrailerPlugin;

impl Plugin for TrailerPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(TrailerCatalog::load())
            .init_resource::<NextTrailerId>()
            .init_resource::<PendingTrailerRestore>()
            .init_resource::<PendingTrailerNetworkStates>()
            .init_resource::<TrailerNetworkTimer>()
            .add_message::<TrailerSpawnRequested>()
            .add_message::<TrailerCouplingRequest>()
            .init_resource::<crate::command_console::CommandRegistry>()
            .add_systems(Startup, register_trailer_command)
            .add_systems(
                Update,
                (
                    read_trailer_network_messages,
                    spawn_trailers,
                    toggle_trailer_coupling,
                    apply_trailer_coupling_requests,
                    apply_trailer_network_states,
                    animate_trailer_wheels,
                    broadcast_trailer_states,
                ),
            )
            .add_systems(
                FixedPostUpdate,
                update_towed_trailers.after(PhysicsSystems::StepSimulation),
            );
    }
}

fn register_trailer_command(mut registry: ResMut<crate::command_console::CommandRegistry>) {
    if let Err(error) = registry.register(
        "trailer.spawn",
        "Spawn a trailer from the trailer catalog.",
        |world, arguments| {
            let [crate::command_console::CommandValue::String(id)] = arguments else {
                return Err("usage: trailer.spawn <trailer_id>".to_string());
            };
            let known = world
                .get_resource::<TrailerCatalog>()
                .is_some_and(|catalog| catalog.definitions().iter().any(|item| item.id == *id));
            if !known {
                return Err(format!("unknown trailer '{id}'"));
            }
            world.write_message(TrailerSpawnRequested {
                definition_id: id.clone(),
                owner_player_id: None,
            });
            Ok(format!("Requested a {id} trailer spawn."))
        },
    ) {
        crate::logging::warning(
            "commands",
            &format!("Could not register trailer.spawn: {error}"),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_trailers(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    catalog: Res<TrailerCatalog>,
    terrain: Res<TerrainConfig>,
    heights: Res<crate::maps::TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    players: Query<&Transform, With<Player>>,
    network_players: Query<(&crate::multiplayer::NetworkAvatar, &Transform)>,
    mut requests: MessageReader<TrailerSpawnRequested>,
    mut pending_restore: ResMut<PendingTrailerRestore>,
    mut next_id: ResMut<NextTrailerId>,
    session: Res<MultiplayerSession>,
    mut network_errors: Local<Option<String>>,
) {
    let mut requests = requests.read().cloned().collect::<Vec<_>>();
    if session.is_client() {
        for request in requests.drain(..) {
            if let Err(error) = session.send_to_host(
                TRAILER_SPAWN_TOPIC,
                &json!({ "definition_id": request.definition_id }),
            ) {
                if network_errors.as_deref() != Some(&error) {
                    crate::logging::warning(
                        "multiplayer",
                        &format!("Trailer spawn failed: {error}"),
                    );
                    *network_errors = Some(error);
                }
            }
        }
        pending_restore.0.clear();
        return;
    }

    enum SpawnJob {
        New(TrailerSpawnRequested),
        Restore(SavedTrailer),
    }
    let mut jobs = std::mem::take(&mut pending_restore.0)
        .into_iter()
        .map(SpawnJob::Restore)
        .collect::<Vec<_>>();
    jobs.extend(requests.drain(..).map(SpawnJob::New));
    let world_mode = world.as_ref().is_some_and(|settings| settings.enabled);
    let mut ordinal = 0usize;
    for job in jobs {
        let (id, saved, request_owner) = match job {
            SpawnJob::New(request) => (request.definition_id, None, request.owner_player_id),
            SpawnJob::Restore(saved) => (saved.definition_id.clone(), Some(saved), None),
        };
        let Some(definition) = catalog.definitions().iter().find(|item| item.id == id) else {
            crate::logging::warning(
                "trailers",
                &format!("Unknown saved or requested trailer '{id}'"),
            );
            continue;
        };
        let owner_player_id = saved.as_ref().map_or_else(
            || request_owner.unwrap_or_else(|| session.local_player_id()),
            |state| state.owner_player_id,
        );
        let player_position = if owner_player_id == session.local_player_id() {
            players.iter().next().map(|transform| transform.translation)
        } else {
            network_players
                .iter()
                .find(|(avatar, _)| avatar.player_id == owner_player_id)
                .map(|(_, transform)| transform.translation)
        }
        .unwrap_or(Vec3::ZERO);
        let instance_id = if let Some(saved) = &saved {
            next_id.0 = next_id.0.max(saved.instance_id);
            saved.instance_id
        } else {
            next_id.0 = next_id.0.saturating_add(1).max(1);
            next_id.0
        };
        let spawn = saved.as_ref().map_or_else(
            || {
                let x = player_position.x + 5.0 + ordinal as f32 * 2.0;
                let z = player_position.z;
                let point = Vec3::new(x, player_position.y, z);
                let ground = ground_at(point, &terrain, &heights, world_mode, chunks.as_deref())
                    .or_else(|| (!world_mode).then(|| heights.height(x, z)));
                ground.map(|y| Vec3::new(x, y + 0.05, z))
            },
            |saved| Some(Vec3::from_array(saved.position)),
        );
        let Some(position) = spawn else {
            crate::logging::warning(
                "trailers",
                "No loaded terrain under the trailer spawn point",
            );
            continue;
        };
        let rotation = saved.as_ref().map_or_else(
            || Quat::from_rotation_y(std::f32::consts::PI),
            |saved| Quat::from_array(saved.rotation).normalize(),
        );
        let velocity = saved
            .as_ref()
            .map_or(Vec3::ZERO, |saved| Vec3::from_array(saved.linear_velocity));
        let angular_velocity = saved
            .as_ref()
            .map_or(Vec3::ZERO, |saved| Vec3::from_array(saved.angular_velocity));
        let attached_to = saved.as_ref().and_then(|saved| saved.attached_to);
        let trailer = commands
            .spawn((
                TrailerInstance {
                    instance_id,
                    definition_id: definition.id.clone(),
                    owner_player_id,
                    attached_to,
                    truck_hitch_local: saved
                        .as_ref()
                        .and_then(|saved| saved.truck_hitch_local.map(Vec3::from_array)),
                    trailer_hitch_local: saved
                        .as_ref()
                        .and_then(|saved| saved.trailer_hitch_local.map(Vec3::from_array)),
                    wheel_spin: 0.0,
                    wheel_radius_m: definition.wheel_radius_m,
                },
                if attached_to.is_some() {
                    RigidBody::Kinematic
                } else {
                    RigidBody::Dynamic
                },
                LinearVelocity(velocity),
                AngularVelocity(angular_velocity),
                LinearDamping(0.2),
                AngularDamping(1.5),
                Transform::from_translation(position).with_rotation(rotation),
                Visibility::default(),
            ))
            .id();
        let scene = asset_server
            .load(bevy::gltf::GltfAssetLabel::Scene(0).from_asset(definition.asset.clone()));
        commands.entity(trailer).with_children(|parent| {
            parent.spawn((
                Collider::cuboid(
                    definition.collider_width_m,
                    definition.collider_height_m,
                    definition.collider_length_m,
                ),
                ColliderDensity(
                    definition.mass_kg
                        / (definition.collider_width_m
                            * definition.collider_height_m
                            * definition.collider_length_m),
                ),
                Transform::from_xyz(0.0, definition.collider_height_m * 0.5, 0.0),
            ));
            parent
                .spawn((WorldAssetRoot(scene), Transform::default()))
                .observe(bind_trailer_wheels);
        });
        ordinal += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_trailer_wheels(
    scene_ready: On<WorldInstanceReady>,
    mut commands: Commands,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    names: Query<&Name>,
    transforms: Query<&Transform>,
    trailers: Query<&TrailerInstance>,
    catalog: Res<TrailerCatalog>,
) {
    let Ok(parent) = parents.get(scene_ready.entity) else {
        return;
    };
    let trailer = parent.parent();
    let Ok(instance) = trailers.get(trailer) else {
        return;
    };
    let Some(definition) = catalog
        .definitions()
        .iter()
        .find(|item| item.id == instance.definition_id)
    else {
        return;
    };
    for entity in children.iter_descendants(scene_ready.entity) {
        let Ok(name) = names.get(entity) else {
            continue;
        };
        if definition
            .wheel_nodes
            .iter()
            .chain(definition.rim_nodes.iter())
            .any(|wheel| wheel == name.as_str())
        {
            if let Ok(transform) = transforms.get(entity) {
                commands.entity(entity).insert(TrailerWheelVisual {
                    trailer,
                    base_rotation: transform.rotation,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_trailer_coupling(
    keys: Res<ButtonInput<KeyCode>>,
    keyboard_blocked: Res<UiKeyboardBlocked>,
    driving: Res<Driving>,
    session: Res<MultiplayerSession>,
    vehicles: Query<(&VehicleInstance, &Transform), With<Vehicle>>,
    trailers: Query<(Entity, &TrailerInstance, &Transform)>,
    catalog: Res<TrailerCatalog>,
    children: Query<&Children>,
    names: Query<&Name>,
    parents: Query<&ChildOf>,
    transforms: Query<&Transform>,
    mut requests: MessageWriter<TrailerCouplingRequest>,
    mut errors: Local<Option<String>>,
) {
    if !keys.just_pressed(KeyCode::KeyG) || keyboard_blocked.0 {
        return;
    }
    let Some(vehicle_entity) = driving.vehicle else {
        return;
    };
    let Ok((vehicle, vehicle_transform)) = vehicles.get(vehicle_entity) else {
        return;
    };
    if let Some((_, trailer, _)) = trailers
        .iter()
        .find(|(_, trailer, _)| trailer.attached_to == Some(vehicle.instance_id))
    {
        if session.is_client() {
            if let Err(error) = session.send_to_host(
                TRAILER_HITCH_TOPIC,
                &json!({
                    "vehicle_id": vehicle.instance_id,
                    "trailer_id": trailer.instance_id,
                    "attach": false
                }),
            ) {
                if errors.as_deref() != Some(&error) {
                    crate::logging::warning(
                        "multiplayer",
                        &format!("Could not detach trailer: {error}"),
                    );
                    *errors = Some(error);
                }
            }
        } else {
            requests.write(TrailerCouplingRequest {
                vehicle_id: vehicle.instance_id,
                trailer_id: trailer.instance_id,
                attach: false,
                requester_id: None,
            });
        }
        return;
    }
    let Some(vehicle_hitch) = find_named_local(
        vehicle_entity,
        TRAILER_HITCH_NODE,
        &children,
        &names,
        &parents,
        &transforms,
    ) else {
        return;
    };
    let closest = trailers
        .iter()
        .filter(|(_, trailer, _)| trailer.attached_to.is_none())
        .filter_map(|(entity, trailer, trailer_transform)| {
            let definition = catalog
                .definitions()
                .iter()
                .find(|definition| definition.id == trailer.definition_id)?;
            let hitch = find_named_local(
                entity,
                &definition.hitch_node,
                &children,
                &names,
                &parents,
                &transforms,
            )?;
            let world_vehicle_hitch =
                vehicle_transform.translation + vehicle_transform.rotation * vehicle_hitch;
            let world_trailer_hitch =
                trailer_transform.translation + trailer_transform.rotation * hitch;
            let distance = world_vehicle_hitch.distance(world_trailer_hitch);
            hitch_points_are_close(world_vehicle_hitch, world_trailer_hitch)
                .then_some((distance, trailer.instance_id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, trailer_id)) = closest else {
        return;
    };
    if session.is_client() {
        if let Err(error) = session.send_to_host(
            TRAILER_HITCH_TOPIC,
            &json!({
                "vehicle_id": vehicle.instance_id,
                "trailer_id": trailer_id,
                "attach": true
            }),
        ) {
            if errors.as_deref() != Some(&error) {
                crate::logging::warning(
                    "multiplayer",
                    &format!("Could not attach trailer: {error}"),
                );
                *errors = Some(error);
            }
        }
    } else {
        requests.write(TrailerCouplingRequest {
            vehicle_id: vehicle.instance_id,
            trailer_id,
            attach: true,
            requester_id: None,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_trailer_coupling_requests(
    mut commands: Commands,
    mut requests: MessageReader<TrailerCouplingRequest>,
    mut trailers: Query<(Entity, &mut TrailerInstance, &Transform)>,
    vehicles: Query<
        (
            Entity,
            &VehicleInstance,
            &Transform,
            Option<&crate::vehicle::NetworkVehicleDriver>,
        ),
        With<Vehicle>,
    >,
    children: Query<&Children>,
    names: Query<&Name>,
    parents: Query<&ChildOf>,
    transforms: Query<&Transform>,
    catalog: Res<TrailerCatalog>,
    session: Res<MultiplayerSession>,
    driving: Res<Driving>,
) {
    for request in requests.read() {
        let Some((vehicle_entity, vehicle, vehicle_transform, network_driver)) = vehicles
            .iter()
            .find(|(_, instance, _, _)| instance.instance_id == request.vehicle_id)
        else {
            continue;
        };
        let Some((trailer_entity, mut trailer, trailer_transform)) = trailers
            .iter_mut()
            .find(|(_, instance, _)| instance.instance_id == request.trailer_id)
        else {
            continue;
        };
        if !session.is_authoritative() {
            continue;
        }
        if let Some(requester_id) = request.requester_id {
            if network_driver.is_none_or(|driver| driver.player_id != requester_id) {
                continue;
            }
        } else if session.is_host()
            && driving.vehicle != Some(vehicle_entity)
            && network_driver.is_some()
        {
            continue;
        }
        if !request.attach {
            if trailer.attached_to == Some(vehicle.instance_id) {
                trailer.attached_to = None;
                trailer.truck_hitch_local = None;
                trailer.trailer_hitch_local = None;
                commands.entity(trailer_entity).insert(RigidBody::Dynamic);
            }
            continue;
        }
        if trailer.attached_to.is_some() {
            continue;
        }
        let Some(definition) = catalog
            .definitions()
            .iter()
            .find(|definition| definition.id == trailer.definition_id)
        else {
            continue;
        };
        let Some(truck_hitch) = find_named_local(
            vehicle_entity,
            TRAILER_HITCH_NODE,
            &children,
            &names,
            &parents,
            &transforms,
        ) else {
            continue;
        };
        let Some(trailer_hitch) = find_named_local(
            trailer_entity,
            &definition.hitch_node,
            &children,
            &names,
            &parents,
            &transforms,
        ) else {
            continue;
        };
        let truck_world = vehicle_transform.translation + vehicle_transform.rotation * truck_hitch;
        let trailer_world =
            trailer_transform.translation + trailer_transform.rotation * trailer_hitch;
        if !hitch_points_are_close(truck_world, trailer_world) {
            continue;
        }
        trailer.attached_to = Some(vehicle.instance_id);
        trailer.truck_hitch_local = Some(truck_hitch);
        trailer.trailer_hitch_local = Some(trailer_hitch);
        commands.entity(trailer_entity).insert(RigidBody::Kinematic);
    }
}

#[allow(clippy::type_complexity)]
fn update_towed_trailers(
    time: Res<Time<Fixed>>,
    session: Res<MultiplayerSession>,
    mut commands: Commands,
    vehicles: Query<
        (&VehicleInstance, &Transform, &LinearVelocity),
        (With<Vehicle>, Without<TrailerInstance>),
    >,
    mut trailers: Query<(
        Entity,
        &mut TrailerInstance,
        &mut Transform,
        &mut LinearVelocity,
        &mut AngularVelocity,
    )>,
) {
    if session.is_client() {
        return;
    }
    let dt = time.delta_secs().max(0.0001);
    for (entity, mut trailer, mut transform, mut velocity, mut angular_velocity) in &mut trailers {
        if trailer.attached_to.is_none() {
            trailer.wheel_spin +=
                velocity.0.dot(transform.rotation * Vec3::NEG_Z) * dt / trailer.wheel_radius_m;
            continue;
        }
        let Some(vehicle_id) = trailer.attached_to else {
            continue;
        };
        let Some((_, vehicle_transform, vehicle_velocity)) = vehicles
            .iter()
            .find(|(vehicle, _, _)| vehicle.instance_id == vehicle_id)
        else {
            trailer.attached_to = None;
            trailer.truck_hitch_local = None;
            trailer.trailer_hitch_local = None;
            commands.entity(entity).insert(RigidBody::Dynamic);
            continue;
        };
        let (Some(truck_hitch), Some(trailer_hitch)) =
            (trailer.truck_hitch_local, trailer.trailer_hitch_local)
        else {
            continue;
        };
        let target_yaw =
            vehicle_transform.rotation.to_euler(EulerRot::YXZ).0 + std::f32::consts::PI;
        let current_yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
        let blend = (dt * (1.0 + vehicle_velocity.0.length() * 0.35)).clamp(0.0, 1.0);
        let yaw_delta = shortest_angle_delta(current_yaw, target_yaw) * blend;
        let next_rotation = Quat::from_rotation_y(current_yaw + yaw_delta);
        let hitch_world = vehicle_transform.translation + vehicle_transform.rotation * truck_hitch;
        let next_position = trailer_root_for_hitch(hitch_world, next_rotation, trailer_hitch);
        velocity.0 = (next_position - transform.translation) / dt;
        angular_velocity.0 = Vec3::Y * (yaw_delta / dt);
        transform.translation = next_position;
        transform.rotation = next_rotation;
        trailer.wheel_spin +=
            velocity.0.dot(next_rotation * Vec3::NEG_Z) * dt / trailer.wheel_radius_m;
    }
}

fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

fn hitch_points_are_close(first: Vec3, second: Vec3) -> bool {
    first.distance_squared(second) <= COUPLING_DISTANCE_M * COUPLING_DISTANCE_M
}

fn trailer_root_for_hitch(hitch_world: Vec3, trailer_rotation: Quat, local_hitch: Vec3) -> Vec3 {
    hitch_world - trailer_rotation * local_hitch
}

fn animate_trailer_wheels(
    trailers: Query<&TrailerInstance>,
    mut wheels: Query<(&TrailerWheelVisual, &mut Transform)>,
) {
    for (wheel, mut transform) in &mut wheels {
        let Ok(trailer) = trailers.get(wheel.trailer) else {
            continue;
        };
        transform.rotation = wheel.base_rotation * Quat::from_rotation_x(trailer.wheel_spin);
    }
}

fn read_trailer_network_messages(
    mut incoming: MessageReader<MultiplayerMessage>,
    session: Res<MultiplayerSession>,
    catalog: Res<TrailerCatalog>,
    vehicles: Query<
        (
            &VehicleInstance,
            Option<&crate::vehicle::NetworkVehicleDriver>,
        ),
        With<Vehicle>,
    >,
    mut spawns: MessageWriter<TrailerSpawnRequested>,
    mut couplings: MessageWriter<TrailerCouplingRequest>,
    mut states: ResMut<PendingTrailerNetworkStates>,
) {
    for message in incoming.read() {
        if session.is_host() && message.topic == TRAILER_SPAWN_TOPIC {
            let Some(id) = message.payload.get("definition_id").and_then(Value::as_str) else {
                continue;
            };
            if catalog
                .definitions()
                .iter()
                .any(|definition| definition.id == id)
            {
                spawns.write(TrailerSpawnRequested {
                    definition_id: id.to_string(),
                    owner_player_id: Some(message.from_player_id),
                });
            }
        } else if session.is_host() && message.topic == TRAILER_HITCH_TOPIC {
            let Some(vehicle_id) = message.payload.get("vehicle_id").and_then(Value::as_u64) else {
                continue;
            };
            let Some(trailer_id) = message.payload.get("trailer_id").and_then(Value::as_u64) else {
                continue;
            };
            let attached_driver = vehicles.iter().any(|(vehicle, driver)| {
                vehicle.instance_id == vehicle_id
                    && driver.is_some_and(|driver| driver.player_id == message.from_player_id)
            });
            if attached_driver {
                couplings.write(TrailerCouplingRequest {
                    vehicle_id,
                    trailer_id,
                    attach: message.payload.get("attach").and_then(Value::as_bool) == Some(true),
                    requester_id: Some(message.from_player_id),
                });
            }
        } else if session.is_client()
            && message.from_player_id == 1
            && message.topic == TRAILER_STATE_TOPIC
        {
            if let Ok(snapshot) =
                serde_json::from_value::<Vec<TrailerNetworkState>>(message.payload.clone())
            {
                for state in snapshot {
                    if valid_network_state(&state) {
                        states.0.insert(state.instance_id, state);
                    }
                }
            }
        }
    }
}

fn apply_trailer_network_states(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    catalog: Res<TrailerCatalog>,
    session: Res<MultiplayerSession>,
    mut states: ResMut<PendingTrailerNetworkStates>,
    mut trailers: Query<(
        Entity,
        &mut TrailerInstance,
        &mut Transform,
        &mut LinearVelocity,
        &mut AngularVelocity,
    )>,
) {
    if !session.is_client() {
        states.0.clear();
        return;
    }
    for (id, state) in std::mem::take(&mut states.0) {
        let Some(definition) = catalog
            .definitions()
            .iter()
            .find(|definition| definition.id == state.definition_id)
        else {
            continue;
        };
        if let Some((_, mut trailer, mut transform, mut velocity, mut angular_velocity)) = trailers
            .iter_mut()
            .find(|(_, instance, ..)| instance.instance_id == id)
        {
            transform.translation = Vec3::from_array(state.position);
            transform.rotation = Quat::from_array(state.rotation).normalize();
            velocity.0 = Vec3::from_array(state.linear_velocity);
            angular_velocity.0 = Vec3::from_array(state.angular_velocity);
            trailer.attached_to = state.attached_to;
            trailer.truck_hitch_local = state.truck_hitch_local.map(Vec3::from_array);
            trailer.trailer_hitch_local = state.trailer_hitch_local.map(Vec3::from_array);
            continue;
        }
        let position = Vec3::from_array(state.position);
        let rotation = Quat::from_array(state.rotation).normalize();
        let trailer_entity = commands
            .spawn((
                TrailerInstance {
                    instance_id: id,
                    definition_id: definition.id.clone(),
                    owner_player_id: state.owner_player_id,
                    attached_to: state.attached_to,
                    truck_hitch_local: state.truck_hitch_local.map(Vec3::from_array),
                    trailer_hitch_local: state.trailer_hitch_local.map(Vec3::from_array),
                    wheel_spin: 0.0,
                    wheel_radius_m: definition.wheel_radius_m,
                },
                RigidBody::Kinematic,
                LinearVelocity(Vec3::from_array(state.linear_velocity)),
                AngularVelocity(Vec3::from_array(state.angular_velocity)),
                Transform::from_translation(position).with_rotation(rotation),
                Visibility::default(),
            ))
            .id();
        let scene = asset_server
            .load(bevy::gltf::GltfAssetLabel::Scene(0).from_asset(definition.asset.clone()));
        commands.entity(trailer_entity).with_children(|parent| {
            parent.spawn((
                Collider::cuboid(
                    definition.collider_width_m,
                    definition.collider_height_m,
                    definition.collider_length_m,
                ),
                Transform::from_xyz(0.0, definition.collider_height_m * 0.5, 0.0),
            ));
            parent
                .spawn((WorldAssetRoot(scene), Transform::default()))
                .observe(bind_trailer_wheels);
        });
    }
}

fn broadcast_trailer_states(
    time: Res<Time>,
    session: Res<MultiplayerSession>,
    mut timer: ResMut<TrailerNetworkTimer>,
    trailers: Query<(
        &TrailerInstance,
        &Transform,
        &LinearVelocity,
        &AngularVelocity,
    )>,
) {
    if !session.is_host() {
        timer.0 = 0.0;
        return;
    }
    timer.0 += time.delta_secs().max(0.0);
    if timer.0 < TRAILER_SYNC_INTERVAL_S {
        return;
    }
    timer.0 = 0.0;
    let snapshot = trailers
        .iter()
        .map(
            |(trailer, transform, velocity, angular_velocity)| TrailerNetworkState {
                instance_id: trailer.instance_id,
                definition_id: trailer.definition_id.clone(),
                owner_player_id: trailer.owner_player_id,
                position: transform.translation.to_array(),
                rotation: transform.rotation.to_array(),
                linear_velocity: velocity.0.to_array(),
                angular_velocity: angular_velocity.0.to_array(),
                attached_to: trailer.attached_to,
                truck_hitch_local: trailer.truck_hitch_local.map(|value| value.to_array()),
                trailer_hitch_local: trailer.trailer_hitch_local.map(|value| value.to_array()),
            },
        )
        .collect::<Vec<_>>();
    if let Err(error) = session.broadcast_gameplay(TRAILER_STATE_TOPIC, &snapshot) {
        crate::logging::warning(
            "multiplayer",
            &format!("Could not synchronize trailers: {error}"),
        );
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let mut trailers = Vec::new();
    for entity in world.iter_entities() {
        let Some(instance) = entity.get::<TrailerInstance>() else {
            continue;
        };
        let transform = entity
            .get::<Transform>()
            .ok_or_else(|| format!("trailer {} has no transform", instance.instance_id))?;
        let velocity = entity
            .get::<LinearVelocity>()
            .ok_or_else(|| format!("trailer {} has no linear velocity", instance.instance_id))?;
        let angular_velocity = entity
            .get::<AngularVelocity>()
            .ok_or_else(|| format!("trailer {} has no angular velocity", instance.instance_id))?;
        trailers.push(SavedTrailer {
            instance_id: instance.instance_id,
            definition_id: instance.definition_id.clone(),
            owner_player_id: instance.owner_player_id,
            position: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            linear_velocity: velocity.0.to_array(),
            angular_velocity: angular_velocity.0.to_array(),
            attached_to: instance.attached_to,
            truck_hitch_local: instance.truck_hitch_local.map(|value| value.to_array()),
            trailer_hitch_local: instance.trailer_hitch_local.map(|value| value.to_array()),
        });
    }
    trailers.sort_by_key(|trailer| trailer.instance_id);
    serde_json::to_value(trailers).map_err(|error| format!("could not encode trailers: {error}"))
}

pub(crate) fn load_state(world: &mut World, value: &Value) -> Result<(), String> {
    let trailers: Vec<SavedTrailer> = serde_json::from_value(value.clone())
        .map_err(|error| format!("could not read saved trailers: {error}"))?;
    let mut ids = std::collections::BTreeSet::new();
    for trailer in &trailers {
        if trailer.instance_id == 0
            || trailer.definition_id.trim().is_empty()
            || trailer.owner_player_id == 0
            || !ids.insert(trailer.instance_id)
            || trailer.position.iter().any(|value| !value.is_finite())
            || trailer.rotation.iter().any(|value| !value.is_finite())
            || trailer
                .rotation
                .iter()
                .map(|value| value * value)
                .sum::<f32>()
                <= 1e-8
            || trailer
                .linear_velocity
                .iter()
                .any(|value| !value.is_finite())
            || trailer
                .angular_velocity
                .iter()
                .any(|value| !value.is_finite())
            || trailer
                .truck_hitch_local
                .is_some_and(|values| values.iter().any(|value| !value.is_finite()))
            || trailer
                .trailer_hitch_local
                .is_some_and(|values| values.iter().any(|value| !value.is_finite()))
        {
            return Err("saved trailer data is invalid or duplicated".to_string());
        }
    }
    for entity in world
        .iter_entities()
        .filter(|entity| entity.contains::<TrailerInstance>())
        .map(|entity| entity.id())
        .collect::<Vec<_>>()
    {
        world.despawn(entity);
    }
    let pending = world
        .get_resource_mut::<PendingTrailerRestore>()
        .ok_or_else(|| "trailer restore queue is not initialized".to_string())?;
    pending.into_inner().0 = trailers;
    Ok(())
}

fn find_named_local(
    root: Entity,
    name: &str,
    children: &Query<&Children>,
    names: &Query<&Name>,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform>,
) -> Option<Vec3> {
    children
        .iter_descendants(root)
        .find(|entity| {
            names
                .get(*entity)
                .is_ok_and(|candidate| candidate.as_str() == name)
        })
        .and_then(|entity| local_transform(entity, root, parents, transforms))
        .map(|transform| transform.translation)
}

fn local_transform(
    entity: Entity,
    root: Entity,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform>,
) -> Option<Transform> {
    let mut chain = Vec::new();
    let mut current = entity;
    while current != root {
        chain.push(*transforms.get(current).ok()?);
        current = parents.get(current).ok()?.parent();
    }
    chain.reverse();
    Some(
        chain
            .into_iter()
            .fold(Transform::IDENTITY, |parent, local| Transform {
                translation: parent.translation
                    + parent.rotation * (parent.scale * local.translation),
                rotation: parent.rotation * local.rotation,
                scale: parent.scale * local.scale,
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_trailer_definition_loads_named_tandem_wheels() {
        let xml = r#"<trailers><trailer id="test" name="Test" asset="trailer.glb"
            hitch_node="attach_point">
            <wheel_nodes front_left="fl_tire" front_right="fr_tire"
                rear_left="rl_tire" rear_right="rr_tire" />
            <rim_nodes front_left="fl_rim" front_right="fr_rim"
                rear_left="rl_rim" rear_right="rr_rim" />
        </trailer></trailers>"#;
        let document = roxmltree::Document::parse(xml).unwrap();
        let definition =
            parse_definition(document.root_element().first_element_child().unwrap()).unwrap();
        assert_eq!(definition.hitch_node, "attach_point");
        assert_eq!(definition.wheel_nodes[2], "rl_tire");
        assert_eq!(definition.rim_nodes[3], "rr_rim");
    }

    #[test]
    fn built_in_trailer_catalog_loads_the_shipped_asset() {
        let catalog = TrailerCatalog::load();
        let trailer = catalog
            .definitions()
            .iter()
            .find(|trailer| trailer.id == "little_trailer")
            .expect("built-in trailer definition should load");
        assert_eq!(
            trailer.asset,
            "3D/vehicles/trailers/mtt_little_trailer_1.glb"
        );
        assert_eq!(trailer.wheel_nodes.len(), 4);
        assert_eq!(trailer.rim_nodes.len(), 4);
    }

    #[test]
    fn shortest_yaw_delta_crosses_the_wrap_boundary() {
        let delta = shortest_angle_delta(3.1, -3.1);
        assert!(delta > 0.0 && delta < 0.1);
    }

    #[test]
    fn hitch_alignment_keeps_the_authored_points_together() {
        let hitch = Vec3::new(2.0, 1.0, -3.0);
        let local_hitch = Vec3::new(0.0, 0.4, 2.9);
        let rotation = Quat::from_rotation_y(1.1);
        let root = trailer_root_for_hitch(hitch, rotation, local_hitch);
        assert!((root + rotation * local_hitch).distance(hitch) < 1e-5);
    }

    #[test]
    fn coupling_uses_the_point_distance_threshold() {
        assert!(hitch_points_are_close(
            Vec3::ZERO,
            Vec3::new(0.399, 0.0, 0.0)
        ));
        assert!(hitch_points_are_close(Vec3::ZERO, Vec3::new(0.4, 0.0, 0.0)));
        assert!(!hitch_points_are_close(
            Vec3::ZERO,
            Vec3::new(0.401, 0.0, 0.0)
        ));
    }
}
