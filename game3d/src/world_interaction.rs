//! Reusable physics-backed interaction for objects in the Game3D world.

use std::collections::{BTreeMap, BTreeSet};

use avian3d::prelude::*;
use bevy::camera::primitives::Aabb;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::mouse::{MouseButton, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy_egui::EguiContexts;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::drone::DroneFlightState;
use crate::editor::EditorState;
use crate::electrical::{CarBattery, SolarPanel};
use crate::gamepad_input;
use crate::inventory::{HoldColliderBox, InventoryMenu, ItemCatalog, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::player::{FollowCamera, Player};
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::storage::StorageContainerInventory;
use crate::surveying::SurveyingController;
use crate::tool_placement::{PlacedToolAdjustment, PlacedToolProp, ToolPlacementState};
use crate::vehicle::Driving;
use crate::vehicle_menu::VehicleMenu;
use crate::wires::{WireModeState, WireNetwork};

const PLAYER_REACH_METERS: f32 = 3.0;
const MIN_HOLD_DISTANCE_METERS: f32 = 0.5;
const HOLD_DISTANCE_STEP_METERS: f32 = 0.25;
const HOLD_COLLISION_CLEARANCE_METERS: f32 = 0.02;
const MAX_HOLD_RECOVERY_METERS: f32 = 1.0;
const HOLD_RECOVERY_ITERATIONS: usize = 8;
const HOLD_FOLLOW_SPEED_METERS_PER_SECOND: f32 = 8.0;
const HOLD_FOLLOW_RESPONSE_PER_SECOND: f32 = 12.0;
const HOLD_FOLLOW_MAX_DELTA_SECONDS: f32 = 0.1;
const DEFAULT_ANGULAR_DAMPING: f32 = 0.2;
const HELD_ANGULAR_DAMPING: f32 = 2.5;
const HELD_ROTATION_RADIANS_PER_PIXEL: f32 = 0.005;
const SETTLE_SPEED_METERS_PER_SECOND: f32 = 0.12;
const SETTLE_TIME_SECONDS: f32 = 0.5;
const MULTIPLAYER_INTERACTION_SYNC_INTERVAL_SECONDS: f32 = 0.05;
const WORLD_OBJECT_SNAPSHOT_CHUNK_BYTES: usize = 12 * 1024;
const MAX_WORLD_OBJECT_SNAPSHOT_CHUNKS: u32 = 4096;
const WORLD_OBJECTS_REQUEST_TOPIC: &str = "world.interaction.objects.request";
const WORLD_OBJECTS_CHUNK_TOPIC: &str = "world.interaction.objects";
const WORLD_INTERACTION_UPDATE_TOPIC: &str = "world.interaction.update";
const WORLD_INTERACTION_STATE_TOPIC: &str = "world.interaction.state";

/// Stable identity for a placed object across host and client ECS worlds.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NetworkObjectId(pub(crate) Uuid);

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NetworkInteractionOwner(pub(crate) u64);

#[derive(Serialize, Deserialize)]
struct WorldObjectsRequest;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WorldObjectSnapshotChunk {
    transfer_id: String,
    chunk_index: u32,
    chunk_count: u32,
    full_snapshot: bool,
    objects: Vec<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct InteractionUpdate {
    object_id: String,
    position: [f32; 3],
    rotation: [f32; 4],
    open_angle_degrees: Option<f32>,
    interacting: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ReplicatedInteractionState {
    object_id: String,
    position: [f32; 3],
    rotation: [f32; 4],
    open_angle_degrees: Option<f32>,
    owner_player_id: Option<u64>,
}

#[derive(Default)]
struct PendingObjectSnapshot {
    transfer_id: Option<Uuid>,
    chunk_count: u32,
    chunks: BTreeMap<u32, Vec<Value>>,
}

#[derive(Resource, Default)]
struct WorldInteractionNetworkState {
    inbox: Vec<crate::multiplayer::MultiplayerMessage>,
    pending_snapshot: PendingObjectSnapshot,
    snapshot_loaded: bool,
    snapshot_request_elapsed: f32,
    snapshot_receive_elapsed: f32,
    outgoing_elapsed: f32,
    last_local_interaction: Option<(Entity, Uuid)>,
    new_object_ids: BTreeSet<Uuid>,
    last_error: Option<String>,
}

/// Marks an entity as a physics-backed object the player can pick up.
///
/// Add this component to a world entity with a `Transform` to use the
/// interaction system outside the item-placement flow. Placed item roots can
/// opt into collision geometry generated from their loaded model meshes.
#[derive(Component, Clone, Debug)]
pub struct HoldableObject {
    radius_m: f32,
    model_colliders: bool,
    box_collider: Option<HoldColliderBox>,
    mass_kg: f32,
    break_force_n: f32,
    held: bool,
    settle_time: f32,
}

impl HoldableObject {
    /// Creates a holdable object with a spherical collision proxy.
    pub fn new(radius_m: f32, mass_kg: f32, break_force_n: f32) -> Result<Self, String> {
        if !radius_m.is_finite() || !(0.03..=2.0).contains(&radius_m) {
            return Err("holdable collider radius must be between 0.03 and 2 metres".to_string());
        }
        if !mass_kg.is_finite() || !(0.05..=1_000.0).contains(&mass_kg) {
            return Err("holdable mass must be between 0.05 and 1,000 kg".to_string());
        }
        if !break_force_n.is_finite() || !(1.0..=10_000.0).contains(&break_force_n) {
            return Err("holdable break force must be between 1 and 10,000 N".to_string());
        }
        Ok(Self {
            radius_m,
            model_colliders: false,
            box_collider: None,
            mass_kg,
            break_force_n,
            held: false,
            settle_time: 0.0,
        })
    }

    /// Builds convex collider pieces from each mesh in the loaded model hierarchy.
    pub fn from_model(mass_kg: f32, break_force_n: f32) -> Result<Self, String> {
        let mut holdable = Self::new(0.25, mass_kg, break_force_n)?;
        holdable.model_colliders = true;
        Ok(holdable)
    }

    /// Uses a box proxy instead of per-mesh collisions for a model-backed item.
    pub fn with_box_collider(
        collider: HoldColliderBox,
        mass_kg: f32,
        break_force_n: f32,
    ) -> Result<Self, String> {
        if !collider.size_m.is_finite()
            || collider.size_m.min_element() < 0.01
            || collider.size_m.max_element() > 10.0
            || !collider.offset_m.is_finite()
            || collider.offset_m.abs().max_element() > 5.0
        {
            return Err("holdable box collider dimensions or offset are out of range".to_string());
        }
        let mut holdable = Self::new(0.25, mass_kg, break_force_n)?;
        holdable.box_collider = Some(collider);
        Ok(holdable)
    }

    pub(crate) fn mass_kg(&self) -> f32 {
        self.mass_kg
    }

    pub(crate) fn set_mass_kg(&mut self, mass_kg: f32) {
        if mass_kg.is_finite() && mass_kg >= 0.05 {
            self.mass_kg = mass_kg;
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct HeldObject {
    pub(crate) entity: Option<Entity>,
    distance_m: f32,
    pub(crate) gamepad_controlled: bool,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WorldInteractionSet;

/// Stores the angle of an XML-configured hinged node on a placed world item.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct OpenableHinge {
    pub(crate) angle_degrees: f32,
    node: Option<Entity>,
    base_transform: Option<Transform>,
}

impl OpenableHinge {
    pub(crate) fn with_angle(angle_degrees: f32) -> Self {
        Self {
            angle_degrees,
            ..default()
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct OpenableInteractionState {
    pub(crate) dragging: Option<Entity>,
    pub(crate) suppress_mouse_look: bool,
    gamepad_controlled: bool,
}

type OpenableNodeTransforms<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        Without<PlacedToolProp>,
        Without<Player>,
        Without<FollowCamera>,
    ),
>;

pub(crate) struct WorldInteractionPlugin;

impl Plugin for WorldInteractionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeldObject>()
            .init_resource::<OpenableInteractionState>()
            .init_resource::<WorldInteractionNetworkState>()
            .add_systems(
                Update,
                (
                    assign_network_object_ids,
                    register_placed_holdables,
                    crate::liquids::register_placed_liquid_containers,
                    register_placed_openables,
                    initialize_holdable_physics,
                    crate::liquids::synchronize_liquid_container_mass,
                )
                    .chain(),
            )
            .add_systems(
                Update,
                prepare_openable_drag
                    .after(register_placed_openables)
                    .before(crate::player::PlayerInputSet),
            )
            .add_systems(
                Update,
                (update_openable_hinges, update_world_interaction)
                    .chain()
                    .in_set(WorldInteractionSet)
                    .after(prepare_openable_drag)
                    .after(crate::player::PlayerInputSet),
            )
            .add_systems(Update, queue_multiplayer_interaction_messages)
            .add_systems(
                Update,
                process_multiplayer_interaction_messages
                    .after(queue_multiplayer_interaction_messages),
            )
            .add_systems(
                Update,
                queue_new_network_objects.after(assign_network_object_ids),
            )
            .add_systems(
                Update,
                send_local_interaction_updates
                    .after(WorldInteractionSet)
                    .after(crate::fuel_bowser::FuelNozzleUpdateSet),
            );
    }
}

fn assign_network_object_ids(
    mut commands: Commands,
    placed: Query<Entity, (With<PlacedToolProp>, Without<NetworkObjectId>)>,
) {
    for entity in &placed {
        commands
            .entity(entity)
            .insert(NetworkObjectId(Uuid::new_v4()));
    }
}

fn queue_multiplayer_interaction_messages(
    mut incoming: bevy::ecs::message::MessageReader<crate::multiplayer::MultiplayerMessage>,
    mut network: ResMut<WorldInteractionNetworkState>,
) {
    for message in incoming.read() {
        if matches!(
            message.topic.as_str(),
            WORLD_OBJECTS_REQUEST_TOPIC
                | WORLD_OBJECTS_CHUNK_TOPIC
                | WORLD_INTERACTION_UPDATE_TOPIC
                | WORLD_INTERACTION_STATE_TOPIC
        ) {
            network.inbox.push(message.clone());
        }
    }
}

fn queue_new_network_objects(
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    added: Query<&NetworkObjectId, Added<NetworkObjectId>>,
    mut network: ResMut<WorldInteractionNetworkState>,
) {
    if !session.as_deref().is_some_and(|session| session.is_host()) {
        return;
    }
    network.new_object_ids.extend(added.iter().map(|id| id.0));
}

fn send_local_interaction_updates(
    time: Res<Time>,
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    mut held: ResMut<HeldObject>,
    mut openable: ResMut<OpenableInteractionState>,
    objects: Query<(
        Entity,
        &NetworkObjectId,
        &Transform,
        Option<&OpenableHinge>,
        Option<&NetworkInteractionOwner>,
    )>,
    mut commands: Commands,
    mut network: ResMut<WorldInteractionNetworkState>,
) {
    let Some(session) = session else {
        return;
    };
    if !session.is_host() && !session.is_client() {
        return;
    }

    let delta = time.delta_secs().max(0.0);
    if session.is_client() && !network.snapshot_loaded {
        if network.pending_snapshot.transfer_id.is_some() {
            network.snapshot_receive_elapsed += delta;
            if network.snapshot_receive_elapsed >= 15.0 {
                network.pending_snapshot = PendingObjectSnapshot::default();
                network.snapshot_receive_elapsed = 0.0;
            }
        }
        if network.pending_snapshot.transfer_id.is_none() {
            network.snapshot_request_elapsed += delta;
            if network.snapshot_request_elapsed >= 1.0 {
                network.snapshot_request_elapsed = 0.0;
                match session.send_to_host(WORLD_OBJECTS_REQUEST_TOPIC, &WorldObjectsRequest) {
                    Ok(()) => network.last_error = None,
                    Err(error) => log_interaction_network_error(&mut network, error),
                }
            }
        }
    }

    let local_player_id = session.local_player_id();
    let mut active_entity = held.entity.or(openable.dragging);
    if let Some(entity) = active_entity {
        let owner = objects
            .get(entity)
            .ok()
            .and_then(|(_, _, _, _, owner)| owner.map(|owner| owner.0));
        if owner.is_some_and(|owner| owner != local_player_id) {
            if held.entity == Some(entity) {
                held.entity = None;
                held.gamepad_controlled = false;
            }
            if openable.dragging == Some(entity) {
                openable.dragging = None;
                openable.suppress_mouse_look = false;
            }
            active_entity = None;
        }
    }

    let current = active_entity.and_then(|entity| {
        objects
            .get(entity)
            .ok()
            .map(|(_, id, transform, hinge, _)| (entity, id.0, *transform, hinge))
    });
    let previous = network.last_local_interaction;
    let interaction_changed = current.map(|(entity, id, _, _)| (entity, id)) != previous;
    network.outgoing_elapsed += delta;

    if interaction_changed {
        if let Some((previous_entity, previous_id)) = previous {
            let previous_object = objects
                .get(previous_entity)
                .ok()
                .map(|(_, _, transform, hinge, _)| (*transform, hinge));
            let owner = objects
                .get(previous_entity)
                .ok()
                .and_then(|(_, _, _, _, owner)| owner.map(|owner| owner.0));
            if owner.is_none() || owner == Some(local_player_id) {
                if let Some((transform, hinge)) = previous_object {
                    let update = interaction_update(previous_id, transform, hinge, false);
                    if let Err(error) = send_interaction_update(&session, &update) {
                        log_interaction_network_error(&mut network, error);
                    }
                }
                commands
                    .entity(previous_entity)
                    .remove::<NetworkInteractionOwner>();
            }
        }
        network.last_local_interaction = None;
        network.outgoing_elapsed = 0.0;
    }

    if let Some((entity, id, transform, hinge)) = current {
        if interaction_changed
            || network.outgoing_elapsed >= MULTIPLAYER_INTERACTION_SYNC_INTERVAL_SECONDS
        {
            let is_owner = objects
                .get(entity)
                .ok()
                .and_then(|(_, _, _, _, owner)| owner.map(|owner| owner.0))
                == Some(local_player_id);
            if !is_owner {
                commands
                    .entity(entity)
                    .insert(NetworkInteractionOwner(local_player_id));
            }
            let update = interaction_update(id, transform, hinge, true);
            if let Err(error) = send_interaction_update(&session, &update) {
                log_interaction_network_error(&mut network, error);
            } else {
                network.last_error = None;
            }
            network.last_local_interaction = Some((entity, id));
            network.outgoing_elapsed = 0.0;
        }
    }
}

fn interaction_update(
    object_id: Uuid,
    transform: Transform,
    hinge: Option<&OpenableHinge>,
    interacting: bool,
) -> InteractionUpdate {
    InteractionUpdate {
        object_id: object_id.to_string(),
        position: transform.translation.to_array(),
        rotation: transform.rotation.to_array(),
        open_angle_degrees: hinge.map(|hinge| hinge.angle_degrees),
        interacting,
    }
}

fn send_interaction_update(
    session: &crate::multiplayer::MultiplayerSession,
    update: &InteractionUpdate,
) -> Result<(), String> {
    if session.is_client() {
        session.send_to_host(WORLD_INTERACTION_UPDATE_TOPIC, update)
    } else if session.is_host() {
        let state = ReplicatedInteractionState {
            object_id: update.object_id.clone(),
            position: update.position,
            rotation: update.rotation,
            open_angle_degrees: update.open_angle_degrees,
            owner_player_id: update.interacting.then_some(session.local_player_id()),
        };
        session
            .broadcast_gameplay(WORLD_INTERACTION_STATE_TOPIC, &state)
            .map(|_| ())
    } else {
        Ok(())
    }
}

fn log_interaction_network_error(network: &mut WorldInteractionNetworkState, error: String) {
    if network.last_error.as_deref() != Some(error.as_str()) {
        crate::logging::warning(
            "world_interaction",
            &format!("Could not synchronize a multiplayer interaction: {error}"),
        );
        network.last_error = Some(error);
    }
}

fn chunk_world_objects(
    objects: Vec<Value>,
    transfer_id: Uuid,
    full_snapshot: bool,
) -> Result<Vec<WorldObjectSnapshotChunk>, String> {
    const MAX_OBJECTS: usize = 20_000;
    if objects.len() > MAX_OBJECTS {
        return Err("the placed-object snapshot contains too many objects".to_string());
    }

    let mut chunks = Vec::<Vec<Value>>::new();
    let mut current = Vec::new();
    for object in objects {
        let mut candidate = current.clone();
        candidate.push(object.clone());
        let probe = WorldObjectSnapshotChunk {
            transfer_id: transfer_id.to_string(),
            chunk_index: u32::MAX,
            chunk_count: u32::MAX,
            full_snapshot,
            objects: candidate.clone(),
        };
        let encoded_size = serde_json::to_vec(&probe)
            .map_err(|error| format!("could not encode placed-object snapshot: {error}"))?
            .len();
        if encoded_size > WORLD_OBJECT_SNAPSHOT_CHUNK_BYTES {
            if current.is_empty() {
                return Err("one placed object exceeds the multiplayer message limit".to_string());
            }
            chunks.push(std::mem::take(&mut current));
            current.push(object);
            let single_probe = WorldObjectSnapshotChunk {
                transfer_id: transfer_id.to_string(),
                chunk_index: u32::MAX,
                chunk_count: u32::MAX,
                full_snapshot,
                objects: current.clone(),
            };
            if serde_json::to_vec(&single_probe)
                .map_err(|error| format!("could not encode placed-object snapshot: {error}"))?
                .len()
                > WORLD_OBJECT_SNAPSHOT_CHUNK_BYTES
            {
                return Err("one placed object exceeds the multiplayer message limit".to_string());
            }
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    let chunk_count = u32::try_from(chunks.len())
        .map_err(|_| "the placed-object snapshot has too many chunks".to_string())?;
    if chunk_count > MAX_WORLD_OBJECT_SNAPSHOT_CHUNKS {
        return Err("the placed-object snapshot has too many chunks".to_string());
    }
    Ok(chunks
        .into_iter()
        .enumerate()
        .map(|(chunk_index, objects)| WorldObjectSnapshotChunk {
            transfer_id: transfer_id.to_string(),
            chunk_index: chunk_index as u32,
            chunk_count,
            full_snapshot,
            objects,
        })
        .collect())
}

fn process_multiplayer_interaction_messages(world: &mut World) {
    let (messages, new_object_ids) = {
        let mut network = world.resource_mut::<WorldInteractionNetworkState>();
        (
            std::mem::take(&mut network.inbox),
            std::mem::take(&mut network.new_object_ids),
        )
    };

    for message in messages {
        match message.topic.as_str() {
            WORLD_OBJECTS_REQUEST_TOPIC => handle_world_objects_request(world, &message),
            WORLD_OBJECTS_CHUNK_TOPIC => handle_world_objects_chunk(world, &message),
            WORLD_INTERACTION_UPDATE_TOPIC => handle_host_interaction_update(world, &message),
            WORLD_INTERACTION_STATE_TOPIC => apply_replicated_interaction_state(world, &message),
            _ => {}
        }
    }

    publish_new_world_objects(world, new_object_ids);
    release_interactions_from_disconnected_players(world);
}

fn handle_world_objects_request(world: &World, message: &crate::multiplayer::MultiplayerMessage) {
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    if !session.is_host()
        || message.is_from_host()
        || session.player(message.from_player_id).is_none()
        || message.decode::<WorldObjectsRequest>().is_err()
    {
        return;
    }

    let objects = match save_current_world_objects(world) {
        Ok(objects) => objects,
        Err(error) => {
            crate::logging::warning(
                "world_interaction",
                &format!("Could not prepare placed objects for a multiplayer client: {error}"),
            );
            return;
        }
    };
    send_world_object_snapshot(world, message.from_player_id, objects, true);
}

fn save_current_world_objects(world: &World) -> Result<Vec<Value>, String> {
    let owner = world
        .iter_entities()
        .find_map(|entity| entity.get::<crate::player::Player>().map(|_| entity.id()))
        .ok_or_else(|| "the host player is not available".to_string())?;
    crate::storage::save_placed_tools(world, owner)?
        .as_array()
        .cloned()
        .ok_or_else(|| "the placed-object snapshot is not a list".to_string())
}

fn send_world_object_snapshot(
    world: &World,
    player_id: u64,
    objects: Vec<Value>,
    full_snapshot: bool,
) {
    let chunks = match chunk_world_objects(objects, Uuid::new_v4(), full_snapshot) {
        Ok(chunks) => chunks,
        Err(error) => {
            crate::logging::warning("world_interaction", &error);
            return;
        }
    };
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    for chunk in chunks {
        if let Err(error) =
            session.send_gameplay_to_player(player_id, WORLD_OBJECTS_CHUNK_TOPIC, &chunk)
        {
            crate::logging::warning(
                "world_interaction",
                &format!("Could not send placed objects to player {player_id}: {error}"),
            );
            break;
        }
    }
}

fn handle_world_objects_chunk(world: &mut World, message: &crate::multiplayer::MultiplayerMessage) {
    let is_client = world
        .get_resource::<crate::multiplayer::MultiplayerSession>()
        .is_some_and(|session| session.is_client());
    if !is_client || !message.is_from_host() {
        return;
    }
    let chunk = match message.decode::<WorldObjectSnapshotChunk>() {
        Ok(chunk)
            if Uuid::parse_str(&chunk.transfer_id).is_ok()
                && chunk.chunk_count > 0
                && chunk.chunk_count <= MAX_WORLD_OBJECT_SNAPSHOT_CHUNKS
                && chunk.chunk_index < chunk.chunk_count =>
        {
            chunk
        }
        Ok(_) => {
            crate::logging::warning(
                "world_interaction",
                "Ignoring an invalid placed-object snapshot chunk.",
            );
            return;
        }
        Err(error) => {
            crate::logging::warning(
                "world_interaction",
                &format!("Ignoring an unreadable placed-object snapshot chunk: {error}"),
            );
            return;
        }
    };

    if !chunk.full_snapshot {
        if chunk.chunk_count != 1 || chunk.chunk_index != 0 {
            crate::logging::warning(
                "world_interaction",
                "Ignoring an invalid incremental placed-object update.",
            );
            return;
        }
        apply_client_world_objects(world, chunk.objects, false);
        return;
    }

    let transfer_id = Uuid::parse_str(&chunk.transfer_id).expect("validated UUID");
    let complete_objects = {
        let mut network = world.resource_mut::<WorldInteractionNetworkState>();
        let WorldInteractionNetworkState {
            pending_snapshot: pending,
            snapshot_receive_elapsed,
            ..
        } = &mut *network;
        if pending.transfer_id != Some(transfer_id) || pending.chunk_count != chunk.chunk_count {
            *pending = PendingObjectSnapshot {
                transfer_id: Some(transfer_id),
                chunk_count: chunk.chunk_count,
                chunks: BTreeMap::new(),
            };
        }
        *snapshot_receive_elapsed = 0.0;
        pending
            .chunks
            .entry(chunk.chunk_index)
            .or_insert(chunk.objects);
        let total_objects = pending.chunks.values().map(Vec::len).sum::<usize>();
        if total_objects > 20_000 {
            *pending = PendingObjectSnapshot::default();
            *snapshot_receive_elapsed = 0.0;
            crate::logging::warning(
                "world_interaction",
                "Discarding an oversized placed-object snapshot.",
            );
            return;
        }
        if pending.chunks.len() != pending.chunk_count as usize {
            None
        } else {
            Some(
                (0..pending.chunk_count)
                    .flat_map(|index| pending.chunks.remove(&index).unwrap_or_default())
                    .collect::<Vec<_>>(),
            )
        }
    };
    if let Some(objects) = complete_objects {
        apply_client_world_objects(world, objects, true);
    }
}

fn apply_client_world_objects(world: &mut World, objects: Vec<Value>, full_snapshot: bool) {
    let Some(catalog) = world.get_resource::<ItemCatalog>().cloned() else {
        crate::logging::warning(
            "world_interaction",
            "Cannot restore host objects because the item catalog is unavailable.",
        );
        return;
    };
    let Some(owner) = world
        .iter_entities()
        .find_map(|entity| entity.get::<crate::player::Player>().map(|_| entity.id()))
    else {
        crate::logging::warning(
            "world_interaction",
            "Cannot restore host objects because the local player is unavailable.",
        );
        return;
    };
    let tools = crate::storage::parse_saved_placed_tools(&catalog, &Value::Array(objects));
    if full_snapshot {
        match crate::storage::restore_placed_tools(world, owner, &catalog, tools) {
            Ok(()) => {
                world
                    .resource_mut::<WorldInteractionNetworkState>()
                    .snapshot_loaded = true;
            }
            Err(error) => crate::logging::warning(
                "world_interaction",
                &format!("Could not restore the host's placed objects: {error}"),
            ),
        }
    } else {
        for tool in tools {
            let duplicate = world.iter_entities().any(|entity| {
                entity
                    .get::<NetworkObjectId>()
                    .is_some_and(|id| id.0 == tool.network_id)
            });
            if duplicate {
                continue;
            }
            if let Err(error) = crate::storage::restore_placed_tool(world, owner, &catalog, tool) {
                crate::logging::warning(
                    "world_interaction",
                    &format!("Could not restore a newly placed host object: {error}"),
                );
            }
        }
    }
}

fn handle_host_interaction_update(
    world: &mut World,
    message: &crate::multiplayer::MultiplayerMessage,
) {
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    if !session.is_host()
        || message.is_from_host()
        || session.player(message.from_player_id).is_none()
    {
        return;
    }
    let update = match message.decode::<InteractionUpdate>() {
        Ok(update) => update,
        Err(error) => {
            crate::logging::warning(
                "world_interaction",
                &format!("Ignoring an invalid interaction update: {error}"),
            );
            return;
        }
    };
    let Some(object_id) = Uuid::parse_str(&update.object_id).ok() else {
        crate::logging::warning(
            "world_interaction",
            "Ignoring an invalid interaction object ID.",
        );
        return;
    };
    let Some((position, rotation)) =
        validated_interaction_pose(update.position, update.rotation, update.open_angle_degrees)
    else {
        crate::logging::warning("world_interaction", "Ignoring an invalid interaction pose.");
        return;
    };
    let Some(entity) = find_network_object(world, object_id) else {
        return;
    };
    if !valid_open_angle(world, entity, update.open_angle_degrees) {
        crate::logging::warning("world_interaction", "Ignoring an invalid openable angle.");
        return;
    }
    if update.interacting
        && !network_object_can_be_interacted(world, entity, update.open_angle_degrees)
    {
        publish_current_interaction_state(world, entity);
        return;
    }

    let current_owner = world
        .get::<NetworkInteractionOwner>(entity)
        .map(|owner| owner.0);
    if update.interacting {
        if current_owner.is_some_and(|owner| owner != message.from_player_id) {
            publish_current_interaction_state(world, entity);
            return;
        }
        let player_entity = world
            .get_resource::<crate::multiplayer::MultiplayerSession>()
            .and_then(|session| session.avatar_entity(message.from_player_id));
        let Some(player_transform) =
            player_entity.and_then(|player| world.get::<Transform>(player))
        else {
            return;
        };
        let player_position = player_transform.translation;
        let Some(object_transform) = world.get::<Transform>(entity) else {
            return;
        };
        if player_position.distance(position) > PLAYER_REACH_METERS + 3.0
            || (current_owner.is_none()
                && player_position.distance(object_transform.translation)
                    > PLAYER_REACH_METERS + 3.0)
        {
            publish_current_interaction_state(world, entity);
            return;
        }
        world
            .entity_mut(entity)
            .insert(NetworkInteractionOwner(message.from_player_id));
        set_network_hold_state(world, entity, true);
    } else {
        if current_owner != Some(message.from_player_id) {
            return;
        }
        world.entity_mut(entity).remove::<NetworkInteractionOwner>();
        set_network_hold_state(world, entity, false);
    }

    apply_interaction_pose(world, entity, position, rotation, update.open_angle_degrees);
    publish_current_interaction_state(world, entity);
}

fn apply_replicated_interaction_state(
    world: &mut World,
    message: &crate::multiplayer::MultiplayerMessage,
) {
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    if !session.is_client() || !message.is_from_host() {
        return;
    }
    let state = match message.decode::<ReplicatedInteractionState>() {
        Ok(state) => state,
        Err(error) => {
            crate::logging::warning(
                "world_interaction",
                &format!("Ignoring an invalid host interaction state: {error}"),
            );
            return;
        }
    };
    let Some(object_id) = Uuid::parse_str(&state.object_id).ok() else {
        crate::logging::warning("world_interaction", "Ignoring an invalid host object ID.");
        return;
    };
    if state
        .owner_player_id
        .is_some_and(|player_id| player_id == 0)
    {
        crate::logging::warning(
            "world_interaction",
            "Ignoring an invalid interaction owner.",
        );
        return;
    }
    let Some((position, rotation)) =
        validated_interaction_pose(state.position, state.rotation, state.open_angle_degrees)
    else {
        crate::logging::warning(
            "world_interaction",
            "Ignoring an invalid host interaction pose.",
        );
        return;
    };
    let Some(entity) = find_network_object(world, object_id) else {
        return;
    };
    if !valid_open_angle(world, entity, state.open_angle_degrees) {
        crate::logging::warning(
            "world_interaction",
            "Ignoring an invalid host openable angle.",
        );
        return;
    }

    let local_player_id = session.local_player_id();
    let locally_interacting = world
        .get_resource::<HeldObject>()
        .is_some_and(|held| held.entity == Some(entity))
        || world
            .get_resource::<OpenableInteractionState>()
            .is_some_and(|openable| openable.dragging == Some(entity));
    if state.owner_player_id != Some(local_player_id) || !locally_interacting {
        apply_interaction_pose(world, entity, position, rotation, state.open_angle_degrees);
    }
    if let Some(owner) = state.owner_player_id {
        world
            .entity_mut(entity)
            .insert(NetworkInteractionOwner(owner));
    } else {
        world.entity_mut(entity).remove::<NetworkInteractionOwner>();
    }
    if state.owner_player_id != Some(local_player_id) && locally_interacting {
        if let Some(mut held) = world.get_resource_mut::<HeldObject>() {
            if held.entity == Some(entity) {
                held.entity = None;
                held.gamepad_controlled = false;
            }
        }
        if let Some(mut openable) = world.get_resource_mut::<OpenableInteractionState>() {
            if openable.dragging == Some(entity) {
                openable.dragging = None;
                openable.suppress_mouse_look = false;
            }
        }
    }
    set_network_hold_state(world, entity, state.owner_player_id.is_some());
}

fn validated_interaction_pose(
    position: [f32; 3],
    rotation: [f32; 4],
    open_angle_degrees: Option<f32>,
) -> Option<(Vec3, Quat)> {
    let position = Vec3::from_array(position);
    let rotation = Quat::from_array(rotation);
    if !position.is_finite()
        || position.abs().max_element() > 100_000_000.0
        || !rotation.is_finite()
        || !(0.25..=4.0).contains(&rotation.length_squared())
        || open_angle_degrees.is_some_and(|angle| !angle.is_finite() || angle.abs() > 360.0)
    {
        return None;
    }
    Some((position, rotation.normalize()))
}

fn valid_open_angle(world: &World, entity: Entity, angle: Option<f32>) -> bool {
    let Some(angle) = angle else {
        return true;
    };
    let Some(hinge) = world.get::<OpenableHinge>(entity) else {
        return false;
    };
    let Some(placed) = world.get::<PlacedToolProp>(entity) else {
        return false;
    };
    let Some(item) = world
        .get_resource::<ItemCatalog>()
        .and_then(|catalog| catalog.get(placed.item_id))
    else {
        return false;
    };
    item.openable_node.is_some()
        && (item.openable_min_angle_degrees.unwrap_or(-90.0)
            ..=item.openable_max_angle_degrees.unwrap_or(90.0))
            .contains(&angle)
        && hinge.angle_degrees.is_finite()
}

fn network_object_can_be_interacted(
    world: &World,
    entity: Entity,
    open_angle: Option<f32>,
) -> bool {
    if open_angle.is_some() && world.get::<OpenableHinge>(entity).is_some() {
        return true;
    }
    world.get::<HoldableObject>(entity).is_some()
        && holdable_is_available(
            world.get::<StorageContainerInventory>(entity),
            world.get::<CarBattery>(entity),
            world.get::<SolarPanel>(entity),
            world.get_resource::<WireNetwork>(),
        )
}

fn find_network_object(world: &World, object_id: Uuid) -> Option<Entity> {
    world.iter_entities().find_map(|entity| {
        entity
            .get::<NetworkObjectId>()
            .is_some_and(|id| id.0 == object_id)
            .then_some(entity.id())
    })
}

fn apply_interaction_pose(
    world: &mut World,
    entity: Entity,
    position: Vec3,
    rotation: Quat,
    open_angle_degrees: Option<f32>,
) {
    if let Some(mut transform) = world.get_mut::<Transform>(entity) {
        transform.translation = position;
        transform.rotation = rotation;
    }
    if let Some(angle) = open_angle_degrees {
        if let Some(mut hinge) = world.get_mut::<OpenableHinge>(entity) {
            hinge.angle_degrees = angle;
        }
    }
}

fn set_network_hold_state(world: &mut World, entity: Entity, interacting: bool) {
    let has_holdable = if let Some(mut holdable) = world.get_mut::<HoldableObject>(entity) {
        holdable.held = interacting;
        holdable.settle_time = 0.0;
        true
    } else {
        false
    };
    if has_holdable {
        let mut entity = world.entity_mut(entity);
        if interacting {
            entity.insert((
                RigidBody::Kinematic,
                LinearVelocity::ZERO,
                AngularVelocity::ZERO,
                AngularDamping(HELD_ANGULAR_DAMPING),
                ConstantForce::default(),
            ));
        } else {
            entity.insert((
                RigidBody::Dynamic,
                LinearVelocity::ZERO,
                AngularVelocity::ZERO,
                AngularDamping(DEFAULT_ANGULAR_DAMPING),
                ConstantForce::default(),
            ));
        }
    }
}

fn publish_current_interaction_state(world: &World, entity: Entity) {
    let (Some(object_id), Some(transform)) = (
        world.get::<NetworkObjectId>(entity),
        world.get::<Transform>(entity),
    ) else {
        return;
    };
    let owner_player_id = world
        .get::<NetworkInteractionOwner>(entity)
        .map(|owner| owner.0);
    let state = ReplicatedInteractionState {
        object_id: object_id.0.to_string(),
        position: transform.translation.to_array(),
        rotation: transform.rotation.to_array(),
        open_angle_degrees: world
            .get::<OpenableHinge>(entity)
            .map(|hinge| hinge.angle_degrees),
        owner_player_id,
    };
    if let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() {
        if let Err(error) = session.broadcast_gameplay(WORLD_INTERACTION_STATE_TOPIC, &state) {
            crate::logging::warning(
                "world_interaction",
                &format!("Could not publish an authoritative object state: {error}"),
            );
        }
    }
}

fn release_interactions_from_disconnected_players(world: &mut World) {
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    if !session.is_host() {
        return;
    }
    let connected = session
        .players_with_ids()
        .map(|(player_id, _)| player_id)
        .collect::<BTreeSet<_>>();
    let abandoned = world
        .iter_entities()
        .filter_map(|entity| {
            let owner = entity.get::<NetworkInteractionOwner>()?;
            (!connected.contains(&owner.0)).then_some(entity.id())
        })
        .collect::<Vec<_>>();
    for entity in abandoned {
        world.entity_mut(entity).remove::<NetworkInteractionOwner>();
        set_network_hold_state(world, entity, false);
        publish_current_interaction_state(world, entity);
    }
}

fn publish_new_world_objects(world: &World, new_ids: BTreeSet<Uuid>) {
    if new_ids.is_empty() {
        return;
    }
    let Some(session) = world.get_resource::<crate::multiplayer::MultiplayerSession>() else {
        return;
    };
    if !session.is_host() {
        return;
    }
    let clients = session
        .players_with_ids()
        .filter_map(|(player_id, _)| (player_id != session.local_player_id()).then_some(player_id))
        .collect::<Vec<_>>();
    if clients.is_empty() {
        return;
    }
    let objects = match save_current_world_objects(world) {
        Ok(objects) => objects,
        Err(error) => {
            crate::logging::warning(
                "world_interaction",
                &format!("Could not publish a newly placed object: {error}"),
            );
            return;
        }
    };
    let object_by_id = objects
        .into_iter()
        .filter_map(|object| {
            let id = object.get("network_id")?.as_str()?;
            let id = Uuid::parse_str(id).ok()?;
            new_ids.contains(&id).then_some((id, object))
        })
        .collect::<BTreeMap<_, _>>();
    for id in new_ids {
        let Some(object) = object_by_id.get(&id).cloned() else {
            continue;
        };
        for player_id in &clients {
            send_world_object_snapshot(world, *player_id, vec![object.clone()], false);
        }
    }
}

fn register_placed_openables(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: Query<(Entity, &PlacedToolProp), Without<OpenableHinge>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop) in &placed {
        if catalog
            .get(prop.item_id)
            .is_some_and(|item| item.openable_node.is_some())
        {
            commands.entity(entity).insert(OpenableHinge::default());
        }
    }
}

/// Captures right-drag input before camera look and only when the door mesh is aimed at.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare_openable_drag(
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    network_owners: Query<&NetworkInteractionOwner>,
    mut blockers: InteractionBlockers,
    held: Res<HeldObject>,
    players: Query<&Transform, With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    mut placed: Query<
        (Entity, &Transform, &PlacedToolProp, &mut OpenableHinge),
        With<PlacedToolProp>,
    >,
    children: Query<&Children>,
    nodes: Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
    named_nodes: Query<(Option<&Name>, Option<&Children>)>,
    local_transforms: OpenableNodeTransforms<'_, '_>,
    catalog: Option<Res<ItemCatalog>>,
) {
    if blockers.openable.dragging.is_some() {
        blockers.openable.suppress_mouse_look = true;
        let still_active = if blockers.openable.gamepad_controlled {
            gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2)
        } else {
            mouse.pressed(MouseButton::Right)
        };
        if !still_active || blockers.is_blocked() {
            blockers.openable.dragging = None;
        }
        return;
    }
    blockers.openable.suppress_mouse_look = false;
    let gamepad_pressed = gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2);
    let mouse_pressed = mouse.just_pressed(MouseButton::Right);
    if (!mouse_pressed && !gamepad_pressed) || blockers.is_blocked() || held.entity.is_some() {
        return;
    }
    let (Ok(player_transform), Ok(camera)) = (players.single(), cameras.single()) else {
        return;
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    let local_player_id = session
        .as_deref()
        .map_or(1, crate::multiplayer::MultiplayerSession::local_player_id);
    let ray_direction = camera.forward().as_vec3();
    let mut nearest_target = None;
    let mut nearest_distance =
        PLAYER_REACH_METERS + camera.translation.distance(player_transform.translation);
    for (entity, _, prop, mut hinge) in &mut placed {
        if network_owners
            .get(entity)
            .is_ok_and(|owner| owner.0 != local_player_id)
        {
            continue;
        }
        let Some(node_name) = catalog
            .get(prop.item_id)
            .and_then(|item| item.openable_node.as_deref())
        else {
            continue;
        };
        if hinge.node.is_none() {
            if let Some((node, base_transform)) = find_openable_node(
                entity,
                node_name,
                &children,
                &named_nodes,
                &local_transforms,
            ) {
                hinge.node = Some(node);
                hinge.base_transform = Some(base_transform);
            } else {
                continue;
            }
        }
        let Some(node) = hinge.node else {
            continue;
        };
        let Ok((name, _, _, _)) = nodes.get(node) else {
            continue;
        };
        if !name.is_some_and(|name| name.as_str() == node_name) {
            continue;
        }
        let Some((bounds_min, bounds_max)) = openable_node_bounds(node, &nodes) else {
            continue;
        };
        if let Some(distance) = openable_target_distance(
            camera.translation,
            ray_direction,
            bounds_min,
            bounds_max,
            nearest_distance,
        ) {
            nearest_target = Some(entity);
            nearest_distance = distance;
        }
    }
    if nearest_target.is_some() {
        blockers.openable.dragging = nearest_target;
        blockers.openable.suppress_mouse_look = true;
        blockers.openable.gamepad_controlled = gamepad_pressed && !mouse_pressed;
    }
}

#[allow(clippy::too_many_arguments)]
fn update_openable_hinges(
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    time: Res<Time>,
    mut motion: MessageReader<MouseMotion>,
    catalog: Option<Res<ItemCatalog>>,
    interaction: Res<OpenableInteractionState>,
    mut placed: Query<(Entity, &PlacedToolProp, &mut OpenableHinge)>,
    children: Query<&Children>,
    nodes: Query<(Option<&Name>, Option<&Children>)>,
    mut transforms: OpenableNodeTransforms<'_, '_>,
) {
    let delta_x = if interaction.dragging.is_some() && interaction.gamepad_controlled {
        for _ in motion.read() {}
        if gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2) {
            gamepad_input::right_stick(&gamepads).x
                * gamepad_input::INTERACTION_STICK_SPEED
                * time.delta_secs()
        } else {
            0.0
        }
    } else if interaction.dragging.is_some() && mouse.pressed(MouseButton::Right) {
        motion.read().map(|event| event.delta.x).sum::<f32>()
    } else {
        for _ in motion.read() {}
        0.0
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop, mut hinge) in &mut placed {
        let Some(item) = catalog.get(prop.item_id) else {
            continue;
        };
        let (
            Some(node_name),
            Some(axis),
            Some(min_angle),
            Some(max_angle),
            Some(degrees_per_pixel),
        ) = (
            item.openable_node.as_deref(),
            item.openable_rotation_axis.as_deref(),
            item.openable_min_angle_degrees,
            item.openable_max_angle_degrees,
            item.openable_drag_degrees_per_pixel,
        )
        else {
            continue;
        };
        if hinge.node.is_none() {
            if let Some((node, base_transform)) =
                find_openable_node(entity, node_name, &children, &nodes, &transforms)
            {
                hinge.node = Some(node);
                hinge.base_transform = Some(base_transform);
            } else {
                continue;
            }
        }
        if interaction.dragging == Some(entity) {
            hinge.angle_degrees = next_openable_angle(
                hinge.angle_degrees,
                delta_x * degrees_per_pixel,
                min_angle,
                max_angle,
            );
        }
        let (Some(node), Some(base_transform)) = (hinge.node, hinge.base_transform) else {
            continue;
        };
        let Ok(mut transform) = transforms.get_mut(node) else {
            hinge.node = None;
            hinge.base_transform = None;
            continue;
        };
        *transform = base_transform;
        transform.rotation = base_transform.rotation * hinge_rotation(axis, hinge.angle_degrees);
    }
}

fn openable_target_distance(
    ray_origin: Vec3,
    ray_direction: Vec3,
    bounds_min: Vec3,
    bounds_max: Vec3,
    max_distance: f32,
) -> Option<f32> {
    ray_aabb_distance(ray_origin, ray_direction, bounds_min, bounds_max)
        .filter(|distance| *distance <= max_distance)
}

pub(crate) fn openable_node_bounds(
    root: Entity,
    nodes: &Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
) -> Option<(Vec3, Vec3)> {
    let mut pending = vec![root];
    let mut bounds: Option<(Vec3, Vec3)> = None;
    while let Some(entity) = pending.pop() {
        let Ok((_, children, aabb, global_transform)) = nodes.get(entity) else {
            continue;
        };
        if let (Some(aabb), Some(global_transform)) = (aabb, global_transform) {
            let (minimum, maximum) = world_aabb(aabb, global_transform);
            bounds = Some(match bounds {
                Some((bounds_min, bounds_max)) => {
                    (bounds_min.min(minimum), bounds_max.max(maximum))
                }
                None => (minimum, maximum),
            });
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    bounds
}

fn find_openable_node(
    root: Entity,
    node_name: &str,
    children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>)>,
    transforms: &OpenableNodeTransforms<'_, '_>,
) -> Option<(Entity, Transform)> {
    let mut pending = children.get(root).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, descendants)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == node_name) {
            return Some((entity, *transforms.get(entity).ok()?));
        }
        if let Some(descendants) = descendants {
            pending.extend(descendants.iter());
        }
    }
    None
}

fn world_aabb(aabb: &Aabb, transform: &GlobalTransform) -> (Vec3, Vec3) {
    let center = Vec3::from(aabb.center);
    let half_extents = Vec3::from(aabb.half_extents);
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                let corner = center + half_extents * Vec3::new(x, y, z);
                let world_corner = transform.transform_point(corner);
                minimum = minimum.min(world_corner);
                maximum = maximum.max(world_corner);
            }
        }
    }
    (minimum, maximum)
}

