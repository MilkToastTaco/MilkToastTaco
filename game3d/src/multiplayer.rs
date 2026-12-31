//! LAN session controls and authoritative on-foot player synchronization.

use bevy::ecs::message::MessageWriter;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use mtt_multiplayer::{
    ClientEvent, HostEvent, HostSettings, LanClient, LanHost, PlayerInput, PlayerSnapshot,
};
pub use mtt_multiplayer::{MAX_PLAYERS, MIN_PLAYERS};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::configuration::{GameConfiguration, NAME_TAG_DISTANCE_MAX_M, NAME_TAG_DISTANCE_MIN_M};
use crate::maps::TerrainHeights;
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::player::{FollowCamera, Player, PlayerVelocity, STAND_OFFSET};
use crate::terrain::HeightSource;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const WALK_SPEED: f32 = 6.0;
const SPRINT_MULTIPLIER: f32 = 1.8;
const GRAVITY: f32 = 22.0;
const JUMP_SPEED: f32 = 8.5;
const CLIENT_INTERPOLATION_DELAY: Duration = Duration::from_millis(100);
const MAX_CLIENT_SNAPSHOTS: usize = 8;
const MAX_PREDICTED_INPUTS: usize = 128;
const PREDICTION_CORRECTION_THRESHOLD: f32 = 0.2;
const GENTLE_CORRECTION_FACTOR: f32 = 0.35;
const NAME_TAG_SETTINGS_TOPIC: &str = "multiplayer.name_tags.settings";
const NAME_TAG_SETTINGS_SYNC_INTERVAL_SECONDS: f32 = 0.1;

/// The role this Game3D process has in its current LAN session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionMode {
    #[default]
    Offline,
    Hosting,
    Joined,
}

/// A connected player's stable identity and host/client role.
#[derive(Clone, Debug)]
pub struct PlayerListing {
    /// Player's Launcher profile name.
    pub name: String,
    /// Whether this player is the session host.
    pub host: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedPlayer {
    name: String,
    position: [f32; 3],
    yaw: f32,
}

#[derive(Resource, Default)]
pub(crate) struct MultiplayerSaveRecords {
    players: BTreeMap<String, SavedPlayer>,
}

/// Session state shared by the F3 panel, input path, and LAN synchronization.
#[derive(Resource)]
pub struct MultiplayerSession {
    pub(crate) mode: SessionMode,
    pub(crate) player_name: String,
    pub(crate) game_name: String,
    pub(crate) max_players: u8,
    pub(crate) world_name: String,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    player_id: u64,
    players: BTreeMap<u64, PlayerListing>,
    avatars: BTreeMap<u64, Entity>,
    host: Option<Mutex<LanHost>>,
    client: Option<Mutex<LanClient>>,
    client_disconnected: bool,
    stop_host_requested: bool,
    client_snapshots: VecDeque<TimedPlayerSnapshot>,
    next_input_sequence: u64,
    last_acknowledged_input_sequence: u64,
    predicted_inputs: VecDeque<PredictedInput>,
    oldest_dropped_input_sequence: Option<u64>,
    last_notified_host_error: Option<String>,
}

/// A client-side timestamped host snapshot, buffered for smooth rendering.
#[derive(Clone, Debug)]
struct TimedPlayerSnapshot {
    received_at: Instant,
    players: Vec<PlayerSnapshot>,
}

#[derive(Clone, Copy, Debug)]
struct PredictedInput {
    input: PlayerInput,
    dt: f32,
    state_after: Option<(Vec3, f32)>,
}

impl MultiplayerSession {
    pub(crate) fn offline(player_name: String) -> Self {
        let game_name = default_game_name(&player_name);
        Self {
            mode: SessionMode::Offline,
            player_name,
            game_name,
            max_players: MAX_PLAYERS,
            world_name: String::new(),
            status: "Not hosting or connected.".to_string(),
            error: None,
            player_id: 1,
            players: BTreeMap::new(),
            avatars: BTreeMap::new(),
            host: None,
            client: None,
            client_disconnected: false,
            stop_host_requested: false,
            client_snapshots: VecDeque::new(),
            next_input_sequence: 0,
            last_acknowledged_input_sequence: 0,
            predicted_inputs: VecDeque::new(),
            oldest_dropped_input_sequence: None,
            last_notified_host_error: None,
        }
    }

    pub(crate) fn joined(player_name: String, client: LanClient) -> Self {
        let player_id = client.player_id;
        let game_name = client.advertisement.game_name.clone();
        let world_name = client.advertisement.world_name.clone();
        let host_name = client.advertisement.host_name.clone();
        let mut players = BTreeMap::new();
        players.insert(
            1,
            PlayerListing {
                name: host_name,
                host: true,
            },
        );
        players.insert(
            player_id,
            PlayerListing {
                name: player_name.clone(),
                host: false,
            },
        );
        Self {
            mode: SessionMode::Joined,
            player_name,
            game_name,
            max_players: client.advertisement.max_players,
            world_name,
            status:
                "Connected to the host. Player movement, catalog vehicles, lighting, and fog follow host authority."
                    .to_string(),
            error: None,
            player_id,
            players,
            avatars: BTreeMap::new(),
            host: None,
            client: Some(Mutex::new(client)),
            client_disconnected: false,
            stop_host_requested: false,
            client_snapshots: VecDeque::new(),
            next_input_sequence: 0,
            last_acknowledged_input_sequence: 0,
            predicted_inputs: VecDeque::new(),
            oldest_dropped_input_sequence: None,
            last_notified_host_error: None,
        }
    }

    /// Current multiplayer role.
    pub fn mode(&self) -> SessionMode {
        self.mode
    }

    /// True when this process has joined another player's session.
    pub fn is_client(&self) -> bool {
        self.mode == SessionMode::Joined
    }

    /// True when this process is hosting the authoritative multiplayer world.
    pub fn is_host(&self) -> bool {
        self.mode == SessionMode::Hosting
    }

    /// True when gameplay state should be simulated and committed locally.
    pub fn is_authoritative(&self) -> bool {
        !self.is_client()
    }

    /// The stable network identity of this session's local player.
    pub fn local_player_id(&self) -> u64 {
        self.player_id
    }

    /// Find a connected player's listing by its stable network identity.
    pub fn player(&self, player_id: u64) -> Option<&PlayerListing> {
        self.players.get(&player_id)
    }

    pub fn players(&self) -> impl Iterator<Item = &PlayerListing> {
        self.players.values()
    }

    /// Iterate connected players together with their stable network identities.
    pub fn players_with_ids(&self) -> impl Iterator<Item = (u64, &PlayerListing)> {
        self.players
            .iter()
            .map(|(player_id, player)| (*player_id, player))
    }

    pub(crate) fn avatar_entity(&self, player_id: u64) -> Option<Entity> {
        self.avatars.get(&player_id).copied()
    }

    /// Iterate remote player IDs and their avatar entities for local displays.
    pub(crate) fn remote_avatars(&self) -> impl Iterator<Item = (u64, Entity)> + '_ {
        self.avatars
            .iter()
            .map(|(player_id, entity)| (*player_id, *entity))
    }

