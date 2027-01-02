//! Spawnable, towable Game3D trailers.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use avian3d::prelude::*;
use bevy::ecs::query::QueryFilter;
use bevy::ecs::schedule::ApplyDeferred;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::multiplayer::{MultiplayerMessage, MultiplayerSession};
use crate::player::{Player, UiKeyboardBlocked};
use crate::terrain::{HeightSource, TerrainConfig};
use crate::vehicle::{
    ground_at, suspension_spring_force, Driving, NetworkVehicleDriver, Vehicle, VehicleInstance,
};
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
    suspension_rest_length_m: f32,
    suspension_travel_m: f32,
    spring_frequency_hz: f32,
    damping_ratio: f32,
    lateral_grip: f32,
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
        && state.wheel_spin.is_finite()
        && state
            .wheel_lengths
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 10.0)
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
    let section_number = |section: &str, key: &str, fallback: f32, min: f32, max: f32| {
        node.children()
            .find(|child| child.has_tag_name(section))
            .and_then(|child| child.attribute(key))
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && (*value >= min && *value <= max))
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
        suspension_rest_length_m: section_number("suspension", "rest_length_m", 0.38, 0.05, 2.0),
        suspension_travel_m: section_number("suspension", "travel_m", 0.35, 0.05, 2.0),
        spring_frequency_hz: section_number("suspension", "spring_frequency_hz", 3.5, 0.5, 6.0),
        damping_ratio: section_number("suspension", "damping_ratio", 0.9, 0.1, 2.0),
        lateral_grip: section_number("handling", "lateral_grip", 1.2, 0.1, 3.0),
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
    wheel_mounts: Option<[Vec3; 4]>,
    wheel_lengths: [f32; 4],
    joint_entity: Option<Entity>,
}

#[derive(Component)]
struct TrailerWheelVisual {
    trailer: Entity,
    wheel_index: usize,
    travel_m: f32,
    base_translation: Vec3,
    base_rotation: Quat,
    local_up: Vec3,
}

#[derive(Component, Clone, Copy)]
struct TrailerCollider(Entity);