pub(crate) fn ray_aabb_distance(
    origin: Vec3,
    direction: Vec3,
    minimum: Vec3,
    maximum: Vec3,
) -> Option<f32> {
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        let origin = origin[axis];
        let direction = direction[axis];
        let minimum = minimum[axis];
        let maximum = maximum[axis];
        if direction.abs() <= f32::EPSILON {
            if !(minimum..=maximum).contains(&origin) {
                return None;
            }
            continue;
        }
        let mut first = (minimum - origin) / direction;
        let mut second = (maximum - origin) / direction;
        if first > second {
            std::mem::swap(&mut first, &mut second);
        }
        near = near.max(first);
        far = far.min(second);
        if near > far {
            return None;
        }
    }
    far.is_finite().then_some(near)
}

fn next_openable_angle(current: f32, delta: f32, min: f32, max: f32) -> f32 {
    (current + delta).clamp(min, max)
}

fn hinge_rotation(axis: &str, angle_degrees: f32) -> Quat {
    let axis = match axis {
        "x" => Vec3::X,
        "z" => Vec3::Z,
        _ => Vec3::Y,
    };
    Quat::from_axis_angle(axis, angle_degrees.to_radians())
}

fn register_placed_holdables(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: Query<(Entity, &PlacedToolProp), Without<HoldableObject>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, placed) in &placed {
        let Some(item) = catalog.get(placed.item_id) else {
            continue;
        };
        if !item.holdable {
            continue;
        }
        let holdable = match item.hold_collider_box {
            Some(collider) => HoldableObject::with_box_collider(
                collider,
                item.hold_mass_kg,
                item.hold_break_force_n,
            ),
            None => HoldableObject::from_model(item.hold_mass_kg, item.hold_break_force_n),
        };
        match holdable {
            Ok(holdable) => {
                commands.entity(entity).insert(holdable);
            }
            Err(error) => crate::logging::warning(
                "world_interaction",
                &format!("Could not make item {} holdable: {error}", placed.item_id),
            ),
        }
    }
}