    pub(crate) fn send_input(&mut self, mut input: PlayerInput, dt: f32) -> PlayerInput {
        self.next_input_sequence = self.next_input_sequence.wrapping_add(1).max(1);
        input.sequence = self.next_input_sequence;
        if self.predicted_inputs.len() == MAX_PREDICTED_INPUTS {
            if let Some(dropped) = self.predicted_inputs.pop_front() {
                self.oldest_dropped_input_sequence
                    .get_or_insert(dropped.input.sequence);
            }
        }
        self.predicted_inputs.push_back(PredictedInput {
            input,
            dt,
            state_after: None,
        });
        if let Some(client) = &self.client {
            if let Ok(client) = client.lock() {
                client.send_input(input);
            }
        }
        input
    }

    pub(crate) fn record_predicted_state(
        &mut self,
        sequence: u64,
        position: Vec3,
        vertical_velocity: f32,
    ) {
        if let Some(predicted) = self
            .predicted_inputs
            .iter_mut()
            .find(|predicted| predicted.input.sequence == sequence)
        {
            predicted.state_after = Some((position, vertical_velocity));
        }
    }

    /// Send a client request to the authoritative host.
    pub fn send_to_host<T: Serialize>(&self, topic: &str, payload: &T) -> Result<(), String> {
        if !self.is_client() {
            return Err("only a joined client can send gameplay messages to the host".to_string());
        }
        self.client
            .as_ref()
            .ok_or_else(|| "the client connection is unavailable".to_string())?
            .lock()
            .map_err(|_| "the client connection is unavailable".to_string())?
            .send_gameplay(topic, payload)
    }

    /// Broadcast an authoritative update to all connected clients.
    pub fn broadcast_gameplay<T: Serialize>(
        &self,
        topic: &str,
        payload: &T,
    ) -> Result<usize, String> {
        if !self.is_host() {
            return Err("only the host can broadcast gameplay messages".to_string());
        }
        self.host
            .as_ref()
            .ok_or_else(|| "the host connection is unavailable".to_string())?
            .lock()
            .map_err(|_| "the host connection is unavailable".to_string())?
            .broadcast_gameplay(topic, payload)
    }

    /// Send an authoritative update to one connected client.
    pub fn send_gameplay_to_player<T: Serialize>(
        &self,
        player_id: u64,
        topic: &str,
        payload: &T,
    ) -> Result<(), String> {
        if !self.is_host() {
            return Err("only the host can send gameplay messages to a player".to_string());
        }
        self.host
            .as_ref()
            .ok_or_else(|| "the host connection is unavailable".to_string())?
            .lock()
            .map_err(|_| "the host connection is unavailable".to_string())?
            .send_gameplay_to(player_id, topic, payload)
    }

    pub(crate) fn start_host(
        &mut self,
        world_name: &str,
        world_definition_xml: &str,
    ) -> Result<(), String> {
        if self.mode != SessionMode::Offline {
            return Err("Stop the current multiplayer session before hosting.".to_string());
        }
        let settings = HostSettings {
            game_name: self.game_name.trim().to_string(),
            host_name: self.player_name.trim().to_string(),
            world_name: world_name.trim().to_string(),
            max_players: self.max_players.clamp(MIN_PLAYERS, MAX_PLAYERS),
            world_definition_xml: world_definition_xml.to_string(),
        };
        let host = LanHost::start(settings)?;
        let advertisement = host.advertisement();
        self.mode = SessionMode::Hosting;
        self.game_name = advertisement.game_name.clone();
        self.world_name = advertisement.world_name.clone();
        self.max_players = advertisement.max_players;
        self.player_id = 1;
        self.status = format!(
            "Hosting on LAN · up to {} players including you.",
            advertisement.max_players
        );
        self.error = None;
        self.last_notified_host_error = None;
        self.players.clear();
        self.players.insert(
            1,
            PlayerListing {
                name: self.player_name.clone(),
                host: true,
            },
        );
        self.host = Some(Mutex::new(host));
        Ok(())
    }

    pub(crate) fn request_stop_hosting(&mut self) {
        if self.mode == SessionMode::Hosting {
            self.host = None;
            self.mode = SessionMode::Offline;
            self.stop_host_requested = true;
            self.status = "LAN hosting stopped.".to_string();
            self.error = None;
            self.last_notified_host_error = None;
        }
    }

    pub(crate) fn request_disconnect(&mut self) {
        self.client = None;
        self.client_disconnected = true;
        self.status = "Disconnected from the host.".to_string();
    }
}

/// Gameplay data delivered by the multiplayer transport to other game systems.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct MultiplayerMessage {
    /// Identity of the client that sent this message, or player 1 (the host).
    pub from_player_id: u64,
    /// System-specific topic, such as `inventory.transfer.request`.
    pub topic: String,
    /// JSON payload decoded by the receiving gameplay system.
    pub payload: Value,
}

impl MultiplayerMessage {
    /// True when this message came from the session host (player 1).
    pub fn is_from_host(&self) -> bool {
        self.from_player_id == 1
    }

    /// Decode a message using the receiving system's own payload type.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_value(self.payload.clone())
            .map_err(|error| format!("multiplayer message payload did not match: {error}"))
    }
}

impl Default for MultiplayerSession {
    fn default() -> Self {
        Self::offline("Player".to_string())
    }
}

fn default_game_name(player_name: &str) -> String {
    let text = format!("{player_name}'s World");
    text.chars().take(32).collect()
}

pub(crate) fn player_name_from_args(args: &[String]) -> Result<String, String> {
    let mut name = None;
    for argument in args.iter().skip(1) {
        let Some(value) = argument.strip_prefix("--player-name=") else {
            continue;
        };
        if name.is_some() {
            return Err("specify --player-name only once".to_string());
        }
        mtt_multiplayer::validate_player_name(value)?;
        name = Some(value.trim().to_string());
    }
    Ok(name.unwrap_or_else(|| "Player".to_string()))
}

pub(crate) fn join_address_from_args(args: &[String]) -> Result<Option<SocketAddr>, String> {
    let mut address = None;
    for argument in args.iter().skip(1) {
        let Some(value) = argument.strip_prefix("--mp-join=") else {
            continue;
        };
        if address.is_some() {
            return Err("specify --mp-join only once".to_string());
        }
        let parsed = value.parse::<SocketAddr>().map_err(|_| {
            "--mp-join must include an IPv4 or IPv6 address and TCP port".to_string()
        })?;
        address = Some(parsed);
    }
    Ok(address)
}

pub(crate) fn create_world_cache(world_definition_xml: &str) -> Result<PathBuf, String> {
    if world_definition_xml.len() > 8 * 1024 {
        return Err("the host's world definition is too large".to_string());
    }
    crate::generated_world::GeneratedWorld::parse(world_definition_xml)
        .map_err(|error| format!("the host sent an invalid world definition: {error}"))?;
    let directory = std::env::temp_dir().join(format!(
        "mtt-game3d-multiplayer-{}",
        Uuid::new_v4().simple()
    ));
    fs::create_dir(&directory)
        .map_err(|error| format!("could not prepare the joined world: {error}"))?;
    let definition_path = directory.join("world.xml");
    if let Err(error) = fs::write(&definition_path, world_definition_xml) {
        let _ = fs::remove_dir_all(&directory);
        return Err(format!("could not prepare the joined world: {error}"));
    }
    Ok(directory)
}