#[derive(Component)]
struct TrailerCouplingJoint {
    trailer: Entity,
    vehicle: Entity,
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
    #[serde(default)]
    wheel_spin: f32,
    #[serde(default)]
    wheel_lengths: [f32; 4],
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

type TrailerCouplingVehicleQueryData<'w> = (
    Entity,
    &'w VehicleInstance,
    &'w Transform,
    &'w LinearVelocity,
    &'w AngularVelocity,
    Option<&'w NetworkVehicleDriver>,
);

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
                (sync_trailer_joints, ApplyDeferred)
                    .chain()
                    .before(PhysicsSystems::Prepare),
            )
            .add_systems(
                FixedPostUpdate,
                simulate_trailer_suspension
                    .after(PhysicsSystems::Prepare)
                    .before(PhysicsSystems::StepSimulation),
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
                    wheel_mounts: None,
                    wheel_lengths: [definition.suspension_rest_length_m; 4],
                    joint_entity: None,
                },
                RigidBody::Dynamic,
                LinearVelocity(velocity),
                AngularVelocity(angular_velocity),
                LinearDamping(0.03),
                AngularDamping(0.8),
                Transform::from_translation(position).with_rotation(rotation),
                Visibility::default(),
            ))
            .id();
        let scene = asset_server
            .load(bevy::gltf::GltfAssetLabel::Scene(0).from_asset(definition.asset.clone()));
        let mut collider_entity = None;
        commands.entity(trailer).with_children(|parent| {
            collider_entity = Some(
                parent
                    .spawn((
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
                    ))
                    .id(),
            );
            parent
                .spawn((WorldAssetRoot(scene), Transform::default()))
                .observe(bind_trailer_wheels);
        });
        if let Some(collider_entity) = collider_entity {
            commands
                .entity(trailer)
                .insert(TrailerCollider(collider_entity));
        }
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
    mut trailers: Query<&mut TrailerInstance>,
    catalog: Res<TrailerCatalog>,
) {
    let Ok(parent) = parents.get(scene_ready.entity) else {
        return;
    };
    let trailer = parent.parent();
    let Ok(mut instance) = trailers.get_mut(trailer) else {
        return;
    };
    let Some(definition) = catalog
        .definitions()
        .iter()
        .find(|item| item.id == instance.definition_id)
    else {
        return;
    };
    let wheel_mounts = std::array::from_fn(|index| {
        let wheel_name = &definition.wheel_nodes[index];
        children
            .iter_descendants(scene_ready.entity)
            .find(|entity| {
                names
                    .get(*entity)
                    .is_ok_and(|name| name.as_str() == wheel_name)
            })
            .and_then(|entity| local_transform(entity, trailer, &parents, &transforms))
            .map(|transform| transform.translation)
    });
    if wheel_mounts.iter().any(Option::is_none) {
        crate::logging::warning(
            "trailers",
            &format!(
                "Trailer '{}' is missing one or more named wheel nodes; suspension is disabled",
                instance.definition_id
            ),
        );
        instance.wheel_mounts = None;
    } else {
        instance.wheel_mounts = Some(wheel_mounts.map(|mount| mount.unwrap_or(Vec3::ZERO)));
    }

    for entity in children.iter_descendants(scene_ready.entity) {
        let Ok(name) = names.get(entity) else {
            continue;
        };
        let wheel_index = definition
            .wheel_nodes
            .iter()
            .position(|wheel| wheel == name.as_str())
            .or_else(|| {
                definition
                    .rim_nodes
                    .iter()
                    .position(|rim| rim == name.as_str())
            });
        let Some(wheel_index) = wheel_index else {
            continue;
        };
        let Ok(transform) = transforms.get(entity) else {
            continue;
        };
        let parent_transform = parents
            .get(entity)
            .ok()
            .and_then(|parent| local_transform(parent.parent(), trailer, &parents, &transforms))
            .unwrap_or(Transform::IDENTITY);
        let local_up =
            parent_transform.rotation.inverse() * Vec3::Y * parent_transform.scale.recip();
        commands.entity(entity).insert(TrailerWheelVisual {
            trailer,
            wheel_index,
            travel_m: definition.suspension_travel_m,
            base_translation: transform.translation,
            base_rotation: transform.rotation,
            local_up,
        });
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
    mut trailers: Query<
        (
            Entity,
            &mut TrailerInstance,
            &mut Transform,
            &mut LinearVelocity,
            &mut AngularVelocity,
        ),
        Without<Vehicle>,
    >,
    vehicles: Query<TrailerCouplingVehicleQueryData<'_>, With<Vehicle>>,
    children: Query<&Children>,
    names: Query<&Name>,
    parents: Query<&ChildOf>,
    transforms: Query<&Transform, (Without<Vehicle>, Without<TrailerInstance>)>,
    catalog: Res<TrailerCatalog>,
    session: Res<MultiplayerSession>,
    driving: Res<Driving>,
) {
    for request in requests.read() {
        let Some((
            vehicle_entity,
            vehicle,
            vehicle_transform,
            vehicle_velocity,
            vehicle_angular_velocity,
            network_driver,
        )) = vehicles
            .iter()
            .find(|(_, instance, ..)| instance.instance_id == request.vehicle_id)
        else {
            continue;
        };
        let Some((
            trailer_entity,
            mut trailer,
            mut trailer_transform,
            mut trailer_velocity,
            mut trailer_angular_velocity,
        )) = trailers
            .iter_mut()
            .find(|(_, instance, ..)| instance.instance_id == request.trailer_id)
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
                commands.entity(trailer_entity).remove::<Sleeping>();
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
        let next_position =
            trailer_root_for_hitch(truck_world, trailer_transform.rotation, trailer_hitch);
        trailer.attached_to = Some(vehicle.instance_id);
        trailer.truck_hitch_local = Some(truck_hitch);
        trailer.trailer_hitch_local = Some(trailer_hitch);
        trailer_transform.translation = next_position;
        trailer_velocity.0 = vehicle_velocity.0
            + vehicle_angular_velocity
                .0
                .cross(truck_world - vehicle_transform.translation);
        trailer_angular_velocity.0 = vehicle_angular_velocity.0;
        commands
            .entity(trailer_entity)
            .insert(RigidBody::Dynamic)
            .remove::<Sleeping>();
    }
}

// Keep each hitch physically constrained without colliding the overlapping bodies.
fn sync_trailer_joints(
    mut commands: Commands,
    session: Res<MultiplayerSession>,
    vehicles: Query<(Entity, &VehicleInstance), With<Vehicle>>,
    mut trailers: Query<(Entity, &mut TrailerInstance), Without<Vehicle>>,
    joints: Query<&TrailerCouplingJoint>,
) {
    if session.is_client() {
        return;
    }

    for (entity, mut trailer) in &mut trailers {
        let Some(vehicle_id) = trailer.attached_to else {
            if let Some(joint) = trailer.joint_entity.take() {
                if joints.get(joint).is_ok() {
                    commands.entity(joint).despawn();
                }
            }
            continue;
        };
        let Some((vehicle_entity, _)) = vehicles
            .iter()
            .find(|(_, vehicle)| vehicle.instance_id == vehicle_id)
        else {
            if let Some(joint) = trailer.joint_entity.take() {
                if joints.get(joint).is_ok() {
                    commands.entity(joint).despawn();
                }
            }
            trailer.attached_to = None;
            trailer.truck_hitch_local = None;
            trailer.trailer_hitch_local = None;
            commands.entity(entity).insert(RigidBody::Dynamic);
            continue;
        };
        let (Some(truck_hitch), Some(trailer_hitch)) =
            (trailer.truck_hitch_local, trailer.trailer_hitch_local)
        else {
            crate::logging::warning(
                "trailers",
                &format!(
                    "Trailer {} has no saved hitch points; releasing it",
                    trailer.instance_id
                ),
            );
            if let Some(joint) = trailer.joint_entity.take() {
                if joints.get(joint).is_ok() {
                    commands.entity(joint).despawn();
                }
            }
            trailer.attached_to = None;
            trailer.truck_hitch_local = None;
            trailer.trailer_hitch_local = None;
            commands.entity(entity).insert(RigidBody::Dynamic);
            continue;
        };

        if let Some(joint) = trailer.joint_entity {
            if joints
                .get(joint)
                .is_ok_and(|joint| joint.trailer == entity && joint.vehicle == vehicle_entity)
            {
                continue;
            }
            if joints.get(joint).is_ok() {
                commands.entity(joint).despawn();
            }
            trailer.joint_entity = None;
        }

        let joint = commands
            .spawn((
                SphericalJoint::new(vehicle_entity, entity)
                    .with_local_anchor1(truck_hitch)
                    .with_local_anchor2(trailer_hitch),
                JointCollisionDisabled,
                TrailerCouplingJoint {
                    trailer: entity,
                    vehicle: vehicle_entity,
                },
            ))
            .id();
        trailer.joint_entity = Some(joint);
    }
}

#[allow(clippy::type_complexity)]
// Support the trailer with four car-style raycast springs and unsteered tyres.
fn simulate_trailer_suspension(
    time: Res<Time<Fixed>>,
    session: Res<MultiplayerSession>,
    spatial: SpatialQuery,
    catalog: Res<TrailerCatalog>,
    mut trailers: Query<(Entity, &mut TrailerInstance, &TrailerCollider, Forces), Without<Vehicle>>,
) {
    if session.is_client() {
        return;
    }
    let dt = time.delta_secs().max(0.001);
    for (entity, mut trailer, collider, mut forces) in &mut trailers {
        let Some(definition) = catalog
            .definitions()
            .iter()
            .find(|definition| definition.id == trailer.definition_id)
        else {
            continue;
        };
        let rest_length = definition.suspension_rest_length_m;
        let max_length = rest_length + definition.suspension_travel_m;
        let Some(wheel_mounts) = trailer.wheel_mounts else {
            trailer.wheel_lengths = [max_length; 4];
            trailer.wheel_spin += forces
                .linear_velocity()
                .dot(forces.rotation().0 * Vec3::NEG_Z)
                * dt
                / trailer.wheel_radius_m;
            continue;
        };
        let position = forces.position().0;
        let rotation = forces.rotation().0;
        let up = rotation * Vec3::Y;
        let Ok(down) = Dir3::new(-up) else {
            continue;
        };
        let filter = SpatialQueryFilter::from_excluded_entities([entity, collider.0]);
        let corner_mass = definition.mass_kg * 0.25;

        for (index, wheel_mount) in wheel_mounts.into_iter().enumerate() {
            let ray_origin =
                position + rotation * (wheel_mount + Vec3::Y * definition.suspension_travel_m);
            let Some(hit) = spatial.cast_ray(
                ray_origin,
                down,
                max_length + definition.wheel_radius_m,
                true,
                &filter,
            ) else {
                trailer.wheel_lengths[index] = max_length;
                continue;
            };
            if hit.normal.dot(up) < 0.2 {
                trailer.wheel_lengths[index] = max_length;
                continue;
            }

            let length = (hit.distance - definition.wheel_radius_m).clamp(0.0, max_length);
            trailer.wheel_lengths[index] = length;
            let contact_point = ray_origin - up * hit.distance;
            let contact_velocity = forces.velocity_at_point(contact_point);
            let load = suspension_spring_force(
                rest_length - length,
                contact_velocity.dot(up),
                corner_mass,
                definition.spring_frequency_hz,
                definition.damping_ratio,
            );
            if load <= 0.0 {
                continue;
            }
            let wheel_mount = position + rotation * wheel_mount;
            forces.apply_force_at_point(up * load, wheel_mount);

            let forward = rotation * Vec3::NEG_Z;
            let tangent_forward =
                (forward - hit.normal * forward.dot(hit.normal)).normalize_or_zero();
            let tangent_right = tangent_forward.cross(hit.normal).normalize_or_zero();
            if tangent_forward != Vec3::ZERO && tangent_right != Vec3::ZERO {
                let side_force = -contact_velocity.dot(tangent_right) * corner_mass * 6.0;
                forces.apply_force_at_point(
                    (tangent_right * side_force).clamp_length_max(load * definition.lateral_grip),
                    contact_point,
                );
            }
        }

        trailer.wheel_spin +=
            forces.linear_velocity().dot(rotation * Vec3::NEG_Z) * dt / trailer.wheel_radius_m;
    }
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
        let wheel_length = trailer.wheel_lengths[wheel.wheel_index];
        transform.translation =
            wheel.base_translation + wheel.local_up * (wheel.travel_m - wheel_length);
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
            trailer.wheel_spin = state.wheel_spin;
            trailer.wheel_lengths = if state.wheel_lengths == [0.0; 4] {
                [definition.suspension_rest_length_m; 4]
            } else {
                state.wheel_lengths
            };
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
                    wheel_spin: state.wheel_spin,
                    wheel_radius_m: definition.wheel_radius_m,
                    wheel_mounts: None,
                    wheel_lengths: if state.wheel_lengths == [0.0; 4] {
                        [definition.suspension_rest_length_m; 4]
                    } else {
                        state.wheel_lengths
                    },
                    joint_entity: None,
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
        let mut collider_entity = None;
        commands.entity(trailer_entity).with_children(|parent| {
            collider_entity = Some(
                parent
                    .spawn((
                        Collider::cuboid(
                            definition.collider_width_m,
                            definition.collider_height_m,
                            definition.collider_length_m,
                        ),
                        Transform::from_xyz(0.0, definition.collider_height_m * 0.5, 0.0),
                    ))
                    .id(),
            );
            parent
                .spawn((WorldAssetRoot(scene), Transform::default()))
                .observe(bind_trailer_wheels);
        });
        if let Some(collider_entity) = collider_entity {
            commands
                .entity(trailer_entity)
                .insert(TrailerCollider(collider_entity));
        }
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
                wheel_spin: trailer.wheel_spin,
                wheel_lengths: trailer.wheel_lengths,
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

fn find_named_local<F: QueryFilter>(
    root: Entity,
    name: &str,
    children: &Query<&Children>,
    names: &Query<&Name>,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform, F>,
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

fn local_transform<F: QueryFilter>(
    entity: Entity,
    root: Entity,
    parents: &Query<&ChildOf>,
    transforms: &Query<&Transform, F>,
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
    use bevy::time::TimeUpdateStrategy;

    fn test_trailer_instance(
        definition: &TrailerDefinition,
        instance_id: u64,
        attached_to: Option<u64>,
        wheel_mounts: Option<[Vec3; 4]>,
    ) -> TrailerInstance {
        TrailerInstance {
            instance_id,
            definition_id: definition.id.clone(),
            owner_player_id: 1,
            attached_to,
            truck_hitch_local: None,
            trailer_hitch_local: None,
            wheel_spin: 0.0,
            wheel_radius_m: definition.wheel_radius_m,
            wheel_mounts,
            wheel_lengths: [definition.suspension_rest_length_m; 4],
            joint_entity: None,
        }
    }

    #[test]
    fn shipped_trailer_definition_loads_named_tandem_wheels() {
        let xml = r#"<trailers><trailer id="test" name="Test" asset="trailer.glb"
            hitch_node="attach_point">
            <wheel_nodes front_left="fl_tire" front_right="fr_tire"
                rear_left="rl_tire" rear_right="rr_tire" />
            <rim_nodes front_left="fl_rim" front_right="fr_rim"
                rear_left="rl_rim" rear_right="rr_rim" />
            <suspension rest_length_m="0.4" travel_m="0.3"
                spring_frequency_hz="3.2" damping_ratio="0.85" />
            <handling lateral_grip="1.1" />
        </trailer></trailers>"#;
        let document = roxmltree::Document::parse(xml).unwrap();
        let definition =
            parse_definition(document.root_element().first_element_child().unwrap()).unwrap();
        assert_eq!(definition.hitch_node, "attach_point");
        assert_eq!(definition.wheel_nodes[2], "rl_tire");
        assert_eq!(definition.rim_nodes[3], "rr_rim");
        assert_eq!(definition.suspension_rest_length_m, 0.4);
        assert_eq!(definition.suspension_travel_m, 0.3);
        assert_eq!(definition.spring_frequency_hz, 3.2);
        assert_eq!(definition.damping_ratio, 0.85);
        assert_eq!(definition.lateral_grip, 1.1);
    }

    #[test]
    fn missing_suspension_settings_keep_legacy_trailer_defaults() {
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
        assert_eq!(definition.suspension_rest_length_m, 0.38);
        assert_eq!(definition.suspension_travel_m, 0.35);
        assert_eq!(definition.spring_frequency_hz, 3.5);
        assert_eq!(definition.damping_ratio, 0.9);
        assert_eq!(definition.lateral_grip, 1.2);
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
    fn attached_trailer_uses_collision_disabled_spherical_hitch() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(MultiplayerSession::default())
        .add_systems(Update, (sync_trailer_joints, ApplyDeferred).chain());

        let vehicle_id = 7;
        let vehicle = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleInstance {
                    instance_id: vehicle_id,
                    definition_id: "test_vehicle".to_string(),
                    owner_player_id: 1,
                },
                RigidBody::Static,
                Transform::IDENTITY,
            ))
            .id();
        let definition = TrailerCatalog::load().definitions()[0].clone();
        let truck_hitch = Vec3::new(0.0, 0.4, -2.0);
        let trailer_hitch = Vec3::new(0.0, 0.4, 2.8);
        let mut instance = test_trailer_instance(&definition, 8, Some(vehicle_id), None);
        instance.truck_hitch_local = Some(truck_hitch);
        instance.trailer_hitch_local = Some(trailer_hitch);
        let trailer = app
            .world_mut()
            .spawn((instance, RigidBody::Dynamic, Transform::IDENTITY))
            .id();

        app.update();

        let joint_entity = app
            .world()
            .get::<TrailerInstance>(trailer)
            .unwrap()
            .joint_entity
            .unwrap();
        let joint = app.world().get::<SphericalJoint>(joint_entity).unwrap();
        assert_eq!(joint.body1, vehicle);
        assert_eq!(joint.body2, trailer);
        assert_eq!(joint.local_anchor1(), Some(truck_hitch));
        assert_eq!(joint.local_anchor2(), Some(trailer_hitch));
        assert!(app
            .world()
            .get::<JointCollisionDisabled>(joint_entity)
            .is_some());
    }

    #[test]
    fn attached_trailer_follows_a_moving_vehicle_and_detaches() {
        let definition = TrailerCatalog::load().definitions()[0].clone();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ))
        .insert_resource(Time::<Fixed>::from_hz(120.0))
        .insert_resource(Gravity(Vec3::ZERO))
        .insert_resource(MultiplayerSession::default())
        .add_systems(
            FixedPostUpdate,
            (sync_trailer_joints, ApplyDeferred)
                .chain()
                .before(PhysicsSystems::Prepare),
        );
        let vehicle = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleInstance {
                    instance_id: 7,
                    definition_id: "test_vehicle".to_string(),
                    owner_player_id: 1,
                },
                RigidBody::Dynamic,
                Collider::cuboid(2.0, 1.0, 4.0),
                LinearVelocity(Vec3::new(0.0, 0.0, -4.0)),
                Transform::IDENTITY,
            ))
            .id();
        let mut instance = test_trailer_instance(&definition, 8, Some(7), None);
        instance.truck_hitch_local = Some(Vec3::new(0.0, 0.0, -2.0));
        instance.trailer_hitch_local = Some(Vec3::new(0.0, 0.0, 2.0));
        let trailer = app
            .world_mut()
            .spawn((
                instance,
                RigidBody::Dynamic,
                Collider::cuboid(1.5, 1.0, 3.0),
                Transform::from_xyz(0.0, 0.0, -4.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..120 {
            app.update();
        }
        let truck_position = app.world().get::<Transform>(vehicle).unwrap().translation;
        let trailer_position = app.world().get::<Transform>(trailer).unwrap().translation;
        assert!(trailer_position.z < -6.0, "trailer: {trailer_position:?}");
        assert!(
            (truck_position.z - trailer_position.z - 4.0).abs() < 0.3,
            "truck: {truck_position:?}, trailer: {trailer_position:?}"
        );

        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::new(3.0, 0.0, -1.0);
        app.world_mut()
            .get_mut::<AngularVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::Y * 0.4;
        let mut max_articulation = 0.0_f32;
        for _ in 0..120 {
            app.world_mut()
                .get_mut::<AngularVelocity>(vehicle)
                .unwrap()
                .0 = Vec3::Y * 0.4;
            app.update();
            let truck = app.world().get::<Transform>(vehicle).unwrap();
            let trailer = app.world().get::<Transform>(trailer).unwrap();
            max_articulation = max_articulation.max(truck.rotation.angle_between(trailer.rotation));
        }
        let truck = app.world().get::<Transform>(vehicle).unwrap();
        let trailer_transform = app.world().get::<Transform>(trailer).unwrap();
        let truck_hitch = truck.translation + truck.rotation * Vec3::new(0.0, 0.0, -2.0);
        let trailer_hitch =
            trailer_transform.translation + trailer_transform.rotation * Vec3::new(0.0, 0.0, 2.0);
        assert!(
            truck_hitch.distance(trailer_hitch) < 0.3,
            "hitch separation: {}",
            truck_hitch.distance(trailer_hitch)
        );
        assert!(
            max_articulation > 0.05,
            "the hitch should allow the trailer to articulate: {max_articulation}"
        );

        app.world_mut()
            .get_mut::<TrailerInstance>(trailer)
            .unwrap()
            .attached_to = None;
        for _ in 0..4 {
            app.update();
        }
        assert!(app
            .world()
            .get::<TrailerInstance>(trailer)
            .unwrap()
            .joint_entity
            .is_none());
        app.world_mut()
            .get_mut::<LinearVelocity>(trailer)
            .unwrap()
            .0 = Vec3::ZERO;
        app.world_mut()
            .get_mut::<AngularVelocity>(trailer)
            .unwrap()
            .0 = Vec3::ZERO;
        app.world_mut()
            .get_mut::<LinearVelocity>(vehicle)
            .unwrap()
            .0 = Vec3::X * 5.0;
        let detached_position = app.world().get::<Transform>(trailer).unwrap().translation;
        for _ in 0..60 {
            app.update();
        }
        assert!(
            app.world()
                .get::<Transform>(trailer)
                .unwrap()
                .translation
                .distance(detached_position)
                < 0.1
        );
    }

    #[test]
    fn trailer_coupling_system_initializes_without_transform_query_conflicts() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<TrailerCouplingRequest>()
            .insert_resource(TrailerCatalog::load())
            .insert_resource(MultiplayerSession::default())
            .init_resource::<Driving>()
            .add_systems(Update, apply_trailer_coupling_requests);

        app.update();
    }

    #[test]
    fn trailer_suspension_settles_on_its_four_wheels() {
        let definition = TrailerCatalog::load().definitions()[0].clone();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ))
        .insert_resource(Time::<Fixed>::from_hz(120.0))
        .insert_resource(MultiplayerSession::default())
        .insert_resource(TrailerCatalog {
            definitions: vec![definition.clone()],
        })
        .add_systems(
            FixedPostUpdate,
            (sync_trailer_joints, ApplyDeferred)
                .chain()
                .before(PhysicsSystems::Prepare),
        )
        .add_systems(
            FixedPostUpdate,
            simulate_trailer_suspension
                .after(PhysicsSystems::Prepare)
                .before(PhysicsSystems::StepSimulation),
        );
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(100.0, 1.0, 100.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let wheel_mounts = [
            Vec3::new(0.715, 0.237, 1.122),
            Vec3::new(-0.721, 0.237, 1.122),
            Vec3::new(0.715, 0.237, 0.516),
            Vec3::new(-0.721, 0.237, 0.516),
        ];
        let trailer = app
            .world_mut()
            .spawn((
                test_trailer_instance(&definition, 1, None, Some(wheel_mounts)),
                RigidBody::Dynamic,
                LinearVelocity::ZERO,
                AngularVelocity::ZERO,
                LinearDamping(0.03),
                AngularDamping(0.8),
                Transform::from_xyz(0.0, 0.3, 0.0)
                    .with_rotation(Quat::from_rotation_y(std::f32::consts::PI)),
            ))
            .id();
        let collider = app
            .world_mut()
            .spawn((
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
            ))
            .id();
        app.world_mut().entity_mut(trailer).add_child(collider);
        app.world_mut()
            .entity_mut(trailer)
            .insert(TrailerCollider(collider));
        app.finish();
        app.cleanup();

        for _ in 0..240 {
            app.update();
        }

        let height = app.world().get::<Transform>(trailer).unwrap().translation.y;
        let velocity = app.world().get::<LinearVelocity>(trailer).unwrap().0;
        let trailer_state = app.world().get::<TrailerInstance>(trailer).unwrap();
        assert!(height > 0.0 && height < 0.1, "trailer height: {height}");
        assert!(velocity.length() < 0.5, "trailer velocity: {velocity:?}");
        assert!(
            trailer_state
                .wheel_lengths
                .iter()
                .all(|length| (0.2..0.5).contains(length)),
            "wheel lengths: {:?}",
            trailer_state.wheel_lengths
        );

        let initial = *app.world().get::<Transform>(trailer).unwrap();
        let truck = app
            .world_mut()
            .spawn((
                Vehicle,
                VehicleInstance {
                    instance_id: 7,
                    definition_id: "test_vehicle".to_string(),
                    owner_player_id: 1,
                },
                RigidBody::Kinematic,
                Collider::cuboid(2.0, 1.0, 4.0),
                LinearVelocity(initial.rotation * Vec3::NEG_Z * 2.0),
                Transform::from_translation(
                    initial.translation + initial.rotation * Vec3::new(0.0, 0.0, -4.0),
                )
                .with_rotation(initial.rotation),
            ))
            .id();
        let mut trailer_state = app.world_mut().get_mut::<TrailerInstance>(trailer).unwrap();
        trailer_state.attached_to = Some(7);
        trailer_state.truck_hitch_local = Some(Vec3::new(0.0, 0.4, 2.0));
        trailer_state.trailer_hitch_local = Some(Vec3::new(0.0, 0.4, -2.0));
        for _ in 0..180 {
            app.update();
        }
        let truck_transform = app.world().get::<Transform>(truck).unwrap();
        let trailer_transform = app.world().get::<Transform>(trailer).unwrap();
        let truck_hitch =
            truck_transform.translation + truck_transform.rotation * Vec3::new(0.0, 0.4, 2.0);
        let trailer_hitch =
            trailer_transform.translation + trailer_transform.rotation * Vec3::new(0.0, 0.4, -2.0);
        assert!(
            trailer_transform.translation.distance(initial.translation) > 2.0,
            "trailer did not roll behind the truck: {trailer_transform:?}"
        );
        assert!(
            truck_hitch.distance(trailer_hitch) < 0.3,
            "grounded hitch separation: {}",
            truck_hitch.distance(trailer_hitch)
        );
        assert!(
            app.world()
                .get::<TrailerInstance>(trailer)
                .unwrap()
                .wheel_spin
                .abs()
                > 1.0,
            "rolling wheels should turn"
        );

        let forward = initial.rotation * Vec3::NEG_Z;
        let before_reverse = trailer_transform.translation;
        app.world_mut().get_mut::<LinearVelocity>(truck).unwrap().0 = -forward * 2.0;
        for _ in 0..120 {
            app.update();
        }
        let truck_transform = app.world().get::<Transform>(truck).unwrap();
        let trailer_transform = app.world().get::<Transform>(trailer).unwrap();
        let truck_hitch =
            truck_transform.translation + truck_transform.rotation * Vec3::new(0.0, 0.4, 2.0);
        let trailer_hitch =
            trailer_transform.translation + trailer_transform.rotation * Vec3::new(0.0, 0.4, -2.0);
        assert!(
            (trailer_transform.translation - before_reverse).dot(forward) < -1.0,
            "trailer should roll backwards when pushed"
        );
        assert!(truck_hitch.distance(trailer_hitch) < 0.3);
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