fn initialize_holdable_physics(
    mut commands: Commands,
    added: Query<(Entity, &HoldableObject), Added<HoldableObject>>,
) {
    for (entity, holdable) in &added {
        let mut entity_commands = commands.entity(entity);
        entity_commands.insert((
            RigidBody::Static,
            CollisionEventsEnabled,
            Mass(holdable.mass_kg),
            AngularDamping(DEFAULT_ANGULAR_DAMPING),
            ConstantForce::default(),
        ));
        if let Some(box_collider) = holdable.box_collider {
            entity_commands.insert(Collider::compound(vec![(
                box_collider.offset_m,
                Quat::IDENTITY,
                Collider::cuboid(
                    box_collider.size_m.x,
                    box_collider.size_m.y,
                    box_collider.size_m.z,
                ),
            )]));
        } else if holdable.model_colliders {
            entity_commands.insert(ColliderConstructorHierarchy::new(
                ColliderConstructor::ConvexDecompositionFromMesh,
            ));
        } else {
            let radius = holdable.radius_m;
            entity_commands.insert(Collider::compound(vec![(
                Vec3::Y * radius,
                Quat::IDENTITY,
                Collider::sphere(radius),
            )]));
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_world_interaction(
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    controller: ControllerInteractionInput,
    mut motion: MessageReader<MouseMotion>,
    mut scroll: MessageReader<MouseWheel>,
    mut commands: Commands,
    mut held: ResMut<HeldObject>,
    players: Query<(Entity, &Transform), With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    mut objects: Query<
        (
            Entity,
            &mut Transform,
            &mut HoldableObject,
            Option<&mut ConstantForce>,
            Option<&LinearVelocity>,
            Option<&mut AngularVelocity>,
            Option<&RigidBody>,
            Option<&mut AngularDamping>,
            Option<&RigidBodyColliders>,
            Option<&StorageContainerInventory>,
            Option<&CarBattery>,
            Option<&SolarPanel>,
        ),
        (Without<Player>, Without<FollowCamera>),
    >,
    blockers: InteractionBlockers,
    wires: Option<Res<WireNetwork>>,
    mut egui_contexts: EguiContexts,
    spatial: SpatialQuery,
    contacts: Option<Res<ContactGraph>>,
    physics_time: Option<Res<Time<Physics>>>,
) {
    let mouse_delta = motion.read().map(|event| event.delta).sum::<Vec2>();
    let gamepad_trigger_pressed =
        gamepad_input::button_pressed(&controller.gamepads, GamepadButton::LeftTrigger2);
    let gamepad_trigger_just_pressed =
        gamepad_input::button_just_pressed(&controller.gamepads, GamepadButton::LeftTrigger2);
    let gamepad_stick_delta = gamepad_input::right_stick(&controller.gamepads)
        * gamepad_input::INTERACTION_STICK_SPEED
        * controller.time.delta_secs();
    let pointer_busy = egui_contexts
        .ctx_mut()
        .map(|context| context.egui_wants_pointer_input())
        .unwrap_or(true);
    let blocked = blockers.is_blocked() || pointer_busy;
    let local_player_id = controller
        .session
        .as_deref()
        .map_or(1, crate::multiplayer::MultiplayerSession::local_player_id);
    let player = players.single().ok();
    let camera = cameras.single().ok();

    if let Some(entity) = held.entity {
        let Ok((
            _,
            mut transform,
            mut holdable,
            force,
            _,
            angular_velocity,
            _,
            angular_damping,
            colliders,
            _,
            _,
            _,
        )) = objects.get_mut(entity)
        else {
            held.entity = None;
            held.gamepad_controlled = false;
            return;
        };

        let physics_delta = physics_time
            .as_deref()
            .map(Time::delta_secs)
            .unwrap_or(1.0 / 120.0)
            .max(f32::EPSILON);
        let impact_impulse = contacts
            .as_deref()
            .map(|graph| {
                let body_impulse = graph
                    .contact_pairs_with(entity)
                    .filter(|pair| pair.is_touching())
                    .map(|pair| pair.total_normal_impulse_magnitude())
                    .sum::<f32>();
                let attached_impulse = colliders
                    .into_iter()
                    .flat_map(|body_colliders| body_colliders.iter())
                    .map(|collider| {
                        graph
                            .contact_pairs_with(collider)
                            .filter(|pair| pair.is_touching())
                            .map(|pair| pair.total_normal_impulse_magnitude())
                            .sum::<f32>()
                    })
                    .sum::<f32>();
                body_impulse + attached_impulse
            })
            .unwrap_or_default();
        let impact_force = collision_force_newtons(impact_impulse, physics_delta);

        let impact_threshold = holdable.break_force_n + holdable.mass_kg * 9.81;
        if impact_force >= impact_threshold {
            holdable.held = false;
            holdable.settle_time = 0.0;
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(
                angular_damping,
                &mut commands,
                entity,
                DEFAULT_ANGULAR_DAMPING,
            );
            release_held_body(
                &mut commands,
                entity,
                &mut transform,
                colliders,
                &blockers.collider_shapes,
                &spatial,
            );
            held.entity = None;
            held.gamepad_controlled = false;
            crate::logging::note(
                "world_interaction",
                "A hard collision released the held object",
            );
        } else if blocked
            || (held.gamepad_controlled && !gamepad_trigger_pressed)
            || (!held.gamepad_controlled && !mouse.pressed(MouseButton::Right))
        {
            holdable.held = false;
            holdable.settle_time = 0.0;
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(
                angular_damping,
                &mut commands,
                entity,
                DEFAULT_ANGULAR_DAMPING,
            );
            release_held_body(
                &mut commands,
                entity,
                &mut transform,
                colliders,
                &blockers.collider_shapes,
                &spatial,
            );
            held.entity = None;
            held.gamepad_controlled = false;
        } else {
            let (Some((_, player_transform)), Some(camera)) = (player, camera) else {
                holdable.held = false;
                holdable.settle_time = 0.0;
                if let Some(mut force) = force {
                    force.0 = Vec3::ZERO;
                }
                set_angular_damping(
                    angular_damping,
                    &mut commands,
                    entity,
                    DEFAULT_ANGULAR_DAMPING,
                );
                release_held_body(
                    &mut commands,
                    entity,
                    &mut transform,
                    colliders,
                    &blockers.collider_shapes,
                    &spatial,
                );
                held.entity = None;
                held.gamepad_controlled = false;
                return;
            };
            let rotate_with_gamepad = held.gamepad_controlled && gamepad_trigger_pressed;
            if keys.pressed(KeyCode::ControlLeft)
                || keys.pressed(KeyCode::ControlRight)
                || rotate_with_gamepad
            {
                let previous_transform = *transform;
                let delta = if rotate_with_gamepad {
                    mouse_delta + gamepad_stick_delta
                } else {
                    mouse_delta
                };
                rotate_held_object(&mut transform, camera, delta);
                if !held_rotation_is_clear(
                    &previous_transform,
                    transform.rotation,
                    colliders,
                    &blockers.collider_shapes,
                    &spatial,
                    entity,
                ) {
                    transform.rotation = previous_transform.rotation;
                }
                if let Some(mut angular_velocity) = angular_velocity {
                    angular_velocity.0 = Vec3::ZERO;
                }
            }
            let target = hold_target(player_transform.translation, camera, held.distance_m);
            let target = clamp_held_target(
                target,
                transform.translation,
                colliders,
                &blockers.collider_shapes,
                &spatial,
                entity,
            );
            transform.translation = smooth_held_translation(
                transform.translation,
                target,
                controller.time.delta_secs(),
            );
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(angular_damping, &mut commands, entity, HELD_ANGULAR_DAMPING);
            holdable.settle_time = 0.0;
        }
    }

    if held.entity.is_none()
        && blockers.openable.dragging.is_none()
        && !blocked
        && (mouse.just_pressed(MouseButton::Right) || gamepad_trigger_just_pressed)
    {
        if let (Some((player_entity, player_transform)), Some(camera)) = (player, camera) {
            let ray_direction = camera.forward();
            let camera_offset = camera.translation - player_transform.translation;
            let ray_distance = camera_offset.length() + PLAYER_REACH_METERS;
            let filter = SpatialQueryFilter::from_excluded_entities([player_entity]);
            if let Some(hit) = spatial.cast_ray(
                camera.translation,
                ray_direction,
                ray_distance,
                true,
                &filter,
            ) {
                let target_entity = blockers
                    .collider_bodies
                    .get(hit.entity)
                    .map_or(hit.entity, |collider| collider.body);
                let owned_by_other = controller
                    .network_owners
                    .get(target_entity)
                    .is_ok_and(|owner| owner.0 != local_player_id);
                if !owned_by_other {
                    if let Ok((
                        target,
                        mut target_transform,
                        mut holdable,
                        _,
                        _,
                        _,
                        _,
                        _,
                        colliders,
                        storage,
                        battery,
                        solar_panel,
                    )) = objects.get_mut(target_entity)
                    {
                        if player_transform
                            .translation
                            .distance(target_transform.translation)
                            <= PLAYER_REACH_METERS
                            && holdable_is_available(
                                storage,
                                battery,
                                solar_panel,
                                wires.as_deref(),
                            )
                        {
                            let colliders_ready = colliders.is_some_and(|body_colliders| {
                                body_colliders.iter().next().is_some()
                            });
                            if !colliders_ready
                                || !depenetrate_held_object(
                                    &mut target_transform,
                                    colliders,
                                    &blockers.collider_shapes,
                                    &spatial,
                                    target,
                                )
                            {
                                crate::logging::warning(
                                    "world_interaction",
                                    "Cannot pick up this object until its collision shape is ready and clear",
                                );
                            } else {
                                let distance = player_transform
                                    .translation
                                    .distance(target_transform.translation)
                                    .clamp(MIN_HOLD_DISTANCE_METERS, PLAYER_REACH_METERS);
                                holdable.held = true;
                                holdable.settle_time = 0.0;
                                held.entity = Some(target);
                                held.distance_m = distance;
                                held.gamepad_controlled = gamepad_trigger_just_pressed
                                    && !mouse.just_pressed(MouseButton::Right);
                                commands.entity(target).insert((
                                    RigidBody::Kinematic,
                                    LinearVelocity::ZERO,
                                    AngularVelocity::ZERO,
                                    AngularDamping(HELD_ANGULAR_DAMPING),
                                    ConstantForce::default(),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    if held.entity.is_some() && !blocked {
        let steps = scroll.read().map(scroll_steps).sum::<f32>();
        held.distance_m = adjusted_hold_distance(held.distance_m, steps);
    } else {
        for _ in scroll.read() {}
    }

    let Some(contacts) = contacts.as_deref() else {
        return;
    };
    for (
        entity,
        _,
        mut holdable,
        force,
        velocity,
        angular_velocity,
        rigid_body,
        _,
        colliders,
        ..,
    ) in &mut objects
    {
        if holdable.held || Some(entity) == held.entity {
            continue;
        }
        if rigid_body.is_some_and(|body| *body == RigidBody::Static) {
            continue;
        }
        let touching = contacts
            .contact_pairs_with(entity)
            .any(|pair| pair.is_touching())
            || colliders
                .into_iter()
                .flat_map(|body_colliders| body_colliders.iter())
                .any(|collider| {
                    contacts
                        .contact_pairs_with(collider)
                        .any(|pair| pair.is_touching())
                });
        let linear_speed = velocity.map_or(f32::INFINITY, |velocity| velocity.length());
        let angular_speed = angular_velocity.map_or(f32::INFINITY, |velocity| velocity.length());
        if touching
            && linear_speed <= SETTLE_SPEED_METERS_PER_SECOND
            && angular_speed <= SETTLE_SPEED_METERS_PER_SECOND
        {
            holdable.settle_time += controller.time.delta_secs();
            if holdable.settle_time >= SETTLE_TIME_SECONDS {
                holdable.settle_time = 0.0;
                if let Some(mut force) = force {
                    force.0 = Vec3::ZERO;
                }
                commands.entity(entity).insert(RigidBody::Static);
            }
        } else {
            holdable.settle_time = 0.0;
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ControllerInteractionInput<'w, 's> {
    time: Res<'w, Time>,
    gamepads: Query<'w, 's, &'static Gamepad>,
    session: Option<Res<'w, crate::multiplayer::MultiplayerSession>>,
    network_owners: Query<'w, 's, &'static NetworkInteractionOwner>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct InteractionBlockers<'w, 's> {
    editor: Res<'w, EditorState>,
    inventory: Res<'w, InventoryMenu>,
    radial: Res<'w, RadialMenu>,
    job_board: Res<'w, JobBoardMenu>,
    shop: Res<'w, ShopMenu>,
    vehicle_menu: Res<'w, VehicleMenu>,
    placement: Res<'w, ToolPlacementState>,
    adjustment: Res<'w, PlacedToolAdjustment>,
    driving: Res<'w, Driving>,
    wire_mode: Option<Res<'w, WireModeState>>,
    drone_flight: Option<Res<'w, DroneFlightState>>,
    walkie_talkie: Option<Res<'w, WalkieTalkieState>>,
    surveying: Option<Res<'w, SurveyingController>>,
    openable: ResMut<'w, OpenableInteractionState>,
    collider_bodies: Query<'w, 's, &'static ColliderOf>,
    collider_shapes: Query<'w, 's, (&'static Collider, &'static GlobalTransform)>,
}

impl InteractionBlockers<'_, '_> {
    fn is_blocked(&self) -> bool {
        self.editor.open
            || self.inventory.open
            || self.radial.open
            || self.job_board.open
            || self.shop.open
            || self.vehicle_menu.open
            || self.placement.active
            || self.adjustment.active
            || self.driving.vehicle.is_some()
            || self.wire_mode.as_ref().is_some_and(|state| state.active)
            || self.drone_flight.as_ref().is_some_and(|state| state.active)
            || self.walkie_talkie.as_ref().is_some_and(|state| state.open)
            || self.surveying.as_ref().is_some_and(|state| state.open)
    }
}

pub(crate) fn holdable_is_available(
    storage: Option<&StorageContainerInventory>,
    battery: Option<&CarBattery>,
    solar_panel: Option<&SolarPanel>,
    wires: Option<&WireNetwork>,
) -> bool {
    !storage.is_some_and(|storage| !storage.is_empty())
        && !battery
            .map(CarBattery::id)
            .or_else(|| solar_panel.map(SolarPanel::id))
            .is_some_and(|id| wires.is_some_and(|wires| wires.has_attached_cable(id)))
}

fn hold_target(player_position: Vec3, camera: &Transform, distance_m: f32) -> Vec3 {
    let forward = camera.forward().as_vec3();
    let camera_offset = camera.translation - player_position;
    let projected_offset = camera_offset.dot(forward);
    let perpendicular_sq = (camera_offset.length_squared() - projected_offset.powi(2)).max(0.0);
    let distance_along_ray =
        (-projected_offset + (distance_m.powi(2) - perpendicular_sq).max(0.0).sqrt()).max(0.0);
    camera.translation + forward * distance_along_ray
}

fn clamp_held_target(
    target: Vec3,
    current_position: Vec3,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> Vec3 {
    let displacement = target - current_position;
    let distance = displacement.length();
    let Ok(direction) = Dir3::new(displacement) else {
        return current_position;
    };
    let mut excluded_entities = vec![body];
    if let Some(colliders) = colliders {
        excluded_entities.extend(colliders.iter());
    }
    let filter = SpatialQueryFilter::from_excluded_entities(excluded_entities);
    let mut safe_distance = distance;

    if let Some(colliders) = colliders {
        for collider_entity in colliders.iter() {
            let Ok((collider, transform)) = collider_shapes.get(collider_entity) else {
                continue;
            };
            let mut config = ShapeCastConfig::from_max_distance(safe_distance);
            config.target_distance = HOLD_COLLISION_CLEARANCE_METERS;
            if let Some(hit) = spatial.cast_shape(
                collider,
                transform.translation(),
                transform.rotation(),
                direction,
                &config,
                &filter,
            ) {
                safe_distance =
                    safe_distance.min((hit.distance - HOLD_COLLISION_CLEARANCE_METERS).max(0.0));
            }
        }
    }

    current_position + *direction * safe_distance
}

/// Eases a held object toward its collision-safe target without frame-rate jumps.
fn smooth_held_translation(current: Vec3, target: Vec3, delta_secs: f32) -> Vec3 {
    let offset = target - current;
    let distance = offset.length();
    if !distance.is_finite() || !delta_secs.is_finite() || delta_secs <= 0.0 {
        return current;
    }
    if distance <= 0.001 {
        return target;
    }

    let delta_secs = delta_secs.min(HOLD_FOLLOW_MAX_DELTA_SECONDS);
    let eased_step = distance * (1.0 - (-HOLD_FOLLOW_RESPONSE_PER_SECOND * delta_secs).exp());
    let max_step = HOLD_FOLLOW_SPEED_METERS_PER_SECOND * delta_secs;
    current + offset * (eased_step.min(max_step) / distance)
}

fn rotate_held_object(transform: &mut Transform, camera: &Transform, mouse_delta: Vec2) {
    let yaw = Quat::from_rotation_y(-mouse_delta.x * HELD_ROTATION_RADIANS_PER_PIXEL);
    let pitch = Quat::from_axis_angle(
        camera.right().as_vec3(),
        -mouse_delta.y * HELD_ROTATION_RADIANS_PER_PIXEL,
    );
    transform.rotation = yaw * pitch * transform.rotation;
}

fn held_rotation_is_clear(
    transform: &Transform,
    candidate_rotation: Quat,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    held_pose_is_clear(
        transform,
        transform.translation,
        candidate_rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    )
}

fn held_pose_is_clear(
    transform: &Transform,
    candidate_translation: Vec3,
    candidate_rotation: Quat,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    let Some(colliders) = colliders else {
        return false;
    };
    let mut excluded_entities = vec![body];
    excluded_entities.extend(colliders.iter());
    let filter = SpatialQueryFilter::from_excluded_entities(excluded_entities);

    let mut checked_any = false;
    for collider_entity in colliders.iter() {
        let Ok((collider, global_transform)) = collider_shapes.get(collider_entity) else {
            continue;
        };
        checked_any = true;
        let local_position = (transform.rotation.inverse()
            * (global_transform.translation() - transform.translation))
            / transform.scale;
        let local_rotation = transform.rotation.inverse() * global_transform.rotation();
        let candidate_position =
            candidate_translation + candidate_rotation * (local_position * transform.scale);
        let candidate_collider_rotation = candidate_rotation * local_rotation;
        if !spatial
            .shape_intersections(
                collider,
                candidate_position,
                candidate_collider_rotation,
                &filter,
            )
            .is_empty()
        {
            return false;
        }
    }
    checked_any
}

fn depenetrate_held_object(
    transform: &mut Transform,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    if held_pose_is_clear(
        transform,
        transform.translation,
        transform.rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    ) {
        return true;
    }

    let original_translation = transform.translation;
    let is_clear_at_height = |height: f32| {
        held_pose_is_clear(
            transform,
            original_translation + Vec3::Y * height,
            transform.rotation,
            colliders,
            collider_shapes,
            spatial,
            body,
        )
    };
    if !is_clear_at_height(MAX_HOLD_RECOVERY_METERS) {
        return false;
    }

    let mut low = 0.0;
    let mut high = MAX_HOLD_RECOVERY_METERS;
    for _ in 0..HOLD_RECOVERY_ITERATIONS {
        let midpoint = (low + high) * 0.5;
        if is_clear_at_height(midpoint) {
            high = midpoint;
        } else {
            low = midpoint;
        }
    }

    let recovered_translation =
        original_translation + Vec3::Y * (high + HOLD_COLLISION_CLEARANCE_METERS);
    if held_pose_is_clear(
        transform,
        recovered_translation,
        transform.rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    ) {
        transform.translation = recovered_translation;
        true
    } else {
        false
    }
}

fn release_held_body(
    commands: &mut Commands,
    entity: Entity,
    transform: &mut Transform,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
) {
    depenetrate_held_object(transform, colliders, collider_shapes, spatial, entity);
    commands
        .entity(entity)
        .insert(dynamic_release_components(transform));
}

fn dynamic_release_components(
    transform: &Transform,
) -> (
    RigidBody,
    Position,
    Rotation,
    LinearVelocity,
    AngularVelocity,
) {
    (
        RigidBody::Dynamic,
        Position::new(transform.translation),
        Rotation::from(transform.rotation),
        LinearVelocity::ZERO,
        AngularVelocity::ZERO,
    )
}

fn set_angular_damping(
    damping: Option<Mut<'_, AngularDamping>>,
    commands: &mut Commands,
    entity: Entity,
    value: f32,
) {
    if let Some(mut damping) = damping {
        damping.0 = value;
    } else {
        commands.entity(entity).insert(AngularDamping(value));
    }
}

fn scroll_steps(event: &MouseWheel) -> f32 {
    let steps = match event.unit {
        MouseScrollUnit::Line => event.y,
        MouseScrollUnit::Pixel => event.y / 100.0,
    };
    if steps.is_finite() {
        steps
    } else {
        0.0
    }
}

fn adjusted_hold_distance(current: f32, steps: f32) -> f32 {
    (current + steps * HOLD_DISTANCE_STEP_METERS)
        .clamp(MIN_HOLD_DISTANCE_METERS, PLAYER_REACH_METERS)
}

fn collision_force_newtons(impulse_ns: f32, physics_delta: f32) -> f32 {
    if impulse_ns.is_finite() && physics_delta.is_finite() && physics_delta > 0.0 {
        impulse_ns / physics_delta
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::AssetPlugin;
    use bevy::ecs::system::SystemState;
    use bevy::time::TimeUpdateStrategy;

    #[test]
    fn bowser_nozzle_collider_can_be_hit_at_its_visible_position() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
            crate::fuel_bowser::FuelBowserPlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_resource::<HeldObject>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f32(1.0 / 60.0),
        ))
        .insert_resource(crate::inventory::parse_item_catalog(include_str!(
            "../../data/items.xml"
        )))
        .add_systems(Update, initialize_holdable_physics);

        let root = app
            .world_mut()
            .spawn((
                PlacedToolProp {
                    item_id: 9019,
                    owner: Entity::PLACEHOLDER,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                Transform::default(),
            ))
            .id();
        let nozzle = app
            .world_mut()
            .spawn((
                ChildOf(root),
                Name::new("fuel_nozzle"),
                Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::splat(0.05)),
            ))
            .id();
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        for _ in 0..2 {
            app.world_mut()
                .spawn((ChildOf(nozzle), Mesh3d(mesh.clone()), Transform::default()));
        }
        for (name, translation) in [
            ("fuel_hose_start_point", Vec3::new(0.0, 2.0, 0.0)),
            ("fuel_pump_nozzle_hose_in_point", Vec3::new(0.0, 1.0, 0.2)),
            ("fuel_pump_nozzle_end.001", Vec3::new(0.0, 1.0, -0.2)),
        ] {
            app.world_mut().spawn((
                ChildOf(root),
                Name::new(name),
                Transform::from_translation(translation),
            ));
        }

        app.finish();
        app.cleanup();
        for _ in 0..8 {
            app.update();
        }
        let world = app.world_mut();
        let mut holdables = world.query_filtered::<(Entity, &Transform), With<HoldableObject>>();
        let (body, transform) = holdables.single(world).unwrap();
        let origin = transform.translation + Vec3::Z * 2.0;
        let mut state = SystemState::<SpatialQuery>::new(world);
        let spatial = state.get(world).expect("spatial query is ready");
        let hit = spatial
            .cast_ray(
                origin,
                Dir3::NEG_Z,
                3.0,
                true,
                &SpatialQueryFilter::default(),
            )
            .expect("the nozzle collider should be hittable at its mesh");
        let hit_body = world
            .get::<ColliderOf>(hit.entity)
            .map_or(hit.entity, |collider| collider.body);
        assert_eq!(hit_body, body);
    }

    #[test]
    fn sensor_colliders_remain_pickable_by_the_interaction_ray() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f32(1.0 / 60.0),
        ));
        let nozzle = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(0.3, 0.3, 0.3),
                Sensor,
                Transform::from_xyz(0.0, 1.0, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }
        let world = app.world_mut();
        let mut state = SystemState::<SpatialQuery>::new(world);
        let spatial = state.get(world).unwrap();
        let hit = spatial
            .cast_ray(
                Vec3::new(0.0, 1.0, 2.0),
                Dir3::NEG_Z,
                3.0,
                true,
                &SpatialQueryFilter::default(),
            )
            .expect("sensor should remain raycastable");
        assert_eq!(
            world
                .get::<ColliderOf>(hit.entity)
                .map_or(hit.entity, |collider| collider.body),
            nozzle
        );
    }

    #[test]
    fn object_snapshots_split_under_the_message_limit_and_reassemble_in_order() {
        let objects = (0..32)
            .map(|index| {
                serde_json::json!({
                    "network_id": Uuid::new_v4().to_string(),
                    "item_id": index,
                    "padding": "x".repeat(1_024),
                })
            })
            .collect::<Vec<_>>();
        let transfer_id = Uuid::new_v4();

        let chunks = chunk_world_objects(objects.clone(), transfer_id, true).unwrap();

        assert!(chunks.len() > 1);
        for (index, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.transfer_id, transfer_id.to_string());
            assert_eq!(chunk.chunk_index, index as u32);
            assert_eq!(chunk.chunk_count, chunks.len() as u32);
            assert!(serde_json::to_vec(chunk).unwrap().len() <= WORLD_OBJECT_SNAPSHOT_CHUNK_BYTES);
        }
        assert_eq!(
            chunks
                .into_iter()
                .flat_map(|chunk| chunk.objects)
                .collect::<Vec<_>>(),
            objects
        );
    }

    #[test]
    fn interaction_pose_rejects_invalid_values_and_normalizes_rotation() {
        assert!(
            validated_interaction_pose([f32::NAN, 0.0, 0.0], Quat::IDENTITY.to_array(), None)
                .is_none()
        );
        assert!(validated_interaction_pose([0.0; 3], [0.0; 4], None).is_none());
        assert!(
            validated_interaction_pose([0.0; 3], Quat::IDENTITY.to_array(), Some(361.0)).is_none()
        );

        let (_, rotation) =
            validated_interaction_pose([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 2.0], None).unwrap();
        assert!(rotation.abs_diff_eq(Quat::IDENTITY, 0.0001));
    }

    #[test]
    fn multiplayer_interaction_only_accepts_holdables_or_hinges() {
        let mut world = World::new();
        let ordinary_prop = world.spawn_empty().id();
        let holdable = world
            .spawn(HoldableObject::new(0.25, 2.0, 500.0).unwrap())
            .id();
        let openable = world.spawn(OpenableHinge::default()).id();

        assert!(!network_object_can_be_interacted(
            &world,
            ordinary_prop,
            None
        ));
        assert!(network_object_can_be_interacted(&world, holdable, None));
        assert!(network_object_can_be_interacted(
            &world,
            openable,
            Some(0.0)
        ));
        assert!(!network_object_can_be_interacted(&world, openable, None));
    }

    #[test]
    fn ray_hits_only_the_openable_mesh_bounds() {
        let bounds_min = Vec3::new(-0.5, -1.0, -0.1);
        let bounds_max = Vec3::new(0.5, 1.0, 0.1);
        assert_eq!(
            ray_aabb_distance(
                Vec3::new(0.0, 0.0, 2.0),
                Vec3::NEG_Z,
                bounds_min,
                bounds_max
            ),
            Some(1.9)
        );
        assert_eq!(
            ray_aabb_distance(
                Vec3::new(0.6, 0.0, 2.0),
                Vec3::NEG_Z,
                bounds_min,
                bounds_max
            ),
            None
        );
    }

    #[test]
    fn openable_target_uses_surface_reach_not_ground_level_model_origin() {
        let player_position = Vec3::ZERO;
        let camera_position = Vec3::new(0.0, 1.0, 0.0);
        let model_origin = Vec3::new(0.0, 0.0, -3.5);
        let bounds_min = Vec3::new(-0.5, 0.5, -4.0);
        let bounds_max = Vec3::new(0.5, 1.5, -3.0);
        let distance = openable_target_distance(
            camera_position,
            Vec3::NEG_Z,
            bounds_min,
            bounds_max,
            PLAYER_REACH_METERS + camera_position.distance(player_position),
        );

        assert!(model_origin.distance(player_position) > PLAYER_REACH_METERS);
        assert!(distance.is_some());
    }

    #[test]
    fn openable_target_bounds_include_mesh_primitive_children() {
        let mut world = World::new();
        let root = world
            .spawn((Name::new("door"), GlobalTransform::default()))
            .id();
        for x in [-1.0, 2.0] {
            let primitive = world
                .spawn((
                    Aabb {
                        center: Vec3A::ZERO,
                        half_extents: Vec3A::splat(0.5),
                    },
                    GlobalTransform::from(Transform::from_xyz(x, 0.0, 0.0)),
                ))
                .id();
            world.entity_mut(root).add_child(primitive);
        }

        let mut node_query = world.query::<(
            Option<&Name>,
            Option<&Children>,
            Option<&Aabb>,
            Option<&GlobalTransform>,
        )>();
        let bounds = openable_node_bounds(root, &node_query.query(&world));
        assert_eq!(
            bounds,
            Some((Vec3::new(-1.5, -0.5, -0.5), Vec3::new(2.5, 0.5, 0.5)))
        );
    }

    #[test]
    fn openable_rotation_stays_within_configured_limits() {
        assert_eq!(next_openable_angle(80.0, 25.0, -90.0, 90.0), 90.0);
        assert_eq!(next_openable_angle(-80.0, -25.0, -90.0, 90.0), -90.0);
        assert!((hinge_rotation("y", 90.0) * Vec3::X).distance(Vec3::NEG_Z) < 0.0001);
    }

    #[test]
    fn dragging_an_openable_rotates_only_its_configured_mesh_node() {
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Door</item_name><item_id>9017</item_id><weight>25</weight>
                    <openable_node>door</openable_node><openable_rotation_axis>y</openable_rotation_axis>
                    <openable_min_angle_degrees>-90</openable_min_angle_degrees>
                    <openable_max_angle_degrees>90</openable_max_angle_degrees>
                    <openable_drag_degrees_per_pixel>0.5</openable_drag_degrees_per_pixel>
                </item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog)
            .init_resource::<OpenableInteractionState>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<Time>()
            .add_message::<MouseMotion>()
            .add_systems(Update, update_openable_hinges);
        let owner = app.world_mut().spawn_empty().id();
        let prop = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9017,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                OpenableHinge::default(),
            ))
            .id();
        let door = app
            .world_mut()
            .spawn((Name::new("door"), Transform::default()))
            .id();
        let frame = app
            .world_mut()
            .spawn((Name::new("doorframe"), Transform::default()))
            .id();
        app.world_mut().entity_mut(prop).add_child(door);
        app.world_mut().entity_mut(prop).add_child(frame);
        app.update();

        app.world_mut()
            .resource_mut::<OpenableInteractionState>()
            .dragging = Some(prop);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(100.0, 0.0),
        });
        app.update();

        let angle = app
            .world()
            .get::<OpenableHinge>(prop)
            .unwrap()
            .angle_degrees;
        assert_eq!(angle, 50.0);
        let door_rotation = app.world().get::<Transform>(door).unwrap().rotation;
        let frame_rotation = app.world().get::<Transform>(frame).unwrap().rotation;
        assert!(door_rotation.abs_diff_eq(Quat::from_rotation_y(50.0_f32.to_radians()), 0.0001));
        assert!(frame_rotation.abs_diff_eq(Quat::IDENTITY, 0.0001));
    }

    #[test]
    fn holdable_rejects_invalid_physics_configuration() {
        assert!(HoldableObject::new(0.0, 1.0, 500.0).is_err());
        assert!(HoldableObject::new(0.25, f32::INFINITY, 500.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 0.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 500.0).is_ok());
    }

    #[test]
    fn held_rotation_cannot_turn_model_colliders_into_the_ground() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ));
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(2.0, 1.0, 0.5),
                Transform::from_xyz(0.0, 1.0, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let transform = app.world().get::<Transform>(body).unwrap();
        let colliders = app.world().get::<RigidBodyColliders>(body);
        let candidate_rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);

        assert!(held_rotation_is_clear(
            transform,
            transform.rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(!held_rotation_is_clear(
            transform,
            candidate_rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
    }

    #[test]
    fn pickup_recovers_a_model_collider_that_starts_inside_the_ground() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ));
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(0.5, 1.0, 0.5),
                Transform::from_xyz(0.0, 0.25, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let mut transform = *app.world().get::<Transform>(body).unwrap();
        let original_transform = transform;
        let colliders = app.world().get::<RigidBodyColliders>(body);

        assert!(!held_pose_is_clear(
            &transform,
            transform.translation,
            transform.rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(depenetrate_held_object(
            &mut transform,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(transform.translation.y > 0.5);
        assert!(
            held_pose_is_clear(
                &original_transform,
                transform.translation,
                transform.rotation,
                colliders,
                &collider_shapes,
                &spatial,
                body,
            ),
            "recovered pose still overlaps at y={}",
            transform.translation.y
        );
    }

    #[test]
    fn released_battery_box_proxy_lands_on_the_ground() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ));
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::compound(vec![(
                    Vec3::Y * 0.11,
                    Quat::IDENTITY,
                    Collider::cuboid(0.22, 0.22, 0.35),
                )]),
                Mass(18.0),
                Transform::from_xyz(0.0, -0.1, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut transform = *app.world().get::<Transform>(body).unwrap();
        {
            let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
                SystemState::new(app.world_mut());
            let (spatial, collider_shapes) = state.get(app.world()).unwrap();
            let colliders = app.world().get::<RigidBodyColliders>(body);
            assert!(depenetrate_held_object(
                &mut transform,
                colliders,
                &collider_shapes,
                &spatial,
                body,
            ));
        }
        app.world_mut().entity_mut(body).insert((
            RigidBody::Kinematic,
            Position::new(transform.translation),
            Rotation::from(transform.rotation),
        ));
        app.update();

        let held_transform = *app.world().get::<Transform>(body).unwrap();
        app.world_mut()
            .entity_mut(body)
            .insert(dynamic_release_components(&held_transform));
        for _ in 0..120 {
            app.update();
        }

        let final_height = app.world().get::<Transform>(body).unwrap().translation.y;
        assert!(
            (-0.02..0.08).contains(&final_height),
            "released body did not settle on the floor: y={final_height}"
        );
    }

    #[test]
    fn placed_models_use_static_mesh_based_physics_bodies() {
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Drone</item_name><item_id>9013</item_id><weight>0.8</weight>
                    <placement_model>3D/misc/drone.glb</placement_model>
                    <hold_mass_kg>2.5</hold_mass_kg>
                </item>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><placement_model>3D/misc/total_station.glb</placement_model>
                    <holdable>false</holdable>
                </item>
                <item><item_name>Car Battery</item_name><item_id>9015</item_id>
                    <weight>18</weight><placement_model>3D/misc/car_battery.glb</placement_model>
                    <hold_collider_box size_x="0.22" size_y="0.22" size_z="0.35" offset_y="0.11"/>
                </item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog).add_systems(
            Update,
            (register_placed_holdables, initialize_holdable_physics).chain(),
        );
        let owner = app.world_mut().spawn_empty().id();
        let entity = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9013,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let fixed = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9003,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let battery = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9015,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let custom = app
            .world_mut()
            .spawn((
                Transform::default(),
                HoldableObject::new(0.2, 1.0, 500.0).unwrap(),
            ))
            .id();

        app.update();

        assert_eq!(
            app.world().get::<RigidBody>(entity),
            Some(&RigidBody::Static)
        );
        assert!(app
            .world()
            .get::<ColliderConstructorHierarchy>(entity)
            .is_some());
        assert!(app.world().get::<HoldableObject>(entity).is_some());
        assert_eq!(app.world().get::<Mass>(entity).unwrap().0, 2.5);
        assert!(app.world().get::<Collider>(entity).is_none());
        assert_eq!(
            app.world().get::<RigidBody>(battery),
            Some(&RigidBody::Static)
        );
        assert!(app.world().get::<Collider>(battery).is_some());
        assert!(app
            .world()
            .get::<ColliderConstructorHierarchy>(battery)
            .is_none());
        assert_eq!(app.world().get::<Mass>(battery).unwrap().0, 18.0);
        assert!(app.world().get::<HoldableObject>(fixed).is_none());
        assert!(app.world().get::<RigidBody>(fixed).is_none());
        assert!(app.world().get::<Collider>(custom).is_some());
    }

    #[test]
    fn held_collision_sweep_stops_before_solid_geometry() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::cuboid(0.5, 0.5, 0.5),
                Transform::default(),
            ))
            .id();
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(1.0, 1.0, 1.0),
            Transform::from_xyz(2.0, 0.0, 0.0),
        ));
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let target = clamp_held_target(
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::ZERO,
            app.world().get::<RigidBodyColliders>(body),
            &collider_shapes,
            &spatial,
            body,
        );

        assert!(
            (1.0..1.25).contains(&target.x),
            "held target did not stop at the blocker: {target:?}"
        );
    }

    #[test]
    fn held_object_eases_back_toward_aim_when_its_path_clears() {
        let frame_delta = 1.0 / 60.0;
        let held_position = Vec3::ZERO;
        let target = Vec3::new(3.0, 0.0, 0.0);
        let first_step = smooth_held_translation(held_position, target, frame_delta);

        assert!(first_step.x > held_position.x);
        assert!(
            first_step.distance(held_position)
                <= HOLD_FOLLOW_SPEED_METERS_PER_SECOND * frame_delta + f32::EPSILON
        );
        assert!(first_step.distance(target) > 2.0);

        let near_target_position = target - Vec3::X * 0.1;
        let near_target_step = smooth_held_translation(near_target_position, target, frame_delta);
        assert!(
            near_target_step.distance(near_target_position) < first_step.distance(held_position)
        );

        let mut position = held_position;
        for _ in 0..120 {
            position = smooth_held_translation(position, target, frame_delta);
        }
        assert!(position.distance(target) < 0.001);

        let after_frame_hitch = smooth_held_translation(held_position, target, 5.0);
        assert!(
            after_frame_hitch.distance(held_position)
                <= HOLD_FOLLOW_SPEED_METERS_PER_SECOND * HOLD_FOLLOW_MAX_DELTA_SECONDS
                    + f32::EPSILON
        );
    }

    #[test]
    fn held_target_tracks_camera_aim_at_the_saved_player_distance() {
        let camera =
            Transform::from_xyz(0.0, 2.0, -7.5).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
        let target = hold_target(Vec3::new(0.0, 1.0, 0.0), &camera, 2.0);
        assert!((target.distance(Vec3::new(0.0, 1.0, 0.0)) - 2.0).abs() < 0.01);
        assert!(
            camera
                .forward()
                .dot((target - camera.translation).normalize())
                > 0.999
        );
    }

    #[test]
    fn item_cannot_be_held_while_storage_is_filled_or_cabled() {
        let mut container = StorageContainerInventory::new(9007, 150.0);
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Stored item</item_name><item_id>1</item_id><weight>1</weight></item>
            </items>"#,
        );
        container.add_one(&catalog, 1).unwrap();
        assert!(!holdable_is_available(Some(&container), None, None, None));
        let wires = WireNetwork::default();
        assert!(holdable_is_available(None, None, None, Some(&wires)));
    }

    #[test]
    fn hold_distance_scroll_is_clamped_to_reach() {
        let close = adjusted_hold_distance(
            1.0,
            scroll_steps(&MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.0,
                y: -100.0,
                window: Entity::PLACEHOLDER,
                phase: bevy::input::touch::TouchPhase::Moved,
            }),
        );
        let far = adjusted_hold_distance(2.0, 100.0);
        assert_eq!(close, MIN_HOLD_DISTANCE_METERS);
        assert_eq!(far, PLAYER_REACH_METERS);
    }

    #[test]
    fn contact_impulse_is_converted_to_force_using_physics_step() {
        assert_eq!(collision_force_newtons(6.0, 0.01), 600.0);
        assert_eq!(collision_force_newtons(6.0, 0.0), 0.0);
        assert!(
            collision_force_newtons(12.0, 1.0 / 60.0)
                < crate::inventory::DEFAULT_HOLD_BREAK_FORCE_NEWTONS
        );
        assert!(
            collision_force_newtons(40.0, 1.0 / 60.0)
                >= crate::inventory::DEFAULT_HOLD_BREAK_FORCE_NEWTONS
        );
    }

    #[test]
    fn hold_target_preserves_distance_for_first_person_camera_offset() {
        let camera = Transform::from_xyz(0.0, 1.72, 0.0).looking_to(Dir3::NEG_Z, Vec3::Y);
        let target = hold_target(Vec3::new(0.0, 1.0, 0.0), &camera, 2.0);
        assert!((target.distance(Vec3::new(0.0, 1.0, 0.0)) - 2.0).abs() < 0.01);
    }

    #[test]
    fn ctrl_mouse_rotation_changes_both_object_axes() {
        let camera = Transform::default();
        let mut object = Transform::default();
        rotate_held_object(&mut object, &camera, Vec2::new(100.0, 50.0));
        assert!(object.rotation.dot(Quat::IDENTITY).abs() < 0.999);
        assert!(object.rotation.is_finite());
    }

    #[test]
    fn model_based_objects_keep_their_original_mesh_collider_source() {
        let object = HoldableObject::from_model(2.5, 500.0).unwrap();
        assert!(object.model_colliders);
        assert!(HoldableObject::from_model(f32::INFINITY, 500.0).is_err());
    }
}