#[derive(Component)]
pub(crate) struct NetworkAvatar {
    pub(crate) player_id: u64,
    name: String,
    input: PlayerInput,
    jump_pending: bool,
    vertical_velocity: f32,
}

/// Server-owned visibility rules, replicated to clients for local rendering.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct NameTagServerSettings {
    enabled: bool,
    distance_enabled: bool,
    distance_m: u32,
}

impl NameTagServerSettings {
    fn from_configuration(configuration: &GameConfiguration) -> Self {
        Self {
            enabled: configuration.multiplayer_name_tags_enabled,
            distance_enabled: configuration.multiplayer_name_tags_distance_enabled,
            distance_m: configuration
                .multiplayer_name_tags_distance_m
                .clamp(NAME_TAG_DISTANCE_MIN_M, NAME_TAG_DISTANCE_MAX_M),
        }
    }

    fn is_valid(self) -> bool {
        (NAME_TAG_DISTANCE_MIN_M..=NAME_TAG_DISTANCE_MAX_M).contains(&self.distance_m)
    }
}

#[derive(Resource, Default)]
struct RemoteNameTagSettings(Option<NameTagServerSettings>);

#[derive(Default)]
struct NameTagSettingsBroadcast {
    was_host: bool,
    elapsed_seconds: f32,
    last_error: Option<String>,
}

#[derive(SystemParam)]
struct TerrainSampling<'w> {
    heights: Res<'w, TerrainHeights>,
    world_settings: Option<Res<'w, WorldTerrainSettings>>,
    world_chunks: Option<Res<'w, WorldChunkNeighborhood>>,
}

#[derive(SystemParam)]
struct AvatarAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
}

/// Installs the session, transport update systems, and gameplay-message channel.
pub struct MultiplayerPlugin;

impl Plugin for MultiplayerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MultiplayerSession>()
            .init_resource::<MultiplayerSaveRecords>()
            .init_resource::<RemoteNameTagSettings>()
            .add_message::<MultiplayerMessage>()
            .add_systems(
                Update,
                (
                    update_host,
                    update_client,
                    synchronize_name_tag_settings,
                    crate::vehicle::handle_vehicle_network_messages,
                    crate::vehicle::publish_vehicle_network_states,
                    crate::vehicle::apply_remote_vehicle_states,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, multiplayer_overlay);
    }
}

/// Replicate server-owned name-tag rules; clients only accept the host's copy.
fn synchronize_name_tag_settings(
    time: Res<Time>,
    session: Res<MultiplayerSession>,
    configuration: Res<GameConfiguration>,
    mut incoming: MessageReader<MultiplayerMessage>,
    mut remote_settings: ResMut<RemoteNameTagSettings>,
    mut broadcast: Local<NameTagSettingsBroadcast>,
) {
    if session.is_client() {
        for message in incoming.read() {
            if !accepts_name_tag_settings(session.mode(), message) {
                continue;
            }
            match message.decode::<NameTagServerSettings>() {
                Ok(settings) if settings.is_valid() => {
                    remote_settings.0 = Some(settings);
                }
                Ok(_) => crate::logging::warning(
                    "multiplayer",
                    "Ignoring invalid host name-tag settings.",
                ),
                Err(error) => crate::logging::warning(
                    "multiplayer",
                    &format!("Ignoring invalid host name-tag settings: {error}"),
                ),
            }
        }
        broadcast.was_host = false;
        broadcast.elapsed_seconds = 0.0;
        return;
    }

    if !session.is_host() {
        for _ in incoming.read() {}
        remote_settings.0 = None;
        broadcast.was_host = false;
        broadcast.elapsed_seconds = 0.0;
        return;
    }

    for _ in incoming.read() {}

    if broadcast.was_host {
        broadcast.elapsed_seconds += time.delta_secs().max(0.0);
    }
    if broadcast.was_host && broadcast.elapsed_seconds < NAME_TAG_SETTINGS_SYNC_INTERVAL_SECONDS {
        return;
    }

    let settings = NameTagServerSettings::from_configuration(&configuration);
    match session.broadcast_gameplay(NAME_TAG_SETTINGS_TOPIC, &settings) {
        Ok(_) => {
            broadcast.was_host = true;
            broadcast.elapsed_seconds = 0.0;
            broadcast.last_error = None;
        }
        Err(error) => {
            if broadcast.last_error.as_deref() != Some(&error) {
                crate::logging::warning(
                    "multiplayer",
                    &format!("Could not broadcast name-tag settings: {error}"),
                );
                broadcast.last_error = Some(error);
            }
        }
    }
}

fn accepts_name_tag_settings(mode: SessionMode, message: &MultiplayerMessage) -> bool {
    mode == SessionMode::Joined
        && message.topic == NAME_TAG_SETTINGS_TOPIC
        && message.is_from_host()
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_host(
    time: Res<Time>,
    mut session: ResMut<MultiplayerSession>,
    mut records: ResMut<MultiplayerSaveRecords>,
    configuration: Res<GameConfiguration>,
    mut notifications: Option<ResMut<NotificationCenter>>,
    players: Query<(&Transform, &PlayerVelocity), (With<Player>, Without<NetworkAvatar>)>,
    mut avatars: Query<
        (
            Entity,
            &mut Transform,
            &mut NetworkAvatar,
            Option<&crate::vehicle::VehiclePlayerOccupancy>,
        ),
        (With<NetworkAvatar>, Without<Player>),
    >,
    vehicles: Query<
        (&crate::vehicle::VehicleInstance, &Transform),
        (With<crate::vehicle::Vehicle>, Without<NetworkAvatar>),
    >,
    driving: Res<crate::vehicle::Driving>,
    mut commands: Commands,
    mut assets: AvatarAssets,
    terrain: TerrainSampling,
    mut messages: MessageWriter<MultiplayerMessage>,
) {
    if session.stop_host_requested {
        for entity in session.avatars.values() {
            commands.entity(*entity).despawn();
        }
        session.avatars.clear();
        session.players.clear();
        session.stop_host_requested = false;
        return;
    }
    if !session.is_host() {
        return;
    }
    let host_events = session
        .host
        .as_ref()
        .and_then(|host| host.lock().ok())
        .map(|host| std::iter::from_fn(|| host.try_recv_event()).collect::<Vec<_>>());
    let Some(host_events) = host_events else {
        let error = "The LAN host service stopped unexpectedly.";
        notify_host_error(
            &mut session,
            &configuration,
            notifications.as_deref_mut(),
            error,
        );
        session.error = Some(error.to_string());
        return;
    };
    for event in host_events {
        match event {
            HostEvent::Connected {
                player_id,
                player_name,
            } => {
                session.last_notified_host_error = None;
                notify_host_notification(
                    &configuration,
                    notifications.as_deref_mut(),
                    NotificationLevel::Success,
                    format!("{player_name} joined your multiplayer session."),
                );
                let position = records
                    .players
                    .get(&player_key(&player_name))
                    .filter(|record| valid_saved_player(record))
                    .map(|record| record.position)
                    .or_else(|| {
                        players.single().ok().map(|(host_transform, _)| {
                            let pos = host_transform.translation + Vec3::X * (player_id as f32);
                            sampled_position(pos.x, pos.z, &terrain).to_array()
                        })
                    })
                    .unwrap_or([0.0, STAND_OFFSET, 0.0]);
                let entity = spawn_avatar(
                    &mut commands,
                    &mut assets,
                    player_id,
                    &player_name,
                    Vec3::from_array(position),
                    Color::srgb(0.9, 0.38, 0.24),
                );
                session.avatars.insert(player_id, entity);
                session.players.insert(
                    player_id,
                    PlayerListing {
                        name: player_name,
                        host: false,
                    },
                );
            }
            HostEvent::Input { player_id, input } => {
                if let Some(avatar_entity) = session.avatars.get(&player_id).copied() {
                    if let Ok((_, _, mut avatar, _)) = avatars.get_mut(avatar_entity) {
                        if input.sequence <= avatar.input.sequence {
                            continue;
                        }
                        avatar.jump_pending |= input.jump;
                        avatar.input = PlayerInput {
                            jump: false,
                            ..input
                        };
                    }
                }
            }
            HostEvent::Gameplay { player_id, message } => {
                if session.player(player_id).is_some() {
                    messages.write(MultiplayerMessage {
                        from_player_id: player_id,
                        topic: message.topic,
                        payload: message.payload,
                    });
                }
            }
            HostEvent::Disconnected {
                player_id,
                player_name,
            } => {
                session.last_notified_host_error = None;
                if let Some(entity) = session.avatars.remove(&player_id) {
                    if let Ok((_, transform, avatar, _)) = avatars.get_mut(entity) {
                        save_player_record(
                            &mut records,
                            &avatar.name,
                            &transform,
                            avatar.input.yaw,
                        );
                    }
                    commands.entity(entity).despawn();
                }
                session.players.remove(&player_id);
                notify_host_notification(
                    &configuration,
                    notifications.as_deref_mut(),
                    NotificationLevel::Info,
                    format!("{player_name} left your multiplayer session."),
                );
                crate::logging::note(
                    "multiplayer",
                    &format!("LAN player disconnected: {player_name}"),
                );
            }
            HostEvent::ServerError(error) => {
                notify_host_error(
                    &mut session,
                    &configuration,
                    notifications.as_deref_mut(),
                    &error,
                );
                session.error = Some(error.clone());
                crate::logging::warning("multiplayer", &error);
            }
        }
    }

    let dt = time.delta_secs().clamp(0.0, 0.1);
    for (entity, mut transform, mut avatar, occupancy) in &mut avatars {
        if !session.avatars.values().any(|known| *known == entity) {
            continue;
        }
        if let Some(occupancy) = occupancy {
            if let Some((_, vehicle_transform)) = vehicles
                .iter()
                .find(|(instance, _)| instance.instance_id == occupancy.vehicle_id)
            {
                transform.translation = vehicle_transform.translation;
                avatar.input.yaw = vehicle_transform.rotation.to_euler(EulerRot::YXZ).0;
                avatar.vertical_velocity = 0.0;
            }
        } else {
            move_authoritative_avatar(&mut transform, &mut avatar, dt, &terrain);
        }
        save_player_record(&mut records, &avatar.name, &transform, avatar.input.yaw);
    }

    let local_player = players.single().ok();
    let mut snapshot = Vec::new();
    if let Some((transform, velocity)) = local_player {
        let vehicle_transform = driving
            .vehicle
            .and_then(|entity| vehicles.get(entity).ok())
            .map(|(_, transform)| transform);
        let position =
            vehicle_transform.map_or(transform.translation, |transform| transform.translation);
        let yaw = vehicle_transform.map_or_else(
            || transform.rotation.to_euler(EulerRot::YXZ).0,
            |transform| transform.rotation.to_euler(EulerRot::YXZ).0,
        );
        let local = PlayerSnapshot {
            player_id: 1,
            name: session.player_name.clone(),
            position: position.to_array(),
            yaw,
            vertical_velocity: if vehicle_transform.is_some() {
                0.0
            } else {
                velocity.0.y
            },
            last_processed_input_sequence: 0,
        };
        if valid_snapshot(&local) {
            snapshot.push(local.clone());
            session.players.insert(
                1,
                PlayerListing {
                    name: local.name,
                    host: true,
                },
            );
        }
    }
    for (_, transform, avatar, _) in &mut avatars {
        let player = PlayerSnapshot {
            player_id: avatar.player_id,
            name: avatar.name.clone(),
            position: transform.translation.to_array(),
            yaw: avatar.input.yaw,
            vertical_velocity: avatar.vertical_velocity,
            last_processed_input_sequence: avatar.input.sequence,
        };
        if valid_snapshot(&player) {
            snapshot.push(player);
        }
    }
    let snapshot_sent = session
        .host
        .as_ref()
        .and_then(|host| host.lock().ok())
        .map(|host| host.set_snapshot(snapshot));
    if snapshot_sent.is_none() {
        let error = "The LAN host service stopped unexpectedly.";
        notify_host_error(
            &mut session,
            &configuration,
            notifications.as_deref_mut(),
            error,
        );
        session.error = Some(error.to_string());
    }
}

pub(crate) fn notify_host_notification(
    configuration: &GameConfiguration,
    notifications: Option<&mut NotificationCenter>,
    level: NotificationLevel,
    message: impl Into<String>,
) {
    if configuration.multiplayer_host_notifications_enabled {
        if let Some(notifications) = notifications {
            notifications.notify_with_level(level, message);
        }
    }
}

fn notify_host_error(
    session: &mut MultiplayerSession,
    configuration: &GameConfiguration,
    notifications: Option<&mut NotificationCenter>,
    message: &str,
) {
    if !configuration.multiplayer_host_notifications_enabled
        || notifications.is_none()
        || session.last_notified_host_error.as_deref() == Some(message)
    {
        return;
    }
    session.last_notified_host_error = Some(message.to_string());
    notify_host_notification(
        configuration,
        notifications,
        NotificationLevel::Error,
        format!("Multiplayer error: {message}"),
    );
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_client(
    mut session: ResMut<MultiplayerSession>,
    mut commands: Commands,
    mut assets: AvatarAssets,
    mut local_players: Query<
        (&mut Transform, &mut PlayerVelocity),
        (With<Player>, Without<NetworkAvatar>),
    >,
    mut avatars: Query<
        (Entity, &mut Transform, &NetworkAvatar),
        (With<NetworkAvatar>, Without<Player>),
    >,
    mut messages: MessageWriter<MultiplayerMessage>,
    terrain: TerrainSampling,
) {
    if session.mode != SessionMode::Joined || session.client_disconnected {
        return;
    }
    let client_events = session
        .client
        .as_ref()
        .and_then(|client| client.lock().ok())
        .map(|client| std::iter::from_fn(|| client.try_recv_event()).collect::<Vec<_>>());
    let Some(client_events) = client_events else {
        session.error = Some("The connection to the host stopped unexpectedly.".to_string());
        session.client_disconnected = true;
        return;
    };
    let mut latest_snapshot = None;
    let mut latest_local_snapshot = None;
    for event in client_events {
        match event {
            ClientEvent::Snapshot(players) => {
                let players = players
                    .into_iter()
                    .filter(valid_snapshot)
                    .collect::<Vec<_>>();
                latest_local_snapshot = players
                    .iter()
                    .find(|player| player.player_id == session.local_player_id())
                    .cloned();
                session.client_snapshots.push_back(TimedPlayerSnapshot {
                    received_at: Instant::now(),
                    players: players.clone(),
                });
                while session.client_snapshots.len() > MAX_CLIENT_SNAPSHOTS {
                    session.client_snapshots.pop_front();
                }
                latest_snapshot = Some(players);
            }
            ClientEvent::Gameplay(message) => {
                messages.write(MultiplayerMessage {
                    from_player_id: 1,
                    topic: message.topic,
                    payload: message.payload,
                });
            }
            ClientEvent::Disconnected(reason) => {
                session.status = "Disconnected from the host.".to_string();
                session.error = Some(reason);
                session.client_disconnected = true;
            }
        }
    }

    if let Some(authoritative) = latest_local_snapshot {
        if let Ok((mut transform, mut velocity)) = local_players.single_mut() {
            reconcile_local_player(
                &mut session,
                &authoritative,
                &mut transform,
                &mut velocity,
                |x, z| sampled_height(x, z, &terrain),
            );
        }
    }

    if let Some(snapshot) = latest_snapshot {
        session.players.clear();
        for player in snapshot {
            let is_host = player.player_id == 1;
            session.players.insert(
                player.player_id,
                PlayerListing {
                    name: player.name,
                    host: is_host,
                },
            );
        }
    }

    // Render slightly behind the newest packet so snapshots can be blended
    // even when network arrival times vary.
    let render_time = Instant::now()
        .checked_sub(CLIENT_INTERPOLATION_DELAY)
        .unwrap_or_else(Instant::now);
    while session.client_snapshots.len() > 2
        && session
            .client_snapshots
            .get(1)
            .is_some_and(|snapshot| snapshot.received_at <= render_time)
    {
        session.client_snapshots.pop_front();
    }
    let rendered_players = interpolate_players(&session.client_snapshots, render_time);
    let mut seen = BTreeMap::new();
    for player in rendered_players {
        if player.player_id == session.local_player_id() {
            continue;
        }
        seen.insert(player.player_id, player);
    }

    let stale = session
        .avatars
        .keys()
        .filter(|player_id| !seen.contains_key(player_id))
        .copied()
        .collect::<Vec<_>>();
    for player_id in stale {
        if let Some(entity) = session.avatars.remove(&player_id) {
            commands.entity(entity).despawn();
        }
    }

    for (player_id, player) in seen {
        if let Some(entity) = session.avatars.get(&player_id).copied() {
            if let Ok((_, mut transform, _)) = avatars.get_mut(entity) {
                transform.translation = Vec3::from_array(player.position);
                transform.rotation = Quat::from_rotation_y(player.yaw);
            }
        } else {
            let entity = spawn_avatar(
                &mut commands,
                &mut assets,
                player_id,
                &player.name,
                Vec3::from_array(player.position),
                avatar_color(player_id),
            );
            session.avatars.insert(player_id, entity);
        }
    }
}

fn reconcile_local_player(
    session: &mut MultiplayerSession,
    authoritative: &PlayerSnapshot,
    transform: &mut Transform,
    velocity: &mut PlayerVelocity,
    mut terrain_height: impl FnMut(f32, f32) -> f32,
) {
    let acknowledged = authoritative.last_processed_input_sequence;
    if acknowledged > session.next_input_sequence
        || acknowledged < session.last_acknowledged_input_sequence
    {
        return;
    }

    let acknowledged_prediction = session
        .predicted_inputs
        .iter()
        .find(|predicted| predicted.input.sequence == acknowledged)
        .and_then(|predicted| predicted.state_after);
    let missing_unacknowledged_input = session
        .oldest_dropped_input_sequence
        .is_some_and(|sequence| acknowledged < sequence);
    let close_enough = acknowledged_prediction.is_some_and(|(position, vertical_velocity)| {
        position.distance(Vec3::from_array(authoritative.position))
            <= PREDICTION_CORRECTION_THRESHOLD
            && (vertical_velocity - authoritative.vertical_velocity).abs() <= 1.0
    });

    if missing_unacknowledged_input {
        session.predicted_inputs.clear();
    } else {
        session
            .predicted_inputs
            .retain(|predicted| predicted.input.sequence > acknowledged);
    }
    session.oldest_dropped_input_sequence = None;
    session.last_acknowledged_input_sequence = acknowledged;

    let mut position = Vec3::from_array(authoritative.position);
    let mut vertical_velocity = authoritative.vertical_velocity;
    for predicted in &mut session.predicted_inputs {
        predict_avatar_step(
            &mut position,
            &mut vertical_velocity,
            predicted.input,
            predicted.dt,
            &mut terrain_height,
        );
        predicted.state_after = Some((position, vertical_velocity));
    }

    let replayed_yaw = session
        .predicted_inputs
        .back()
        .map_or(authoritative.yaw, |predicted| predicted.input.yaw);
    let reconciled_position = if close_enough && !missing_unacknowledged_input {
        transform
            .translation
            .lerp(position, GENTLE_CORRECTION_FACTOR)
    } else {
        position
    };
    transform.translation = reconciled_position;
    transform.rotation = Quat::from_rotation_y(replayed_yaw);
    velocity.0.y = vertical_velocity;
}

/// Blend player transforms between the two snapshots surrounding render time.
fn interpolate_players(
    snapshots: &VecDeque<TimedPlayerSnapshot>,
    render_time: Instant,
) -> Vec<PlayerSnapshot> {
    let Some(first) = snapshots.front() else {
        return Vec::new();
    };
    if render_time <= first.received_at || snapshots.len() == 1 {
        return first.players.clone();
    }

    for index in 0..snapshots.len() - 1 {
        let older = &snapshots[index];
        let newer = &snapshots[index + 1];
        if render_time <= newer.received_at {
            let span = newer
                .received_at
                .duration_since(older.received_at)
                .as_secs_f32();
            if span <= f32::EPSILON {
                return newer.players.clone();
            }
            let alpha = (render_time.duration_since(older.received_at).as_secs_f32() / span)
                .clamp(0.0, 1.0);
            return blend_player_snapshots(&older.players, &newer.players, alpha);
        }
    }

    snapshots
        .back()
        .map_or_else(Vec::new, |snapshot| snapshot.players.clone())
}

/// Interpolate matching players and retain one-sided entries through joins/leaves.
fn blend_player_snapshots(
    older: &[PlayerSnapshot],
    newer: &[PlayerSnapshot],
    alpha: f32,
) -> Vec<PlayerSnapshot> {
    let older = older
        .iter()
        .map(|player| (player.player_id, player))
        .collect::<BTreeMap<_, _>>();
    let newer = newer
        .iter()
        .map(|player| (player.player_id, player))
        .collect::<BTreeMap<_, _>>();
    let mut blended = BTreeMap::new();

    for (player_id, next) in &newer {
        let mut player = (*next).clone();
        if let Some(previous) = older.get(player_id) {
            player.position = Vec3::from_array(previous.position)
                .lerp(Vec3::from_array(next.position), alpha)
                .to_array();
            let yaw_delta = (next.yaw - previous.yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            player.yaw = previous.yaw + yaw_delta * alpha;
        }
        blended.insert(*player_id, player);
    }
    for (player_id, previous) in older {
        blended
            .entry(player_id)
            .or_insert_with(|| (*previous).clone());
    }
    blended.into_values().collect()
}

fn move_authoritative_avatar(
    transform: &mut Transform,
    avatar: &mut NetworkAvatar,
    dt: f32,
    terrain: &TerrainSampling,
) {
    let mut input = avatar.input;
    input.jump = avatar.jump_pending;
    predict_avatar_step(
        &mut transform.translation,
        &mut avatar.vertical_velocity,
        input,
        dt,
        |x, z| sampled_height(x, z, terrain),
    );
    avatar.jump_pending = false;
    transform.rotation = Quat::from_rotation_y(avatar.input.yaw);
}

/// Apply the host's kinematic movement step to both remote avatars and the
/// joined client's locally predicted avatar.
pub(crate) fn predict_avatar_step(
    position: &mut Vec3,
    vertical_velocity: &mut f32,
    input: PlayerInput,
    dt: f32,
    mut terrain_height: impl FnMut(f32, f32) -> f32,
) {
    let dt = dt.clamp(0.0, 0.1);
    let direction = Vec2::from_array(input.direction).clamp_length_max(1.0);
    let speed = WALK_SPEED * if input.sprint { SPRINT_MULTIPLIER } else { 1.0 };
    let mut next = *position;
    next.x += direction.x * speed * dt;
    next.z += direction.y * speed * dt;
    let ground = terrain_height(next.x, next.z) + STAND_OFFSET;
    if input.jump && position.y <= ground + 0.05 {
        *vertical_velocity = JUMP_SPEED;
    }
    *vertical_velocity -= GRAVITY * dt;
    next.y = (position.y + *vertical_velocity * dt).max(ground);
    if next.y <= ground {
        *vertical_velocity = 0.0;
    }
    *position = next;
}

fn spawn_avatar(
    commands: &mut Commands,
    assets: &mut AvatarAssets,
    player_id: u64,
    name: &str,
    position: Vec3,
    color: Color,
) -> Entity {
    commands
        .spawn((
            NetworkAvatar {
                player_id,
                name: name.to_string(),
                input: PlayerInput::default(),
                jump_pending: false,
                vertical_velocity: 0.0,
            },
            Mesh3d(assets.meshes.add(Capsule3d::new(
                crate::player::BODY_RADIUS,
                crate::player::BODY_LENGTH,
            ))),
            MeshMaterial3d(assets.materials.add(StandardMaterial {
                base_color: color,
                ..default()
            })),
            Transform::from_translation(position),
            Visibility::Visible,
        ))
        .id()
}

fn avatar_color(player_id: u64) -> Color {
    match player_id % 4 {
        0 => Color::srgb(0.95, 0.55, 0.15),
        1 => Color::srgb(0.2, 0.5, 1.0),
        2 => Color::srgb(0.9, 0.38, 0.24),
        _ => Color::srgb(0.35, 0.8, 0.48),
    }
}

fn sampled_position(x: f32, z: f32, terrain: &TerrainSampling) -> Vec3 {
    Vec3::new(x, sampled_height(x, z, terrain) + STAND_OFFSET, z)
}

fn sampled_height(x: f32, z: f32, terrain: &TerrainSampling) -> f32 {
    if terrain
        .world_settings
        .as_ref()
        .is_some_and(|settings| settings.enabled)
    {
        terrain
            .world_chunks
            .as_ref()
            .and_then(|chunks| chunks.sample_render_height(x, z))
            .unwrap_or_else(|| terrain.heights.height(x, z))
    } else {
        terrain.heights.height(x, z)
    }
}

fn save_player_record(
    records: &mut MultiplayerSaveRecords,
    name: &str,
    transform: &Transform,
    yaw: f32,
) {
    let record = SavedPlayer {
        name: name.to_string(),
        position: transform.translation.to_array(),
        yaw,
    };
    if valid_saved_player(&record) {
        records.players.insert(player_key(name), record);
    }
}

fn player_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn valid_saved_player(player: &SavedPlayer) -> bool {
    mtt_multiplayer::validate_player_name(&player.name).is_ok()
        && player.position.iter().all(|value| value.is_finite())
        && player.yaw.is_finite()
        && player
            .position
            .iter()
            .all(|value| value.abs() <= 100_000_000.0)
}

fn valid_snapshot(player: &PlayerSnapshot) -> bool {
    player.player_id > 0
        && mtt_multiplayer::validate_player_name(&player.name).is_ok()
        && player.position.iter().all(|value| value.is_finite())
        && player.yaw.is_finite()
        && player
            .position
            .iter()
            .all(|value| value.abs() <= 100_000_000.0)
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let mut records = world
        .get_resource::<MultiplayerSaveRecords>()
        .map(|records| records.players.clone())
        .unwrap_or_default();
    for entity in world.iter_entities() {
        let Some(avatar) = entity.get::<NetworkAvatar>() else {
            continue;
        };
        let Some(transform) = entity.get::<Transform>() else {
            continue;
        };
        let record = SavedPlayer {
            name: avatar.name.clone(),
            position: transform.translation.to_array(),
            yaw: avatar.input.yaw,
        };
        if valid_saved_player(&record) {
            records.insert(player_key(&avatar.name), record);
        }
    }
    Ok(serde_json::json!({
        "players": records.into_values().collect::<Vec<_>>(),
    }))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let rows = state
        .get("players")
        .and_then(Value::as_array)
        .ok_or_else(|| "saved multiplayer player list is missing".to_string())?;
    let mut records = BTreeMap::new();
    for row in rows {
        match serde_json::from_value::<SavedPlayer>(row.clone()) {
            Ok(player) if valid_saved_player(&player) => {
                records.insert(player_key(&player.name), player);
            }
            Ok(_) => crate::logging::warning("multiplayer", "skipping an invalid saved player"),
            Err(error) => crate::logging::warning(
                "multiplayer",
                &format!("skipping an unreadable saved player: {error}"),
            ),
        }
    }
    world.resource_mut::<MultiplayerSaveRecords>().players = records;
    Ok(())
}

fn multiplayer_overlay(
    mut contexts: EguiContexts,
    session: Res<MultiplayerSession>,
    configuration: Res<GameConfiguration>,
    remote_settings: Res<RemoteNameTagSettings>,
    cameras: Query<(&Camera, &GlobalTransform), With<FollowCamera>>,
    local_players: Query<&GlobalTransform, With<Player>>,
    avatars: Query<(&NetworkAvatar, &GlobalTransform)>,
) {
    if session.mode == SessionMode::Offline {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Area::new("mtt_multiplayer_players".into())
        .anchor(egui::Align2::LEFT_TOP, [12.0, 12.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.strong(&session.game_name);
                for (_, player) in session.players_with_ids() {
                    let role = if player.host { "Host" } else { "Player" };
                    ui.label(format!("{role}: {}", player.name));
                }
                if let Some(error) = &session.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        });

    let server_settings = if session.is_client() {
        remote_settings.0
    } else {
        Some(NameTagServerSettings::from_configuration(&configuration))
    };
    let client_show = !session.is_client() || configuration.multiplayer_show_name_tags;
    if !server_settings.is_some_and(|settings| settings.enabled) || !client_show {
        return;
    }

    let Ok((camera, camera_transform)) = cameras.single() else {
        return;
    };
    let viewer_position = local_players
        .single()
        .ok()
        .map(|transform| transform.translation());
    let viewport = ctx.viewport_rect();
    for (avatar, transform) in &avatars {
        if avatar.player_id == session.local_player_id()
            || !should_show_name_tag(
                server_settings,
                client_show,
                viewer_position,
                transform.translation(),
            )
        {
            continue;
        }
        let tag_position = transform.translation() + Vec3::Y * (STAND_OFFSET + 0.25);
        let Ok(point) = camera
            .world_to_viewport(camera_transform, tag_position)
            .map(|pixel| egui::Pos2::new(pixel.x, pixel.y))
        else {
            continue;
        };
        if !viewport.contains(point) {
            continue;
        }

        egui::Area::new(format!("mtt_multiplayer_nametag_{}", avatar.player_id).into())
            .fixed_pos(point)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(170))
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(5, 2))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(&avatar.name)
                                .strong()
                                .color(egui::Color32::WHITE),
                        );
                    });
            });
    }
}

fn should_show_name_tag(
    settings: Option<NameTagServerSettings>,
    client_show: bool,
    viewer_position: Option<Vec3>,
    target_position: Vec3,
) -> bool {
    let Some(settings) = settings else {
        return false;
    };
    if !settings.enabled || !client_show {
        return false;
    }
    if !settings.distance_enabled {
        return true;
    }
    viewer_position
        .is_some_and(|viewer| viewer.distance(target_position) <= settings.distance_m as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_forward_predictions() -> (VecDeque<PredictedInput>, Vec3) {
        let inputs = [
            PlayerInput {
                sequence: 1,
                direction: [1.0, 0.0],
                yaw: 0.0,
                sprint: false,
                jump: false,
            },
            PlayerInput {
                sequence: 2,
                direction: [1.0, 0.0],
                yaw: 0.0,
                sprint: false,
                jump: false,
            },
        ];
        let mut position = Vec3::Y * STAND_OFFSET;
        let mut vertical_velocity = 0.0;
        let mut predictions = VecDeque::new();
        for input in inputs {
            predict_avatar_step(&mut position, &mut vertical_velocity, input, 0.1, |_, _| {
                0.0
            });
            predictions.push_back(PredictedInput {
                input,
                dt: 0.1,
                state_after: Some((position, vertical_velocity)),
            });
        }
        (predictions, position)
    }

    #[test]
    fn predicted_avatar_step_applies_sprint_and_jump() {
        let mut position = Vec3::Y * STAND_OFFSET;
        let mut vertical_velocity = 0.0;
        predict_avatar_step(
            &mut position,
            &mut vertical_velocity,
            PlayerInput {
                sequence: 1,
                direction: [1.0, 0.0],
                yaw: 0.0,
                sprint: true,
                jump: true,
            },
            0.1,
            |_, _| 0.0,
        );

        assert!((position.x - 1.08).abs() < 0.0001);
        assert!((position.y - (STAND_OFFSET + 0.63)).abs() < 0.0001);
        assert!((vertical_velocity - 6.3).abs() < 0.0001);
    }

    #[test]
    fn local_reconciliation_gently_corrects_close_states_and_replays_new_inputs() {
        let (predicted_inputs, predicted_position) = two_forward_predictions();
        let mut session = MultiplayerSession::offline("Client".to_string());
        session.next_input_sequence = 2;
        session.predicted_inputs = predicted_inputs;
        let mut transform = Transform::from_translation(predicted_position);
        let mut velocity = PlayerVelocity::default();
        let authoritative = PlayerSnapshot {
            player_id: 2,
            name: "Client".to_string(),
            position: [0.55, STAND_OFFSET, 0.0],
            yaw: 0.0,
            vertical_velocity: 0.0,
            last_processed_input_sequence: 1,
        };

        reconcile_local_player(
            &mut session,
            &authoritative,
            &mut transform,
            &mut velocity,
            |_, _| 0.0,
        );

        assert!(transform.translation.x > 1.15 && transform.translation.x < 1.2);
        assert_eq!(session.predicted_inputs.len(), 1);
        assert_eq!(session.predicted_inputs[0].input.sequence, 2);
    }

    #[test]
    fn local_reconciliation_rewinds_large_divergence_before_replay() {
        let (predicted_inputs, predicted_position) = two_forward_predictions();
        let mut session = MultiplayerSession::offline("Client".to_string());
        session.next_input_sequence = 2;
        session.predicted_inputs = predicted_inputs;
        let mut transform = Transform::from_translation(predicted_position);
        let mut velocity = PlayerVelocity::default();
        let authoritative = PlayerSnapshot {
            player_id: 2,
            name: "Client".to_string(),
            position: [10.0, STAND_OFFSET, 0.0],
            yaw: 0.0,
            vertical_velocity: 0.0,
            last_processed_input_sequence: 1,
        };

        reconcile_local_player(
            &mut session,
            &authoritative,
            &mut transform,
            &mut velocity,
            |_, _| 0.0,
        );

        assert!((transform.translation.x - 10.6).abs() < 0.0001);
        assert_eq!(session.predicted_inputs.len(), 1);
        assert_eq!(session.predicted_inputs[0].input.sequence, 2);
    }

    #[test]
    fn host_notifications_follow_the_saved_setting() {
        let mut configuration = GameConfiguration::default();
        let mut notifications = NotificationCenter::default();
        configuration.multiplayer_host_notifications_enabled = false;

        notify_host_notification(
            &configuration,
            Some(&mut notifications),
            NotificationLevel::Success,
            "A player joined.",
        );
        assert!(!notifications.contains_message("A player joined."));

        configuration.multiplayer_host_notifications_enabled = true;
        notify_host_notification(
            &configuration,
            Some(&mut notifications),
            NotificationLevel::Success,
            "A player joined.",
        );
        assert!(notifications.contains_message("A player joined."));
    }

    #[test]
    fn repeated_host_service_errors_are_deduplicated() {
        let mut session = MultiplayerSession::default();
        let configuration = GameConfiguration::default();
        let mut notifications = NotificationCenter::default();

        notify_host_error(
            &mut session,
            &configuration,
            Some(&mut notifications),
            "The LAN host service stopped unexpectedly.",
        );
        notify_host_error(
            &mut session,
            &configuration,
            Some(&mut notifications),
            "The LAN host service stopped unexpectedly.",
        );

        assert_eq!(
            session.last_notified_host_error.as_deref(),
            Some("The LAN host service stopped unexpectedly.")
        );
        assert_eq!(
            notifications
                .message_count("Multiplayer error: The LAN host service stopped unexpectedly."),
            1
        );
    }

    #[test]
    fn parses_profile_name_and_join_address() {
        let args = vec![
            "mtt_game3d".to_string(),
            "--player-name=Tom".to_string(),
            "--mp-join=127.0.0.1:37192".to_string(),
        ];

        assert_eq!(player_name_from_args(&args).unwrap(), "Tom");
        assert_eq!(
            join_address_from_args(&args).unwrap(),
            Some("127.0.0.1:37192".parse().unwrap())
        );
    }

    #[test]
    fn rejects_duplicate_or_invalid_multiplayer_arguments() {
        let duplicate_name = vec![
            "mtt_game3d".to_string(),
            "--player-name=Tom".to_string(),
            "--player-name=Sam".to_string(),
        ];
        assert!(player_name_from_args(&duplicate_name).is_err());

        let invalid_address = vec![
            "mtt_game3d".to_string(),
            "--mp-join=not-an-address".to_string(),
        ];
        assert!(join_address_from_args(&invalid_address).is_err());
    }

    #[test]
    fn offline_session_reports_authority_and_rejects_network_sends() {
        let session = MultiplayerSession::offline("Tom".to_string());

        assert_eq!(session.mode(), SessionMode::Offline);
        assert!(session.is_authoritative());
        assert!(!session.is_host());
        assert!(!session.is_client());
        assert_eq!(session.local_player_id(), 1);
        assert!(session.send_to_host("test.request", &1_u32).is_err());
        assert!(session.broadcast_gameplay("test.update", &1_u32).is_err());
        assert!(
            session
                .send_gameplay_to_player(2, "test.update", &1_u32)
                .is_err()
        );
    }

    #[test]
    fn validates_and_cleans_up_temporary_joined_world_data() {
        let directory = create_world_cache(include_str!("../../data/world3d.xml")).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join("world.xml")).unwrap(),
            include_str!("../../data/world3d.xml")
        );
        fs::remove_dir_all(directory).unwrap();

        assert!(create_world_cache("<not-a-world />").is_err());
    }

    #[test]
    fn interpolates_positions_and_takes_the_short_yaw_path() {
        let start = Instant::now();
        let snapshots = VecDeque::from([
            TimedPlayerSnapshot {
                received_at: start,
                players: vec![PlayerSnapshot {
                    player_id: 1,
                    name: "Host".to_string(),
                    position: [0.0, 2.0, 0.0],
                    yaw: std::f32::consts::PI - 0.1,
                    vertical_velocity: 0.0,
                    last_processed_input_sequence: 0,
                }],
            },
            TimedPlayerSnapshot {
                received_at: start + Duration::from_millis(100),
                players: vec![PlayerSnapshot {
                    player_id: 1,
                    name: "Host".to_string(),
                    position: [10.0, 4.0, 2.0],
                    yaw: -std::f32::consts::PI + 0.1,
                    vertical_velocity: 0.0,
                    last_processed_input_sequence: 0,
                }],
            },
        ]);

        let halfway = interpolate_players(&snapshots, start + Duration::from_millis(50));

        assert_eq!(halfway.len(), 1);
        assert_eq!(halfway[0].position, [5.0, 3.0, 1.0]);
        assert!(halfway[0].yaw.abs() > 3.0);
    }

    #[test]
    fn interpolated_snapshots_hold_the_latest_state_without_extrapolation() {
        let start = Instant::now();
        let snapshots = VecDeque::from([TimedPlayerSnapshot {
            received_at: start,
            players: vec![PlayerSnapshot {
                player_id: 1,
                name: "Host".to_string(),
                position: [3.0, 2.0, 1.0],
                yaw: 0.5,
                vertical_velocity: 0.0,
                last_processed_input_sequence: 0,
            }],
        }]);

        assert_eq!(
            interpolate_players(&snapshots, start + Duration::from_secs(1))[0].position,
            [3.0, 2.0, 1.0]
        );
    }

    #[test]
    fn name_tag_visibility_obeys_server_range_and_local_client_preference() {
        let server_settings = NameTagServerSettings {
            enabled: true,
            distance_enabled: true,
            distance_m: 100,
        };
        assert!(server_settings.is_valid());
        assert!(should_show_name_tag(
            Some(server_settings),
            true,
            Some(Vec3::ZERO),
            Vec3::new(100.0, 0.0, 0.0),
        ));
        assert!(!should_show_name_tag(
            Some(server_settings),
            true,
            Some(Vec3::ZERO),
            Vec3::new(100.1, 0.0, 0.0),
        ));
        assert!(!should_show_name_tag(
            Some(server_settings),
            false,
            Some(Vec3::ZERO),
            Vec3::ZERO,
        ));

        let server_disabled = NameTagServerSettings {
            enabled: false,
            ..server_settings
        };
        assert!(!should_show_name_tag(
            Some(server_disabled),
            true,
            Some(Vec3::ZERO),
            Vec3::ZERO,
        ));

        let no_distance_limit = NameTagServerSettings {
            distance_enabled: false,
            ..server_settings
        };
        assert!(should_show_name_tag(
            Some(no_distance_limit),
            true,
            None,
            Vec3::splat(1_000_000.0),
        ));
        assert!(!should_show_name_tag(None, true, None, Vec3::ZERO));
    }

    #[test]
    fn clients_only_accept_name_tag_settings_from_the_host() {
        let host_update = MultiplayerMessage {
            from_player_id: 1,
            topic: NAME_TAG_SETTINGS_TOPIC.to_string(),
            payload: Value::Null,
        };
        let client_update = MultiplayerMessage {
            from_player_id: 2,
            ..host_update.clone()
        };
        let unrelated = MultiplayerMessage {
            topic: "player.state".to_string(),
            ..host_update.clone()
        };

        assert!(accepts_name_tag_settings(SessionMode::Joined, &host_update));
        assert!(!accepts_name_tag_settings(
            SessionMode::Joined,
            &client_update
        ));
        assert!(!accepts_name_tag_settings(
            SessionMode::Hosting,
            &host_update
        ));
        assert!(!accepts_name_tag_settings(
            SessionMode::Offline,
            &host_update
        ));
        assert!(!accepts_name_tag_settings(SessionMode::Joined, &unrelated));
    }
}
