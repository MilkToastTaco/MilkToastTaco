//! Shared LAN discovery and authoritative player transport for MTT games.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 3;
pub const DISCOVERY_PORT: u16 = 37_191;
pub const MIN_PLAYERS: u8 = 2;
pub const MAX_PLAYERS: u8 = 4;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_GAMEPLAY_TOPIC_BYTES: usize = 64;
const MAX_WORLD_DEFINITION_BYTES: usize = 8 * 1024;
const NETWORK_TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAdvertisement {
    pub protocol_version: u32,
    pub session_id: String,
    pub game_name: String,
    pub host_name: String,
    pub world_name: String,
    pub current_players: u8,
    pub max_players: u8,
    pub tcp_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredGame {
    pub address: SocketAddr,
    pub advertisement: ServerAdvertisement,
}

#[derive(Clone, Debug)]
pub struct HostSettings {
    pub game_name: String,
    pub host_name: String,
    pub world_name: String,
    pub max_players: u8,
    pub world_definition_xml: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerInput {
    /// Monotonically increasing client input number, acknowledged by snapshots.
    pub sequence: u64,
    /// Camera-relative movement direction after normalization, in X/Z order.
    pub direction: [f32; 2],
    pub yaw: f32,
    pub sprint: bool,
    pub jump: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub player_id: u64,
    pub name: String,
    pub position: [f32; 3],
    pub yaw: f32,
    /// Vertical movement speed needed to resume client-side prediction.
    pub vertical_velocity: f32,
    /// Latest input sequence applied by the authoritative host for this player.
    pub last_processed_input_sequence: u64,
}

/// A namespaced typed-as-JSON gameplay message carried over the LAN session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameplayMessage {
    pub topic: String,
    pub payload: Value,
}

impl GameplayMessage {
    /// Create a validated message from any JSON-serializable payload.
    pub fn new<T: Serialize>(topic: impl Into<String>, payload: &T) -> Result<Self, String> {
        let message = Self {
            topic: topic.into(),
            payload: serde_json::to_value(payload)
                .map_err(|error| format!("could not encode gameplay message: {error}"))?,
        };
        validate_gameplay_message(&message)?;
        Ok(message)
    }

    /// Decode this message payload into the receiving system's own data type.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_value(self.payload.clone())
            .map_err(|error| format!("gameplay message payload did not match: {error}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    Connected {
        player_id: u64,
        player_name: String,
    },
    Input {
        player_id: u64,
        input: PlayerInput,
    },
    Gameplay {
        player_id: u64,
        message: GameplayMessage,
    },
    Disconnected {
        player_id: u64,
        player_name: String,
    },
    ServerError(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    Snapshot(Vec<PlayerSnapshot>),
    Gameplay(GameplayMessage),
    Disconnected(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum DiscoveryPacket {
    Probe { protocol_version: u32 },
    Advertisement(ServerAdvertisement),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum ClientMessage {
    Hello {
        protocol_version: u32,
        player_name: String,
    },
    Input(PlayerInput),
    Gameplay(GameplayMessage),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum ServerMessage {
    Welcome {
        player_id: u64,
        advertisement: ServerAdvertisement,
        world_definition_xml: String,
    },
    Rejected {
        reason: String,
    },
    Snapshot(Vec<PlayerSnapshot>),
    Gameplay(GameplayMessage),
}

struct HostShared {
    advertisement: Arc<RwLock<ServerAdvertisement>>,
    players: Arc<Mutex<BTreeMap<u64, String>>>,
    snapshots: Arc<RwLock<Vec<PlayerSnapshot>>>,
    gameplay_senders: Arc<Mutex<BTreeMap<u64, Sender<GameplayMessage>>>>,
    next_player_id: AtomicU64,
    stop: Arc<AtomicBool>,
    events: Sender<HostEvent>,
    world_definition_xml: Arc<String>,
}

/// A LAN host. The game thread publishes authoritative snapshots; socket I/O
/// and discovery run on bounded background threads.
pub struct LanHost {
    address: SocketAddr,
    shared: Arc<HostShared>,
    events: Receiver<HostEvent>,
    threads: Vec<JoinHandle<()>>,
}

impl LanHost {
    pub fn start(settings: HostSettings) -> Result<Self, String> {
        validate_host_settings(&settings)?;
        let listener = TcpListener::bind(("0.0.0.0", 0))
            .map_err(|error| format!("could not open a LAN game port: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("could not configure the LAN game port: {error}"))?;
        let address = listener
            .local_addr()
            .map_err(|error| format!("could not read the LAN game port: {error}"))?;
        let advertisement = ServerAdvertisement {
            protocol_version: PROTOCOL_VERSION,
            session_id: Uuid::new_v4().simple().to_string(),
            game_name: settings.game_name,
            host_name: settings.host_name,
            world_name: settings.world_name,
            current_players: 1,
            max_players: settings.max_players,
            tcp_port: address.port(),
        };
        let (events_tx, events_rx) = mpsc::channel();
        let shared = Arc::new(HostShared {
            advertisement: Arc::new(RwLock::new(advertisement)),
            players: Arc::new(Mutex::new(BTreeMap::new())),
            snapshots: Arc::new(RwLock::new(Vec::new())),
            gameplay_senders: Arc::new(Mutex::new(BTreeMap::new())),
            next_player_id: AtomicU64::new(2),
            stop: Arc::new(AtomicBool::new(false)),
            events: events_tx,
            world_definition_xml: Arc::new(settings.world_definition_xml),
        });

        let discovery = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)).map_err(|error| {
            format!("could not open LAN discovery port {DISCOVERY_PORT}: {error}")
        })?;
        discovery
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|error| format!("could not configure LAN discovery: {error}"))?;

        let server_shared = Arc::clone(&shared);
        let server_thread = thread::Builder::new()
            .name("mtt-lan-host".to_string())
            .spawn(move || accept_clients(listener, server_shared))
            .map_err(|error| format!("could not start the LAN host: {error}"))?;
        let discovery_shared = Arc::clone(&shared);
        let discovery_thread = match thread::Builder::new()
            .name("mtt-lan-discovery".to_string())
            .spawn(move || respond_to_discovery(discovery, discovery_shared))
        {
            Ok(thread) => thread,
            Err(error) => {
                shared.stop.store(true, Ordering::Release);
                let _ = server_thread.join();
                return Err(format!("could not start LAN discovery: {error}"));
            }
        };

        let mut threads = vec![server_thread, discovery_thread];
        // Keep startup failures visible to the caller instead of creating a
        // session that cannot be found by other players.
        if shared.stop.load(Ordering::Acquire) {
            for thread in threads.drain(..) {
                let _ = thread.join();
            }
            return Err("LAN hosting stopped during startup".to_string());
        }

        Ok(Self {
            address,
            shared,
            events: events_rx,
            threads,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn advertisement(&self) -> ServerAdvertisement {
        read_lock(&self.shared.advertisement).clone()
    }

    pub fn try_recv_event(&self) -> Option<HostEvent> {
        self.events.try_recv().ok()
    }

    pub fn set_snapshot(&self, players: Vec<PlayerSnapshot>) {
        let valid_players = players
            .into_iter()
            .filter(valid_snapshot)
            .take(usize::from(MAX_PLAYERS))
            .collect();
        *write_lock(&self.shared.snapshots) = valid_players;
    }

    /// Send a gameplay message to every connected client.
    pub fn broadcast_gameplay<T: Serialize>(
        &self,
        topic: &str,
        payload: &T,
    ) -> Result<usize, String> {
        let message = GameplayMessage::new(topic, payload)?;
        let mut senders = mutex_lock(&self.shared.gameplay_senders);
        let mut sent = 0;
        senders.retain(|_, sender| match sender.send(message.clone()) {
            Ok(()) => {
                sent += 1;
                true
            }
            Err(_) => false,
        });
        Ok(sent)
    }

    /// Send a gameplay message to one connected client.
    pub fn send_gameplay_to<T: Serialize>(
        &self,
        player_id: u64,
        topic: &str,
        payload: &T,
    ) -> Result<(), String> {
        let message = GameplayMessage::new(topic, payload)?;
        mutex_lock(&self.shared.gameplay_senders)
            .get(&player_id)
            .ok_or_else(|| format!("player {player_id} is not connected"))?
            .send(message)
            .map_err(|_| format!("could not send a gameplay message to player {player_id}"))
    }
}

impl Drop for LanHost {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// A client connection. Use `send_input` and poll `try_recv_event` on the game
/// thread; the background worker handles snapshots and socket timeouts.
pub struct LanClient {
    pub player_id: u64,
    pub advertisement: ServerAdvertisement,
    pub world_definition_xml: String,
    input: Sender<PlayerInput>,
    gameplay: Sender<GameplayMessage>,
    events: Receiver<ClientEvent>,
    stop: Arc<AtomicBool>,
    shutdown_stream: TcpStream,
    worker: Option<JoinHandle<()>>,
}

impl LanClient {
    pub fn connect(address: SocketAddr, player_name: &str) -> Result<Self, String> {
        validate_player_name(player_name)?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
            .map_err(|error| format!("could not connect to {address}: {error}"))?;
        stream
            .set_nodelay(true)
            .map_err(|error| format!("could not configure the game connection: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|error| format!("could not configure the game connection: {error}"))?;
        let mut writer = stream
            .try_clone()
            .map_err(|error| format!("could not prepare the game connection: {error}"))?;
        write_message(
            &mut writer,
            &ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                player_name: player_name.to_string(),
            },
        )
        .map_err(|error| format!("could not join the LAN game: {error}"))?;
        let response = read_message::<_, ServerMessage>(&mut &stream, MAX_MESSAGE_BYTES)
            .map_err(|error| format!("could not read the host's reply: {error}"))?;
        let (player_id, advertisement, world_definition_xml) = match response {
            ServerMessage::Welcome {
                player_id,
                advertisement,
                world_definition_xml,
            } => (player_id, advertisement, world_definition_xml),
            ServerMessage::Rejected { reason } => return Err(reason),
            ServerMessage::Snapshot(_) | ServerMessage::Gameplay(_) => {
                return Err("the host sent an unexpected message during join".to_string())
            }
        };
        if advertisement.protocol_version != PROTOCOL_VERSION
            || world_definition_xml.len() > MAX_WORLD_DEFINITION_BYTES
        {
            return Err("the host sent unsupported or oversized world data".to_string());
        }

        stream
            .set_nonblocking(true)
            .map_err(|error| format!("could not configure the game connection: {error}"))?;
        writer
            .set_write_timeout(Some(Duration::from_millis(250)))
            .map_err(|error| format!("could not configure the game connection: {error}"))?;
        let shutdown_stream = stream
            .try_clone()
            .map_err(|error| format!("could not prepare the game connection: {error}"))?;
        let (input_tx, input_rx) = mpsc::channel();
        let (gameplay_tx, gameplay_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("mtt-lan-client".to_string())
            .spawn(move || {
                client_worker(stream, writer, input_rx, gameplay_rx, event_tx, worker_stop)
            })
            .map_err(|error| format!("could not start the LAN connection: {error}"))?;

        Ok(Self {
            player_id,
            advertisement,
            world_definition_xml,
            input: input_tx,
            gameplay: gameplay_tx,
            events: event_rx,
            stop,
            shutdown_stream,
            worker: Some(worker),
        })
    }

    pub fn send_input(&self, input: PlayerInput) {
        let _ = self.input.send(sanitize_input(input));
    }

    /// Queue a typed gameplay message for the host.
    pub fn send_gameplay<T: Serialize>(&self, topic: &str, payload: &T) -> Result<(), String> {
        let message = GameplayMessage::new(topic, payload)?;
        self.gameplay
            .send(message)
            .map_err(|_| "the connection to the host is no longer available".to_string())
    }

    pub fn try_recv_event(&self) -> Option<ClientEvent> {
        self.events.try_recv().ok()
    }
}

impl Drop for LanClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.shutdown_stream.shutdown(std::net::Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Broadcast a discovery probe and collect matching LAN hosts until timeout.
pub fn discover_lan(timeout: Duration) -> Result<Vec<DiscoveredGame>, String> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))
        .map_err(|error| format!("could not open a LAN discovery socket: {error}"))?;
    socket
        .set_broadcast(true)
        .map_err(|error| format!("could not enable LAN broadcast: {error}"))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|error| format!("could not configure LAN discovery: {error}"))?;
    let probe = encode(&DiscoveryPacket::Probe {
        protocol_version: PROTOCOL_VERSION,
    })?;
    socket
        .send_to(&probe, ("255.255.255.255", DISCOVERY_PORT))
        .map_err(|error| format!("could not search the local network: {error}"))?;

    let deadline = Instant::now() + timeout;
    let mut games = BTreeMap::<String, DiscoveredGame>::new();
    let mut buffer = [0_u8; MAX_MESSAGE_BYTES];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buffer) {
            Ok((length, source)) => {
                let Ok(DiscoveryPacket::Advertisement(advertisement)) =
                    serde_json::from_slice::<DiscoveryPacket>(&buffer[..length])
                else {
                    continue;
                };
                if !valid_advertisement(&advertisement) {
                    continue;
                }
                let address = SocketAddr::new(source.ip(), advertisement.tcp_port);
                games
                    .entry(advertisement.session_id.clone())
                    .or_insert(DiscoveredGame {
                        address,
                        advertisement,
                    });
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(format!("LAN discovery failed: {error}")),
        }
    }
    let mut games = games.into_values().collect::<Vec<_>>();
    games.sort_by(|left, right| {
        left.advertisement
            .game_name
            .to_lowercase()
            .cmp(&right.advertisement.game_name.to_lowercase())
            .then_with(|| left.address.cmp(&right.address))
    });
    Ok(games)
}

fn validate_host_settings(settings: &HostSettings) -> Result<(), String> {
    validate_label(&settings.game_name, "game name")?;
    validate_player_name(&settings.host_name)?;
    validate_label(&settings.world_name, "world name")?;
    if !(MIN_PLAYERS..=MAX_PLAYERS).contains(&settings.max_players) {
        return Err(format!(
            "maximum players must be between {MIN_PLAYERS} and {MAX_PLAYERS}"
        ));
    }
    if settings.world_definition_xml.is_empty()
        || settings.world_definition_xml.len() > MAX_WORLD_DEFINITION_BYTES
    {
        return Err("the current world definition is missing or too large to share".to_string());
    }
    Ok(())
}

pub fn validate_player_name(name: &str) -> Result<(), String> {
    validate_label(name, "player name")
}

fn validate_label(name: &str, description: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("{description} cannot be empty"));
    }
    if name.chars().count() > 32 {
        return Err(format!("{description} cannot exceed 32 characters"));
    }
    if name.chars().any(char::is_control) {
        return Err(format!("{description} cannot contain control characters"));
    }
    Ok(())
}

fn valid_advertisement(advertisement: &ServerAdvertisement) -> bool {
    advertisement.protocol_version == PROTOCOL_VERSION
        && !advertisement.session_id.is_empty()
        && advertisement.session_id.len() <= 64
        && validate_label(&advertisement.game_name, "game name").is_ok()
        && validate_player_name(&advertisement.host_name).is_ok()
        && validate_label(&advertisement.world_name, "world name").is_ok()
        && advertisement.tcp_port != 0
        && (MIN_PLAYERS..=MAX_PLAYERS).contains(&advertisement.max_players)
        && (1..=advertisement.max_players).contains(&advertisement.current_players)
}

fn valid_snapshot(snapshot: &PlayerSnapshot) -> bool {
    snapshot.player_id > 0
        && validate_player_name(&snapshot.name).is_ok()
        && snapshot.position.into_iter().all(f32::is_finite)
        && snapshot.yaw.is_finite()
        && snapshot.vertical_velocity.is_finite()
}

fn validate_gameplay_message(message: &GameplayMessage) -> Result<(), String> {
    let topic = message.topic.as_bytes();
    if topic.is_empty()
        || topic.len() > MAX_GAMEPLAY_TOPIC_BYTES
        || !topic
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/'))
    {
        return Err(format!(
            "gameplay topics must be 1-{MAX_GAMEPLAY_TOPIC_BYTES} ASCII letters, numbers, dots, underscores, hyphens, or slashes"
        ));
    }

    let message_size = serde_json::to_vec(&ClientMessage::Gameplay(message.clone()))
        .map_err(|error| format!("could not encode gameplay message: {error}"))?
        .len();
    if message_size + 1 > MAX_MESSAGE_BYTES {
        return Err("gameplay message exceeded the network size limit".to_string());
    }
    Ok(())
}

fn invalid_data(error: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn sanitize_input(mut input: PlayerInput) -> PlayerInput {
    if !input.yaw.is_finite() {
        input.yaw = 0.0;
    }
    if !input.direction.iter().all(|value| value.is_finite()) {
        input.direction = [0.0; 2];
    }
    let length = input.direction[0].hypot(input.direction[1]);
    if length > 1.0 {
        input.direction[0] /= length;
        input.direction[1] /= length;
    }
    input.yaw = input.yaw.clamp(
        -100.0 * std::f32::consts::TAU,
        100.0 * std::f32::consts::TAU,
    );
    input
}

fn accept_clients(listener: TcpListener, shared: Arc<HostShared>) {
    while !shared.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let worker_shared = Arc::clone(&shared);
                if let Err(error) = thread::Builder::new()
                    .name("mtt-lan-peer".to_string())
                    .spawn(move || serve_client(stream, worker_shared))
                {
                    let _ = shared.events.send(HostEvent::ServerError(format!(
                        "could not start a client: {error}"
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                let _ = shared.events.send(HostEvent::ServerError(format!(
                    "LAN listener failed: {error}"
                )));
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn serve_client(stream: TcpStream, shared: Arc<HostShared>) {
    if let Err(error) = serve_client_inner(stream, Arc::clone(&shared)) {
        if error.kind() != io::ErrorKind::ConnectionReset
            && error.kind() != io::ErrorKind::UnexpectedEof
            && !shared.stop.load(Ordering::Acquire)
        {
            let _ = shared.events.send(HostEvent::ServerError(format!(
                "LAN client disconnected: {error}"
            )));
        }
    }
}

fn serve_client_inner(mut stream: TcpStream, shared: Arc<HostShared>) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut writer = stream.try_clone()?;
    writer.set_write_timeout(Some(Duration::from_millis(250)))?;
    let hello = read_message::<_, ClientMessage>(&mut stream, MAX_MESSAGE_BYTES)?;
    let (protocol_version, player_name) = match hello {
        ClientMessage::Hello {
            protocol_version,
            player_name,
        } => (protocol_version, player_name),
        ClientMessage::Input(_) | ClientMessage::Gameplay(_) => {
            write_message(
                &mut writer,
                &ServerMessage::Rejected {
                    reason: "send a player greeting before joining".to_string(),
                },
            )?;
            return Ok(());
        }
    };
    if protocol_version != PROTOCOL_VERSION {
        write_message(
            &mut writer,
            &ServerMessage::Rejected {
                reason: "this game uses an incompatible multiplayer version".to_string(),
            },
        )?;
        return Ok(());
    }
    if let Err(reason) = validate_player_name(&player_name) {
        write_message(&mut writer, &ServerMessage::Rejected { reason })?;
        return Ok(());
    }

    let player_id;
    {
        let mut players = mutex_lock(&shared.players);
        let current_players = players.len() + 1;
        let advertisement = read_lock(&shared.advertisement).clone();
        if current_players >= usize::from(advertisement.max_players) {
            write_message(
                &mut writer,
                &ServerMessage::Rejected {
                    reason: "this LAN game is full".to_string(),
                },
            )?;
            return Ok(());
        }
        let duplicate_name = advertisement
            .host_name
            .eq_ignore_ascii_case(player_name.trim())
            || players
                .values()
                .any(|existing| existing.eq_ignore_ascii_case(player_name.trim()));
        if duplicate_name {
            write_message(
                &mut writer,
                &ServerMessage::Rejected {
                    reason: "a player with this profile name is already connected".to_string(),
                },
            )?;
            return Ok(());
        }
        player_id = shared.next_player_id.fetch_add(1, Ordering::Relaxed);
        players.insert(player_id, player_name.trim().to_string());
        update_player_count(&shared, players.len() + 1);
    }
    let _player_guard = HostPlayerGuard {
        shared: Arc::clone(&shared),
        player_id,
    };
    let (gameplay_sender, gameplay_receiver) = mpsc::channel();
    mutex_lock(&shared.gameplay_senders).insert(player_id, gameplay_sender);
    let advertisement = read_lock(&shared.advertisement).clone();
    write_message(
        &mut writer,
        &ServerMessage::Welcome {
            player_id,
            advertisement: advertisement.clone(),
            world_definition_xml: (*shared.world_definition_xml).clone(),
        },
    )?;
    let _ = shared.events.send(HostEvent::Connected {
        player_id,
        player_name: player_name.trim().to_string(),
    });
    stream.set_nonblocking(true)?;
    let mut pending = Vec::new();
    let mut scratch = [0_u8; 4096];
    let mut next_snapshot = Instant::now();
    loop {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        match stream.read(&mut scratch) {
            Ok(0) => break,
            Ok(length) => {
                pending.extend_from_slice(&scratch[..length]);
                if pending.len() > MAX_MESSAGE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "client message exceeded the size limit",
                    ));
                }
                while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
                    let line = pending.drain(..=newline).collect::<Vec<_>>();
                    let message: ClientMessage = decode_line(&line)?;
                    match message {
                        ClientMessage::Input(input) => {
                            let _ = shared.events.send(HostEvent::Input {
                                player_id,
                                input: sanitize_input(input),
                            });
                        }
                        ClientMessage::Gameplay(message) => {
                            validate_gameplay_message(&message).map_err(invalid_data)?;
                            let _ = shared
                                .events
                                .send(HostEvent::Gameplay { player_id, message });
                        }
                        ClientMessage::Hello { .. } => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "client sent another greeting after joining",
                            ));
                        }
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
        while let Ok(message) = gameplay_receiver.try_recv() {
            write_message(&mut writer, &ServerMessage::Gameplay(message))?;
        }
        if Instant::now() >= next_snapshot {
            let players = read_lock(&shared.snapshots).clone();
            write_message(&mut writer, &ServerMessage::Snapshot(players))?;
            next_snapshot = Instant::now() + NETWORK_TICK;
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

struct HostPlayerGuard {
    shared: Arc<HostShared>,
    player_id: u64,
}

impl Drop for HostPlayerGuard {
    fn drop(&mut self) {
        unregister_player(&self.shared, self.player_id);
    }
}

fn unregister_player(shared: &HostShared, player_id: u64) {
    mutex_lock(&shared.gameplay_senders).remove(&player_id);
    let removed = mutex_lock(&shared.players).remove(&player_id);
    if let Some(player_name) = removed {
        let count = mutex_lock(&shared.players).len() + 1;
        update_player_count(shared, count);
        let _ = shared.events.send(HostEvent::Disconnected {
            player_id,
            player_name,
        });
    }
}

fn update_player_count(shared: &HostShared, current_players: usize) {
    write_lock(&shared.advertisement).current_players =
        current_players.min(usize::from(MAX_PLAYERS)) as u8;
}

fn respond_to_discovery(socket: UdpSocket, shared: Arc<HostShared>) {
    let mut buffer = [0_u8; 1024];
    while !shared.stop.load(Ordering::Acquire) {
        match socket.recv_from(&mut buffer) {
            Ok((length, address)) => {
                if !matches!(
                    serde_json::from_slice::<DiscoveryPacket>(&buffer[..length]),
                    Ok(DiscoveryPacket::Probe { protocol_version }) if protocol_version == PROTOCOL_VERSION
                ) {
                    continue;
                }
                let advertisement =
                    DiscoveryPacket::Advertisement(read_lock(&shared.advertisement).clone());
                if let Ok(bytes) = encode(&advertisement) {
                    let _ = socket.send_to(&bytes, address);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                let _ = shared.events.send(HostEvent::ServerError(format!(
                    "LAN discovery failed: {error}"
                )));
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn client_worker(
    mut reader: TcpStream,
    mut writer: TcpStream,
    inputs: Receiver<PlayerInput>,
    gameplay: Receiver<GameplayMessage>,
    events: Sender<ClientEvent>,
    stop: Arc<AtomicBool>,
) {
    let mut latest_input = PlayerInput::default();
    let mut next_input = Instant::now();
    let mut pending = Vec::new();
    let mut scratch = [0_u8; 4096];
    let mut disconnect_reason = "the host closed the connection".to_string();
    'worker: while !stop.load(Ordering::Acquire) {
        while let Ok(input) = inputs.try_recv() {
            latest_input = sanitize_input(input);
        }
        while let Ok(message) = gameplay.try_recv() {
            if let Err(error) = write_message(&mut writer, &ClientMessage::Gameplay(message)) {
                disconnect_reason = format!("connection to host failed: {error}");
                break 'worker;
            }
        }
        if Instant::now() >= next_input {
            if let Err(error) = write_message(&mut writer, &ClientMessage::Input(latest_input)) {
                disconnect_reason = format!("connection to host failed: {error}");
                break;
            }
            next_input = Instant::now() + Duration::from_millis(33);
        }
        match reader.read(&mut scratch) {
            Ok(0) => break,
            Ok(length) => {
                pending.extend_from_slice(&scratch[..length]);
                if pending.len() > MAX_MESSAGE_BYTES {
                    disconnect_reason = "the host sent an oversized message".to_string();
                    break;
                }
                while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
                    let line = pending.drain(..=newline).collect::<Vec<_>>();
                    match decode_line::<ServerMessage>(&line) {
                        Ok(ServerMessage::Snapshot(players)) => {
                            let valid = players
                                .into_iter()
                                .filter(valid_snapshot)
                                .take(usize::from(MAX_PLAYERS))
                                .collect();
                            let _ = events.send(ClientEvent::Snapshot(valid));
                        }
                        Ok(ServerMessage::Gameplay(message)) => {
                            if let Err(error) = validate_gameplay_message(&message) {
                                disconnect_reason = format!("invalid host message: {error}");
                                stop.store(true, Ordering::Release);
                                break;
                            }
                            let _ = events.send(ClientEvent::Gameplay(message));
                        }
                        Ok(ServerMessage::Rejected { reason }) => {
                            disconnect_reason = reason;
                            stop.store(true, Ordering::Release);
                            break;
                        }
                        Ok(ServerMessage::Welcome { .. }) => {
                            disconnect_reason = "the host sent a second greeting".to_string();
                            stop.store(true, Ordering::Release);
                            break;
                        }
                        Err(error) => {
                            disconnect_reason = format!("invalid host message: {error}");
                            stop.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                disconnect_reason = format!("connection to host failed: {error}");
                break;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    let _ = events.send(ClientEvent::Disconnected(disconnect_reason));
}

fn read_message<R: Read, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
    limit: usize,
) -> io::Result<T> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0_u8; 1];
        match reader.read(&mut byte) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed before a complete message arrived",
                ))
            }
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) if line.len() >= limit => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "network message exceeded the size limit",
                ))
            }
            Ok(_) => line.push(byte[0]),
            Err(error) => return Err(error),
        }
    }
    serde_json::from_slice(&line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn decode_line<T: for<'de> Deserialize<'de>>(line: &[u8]) -> io::Result<T> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    serde_json::from_slice(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_message<W: Write, T: Serialize>(writer: &mut W, message: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "network message exceeded the size limit",
        ));
    }
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err("network message exceeded the size limit".to_string());
    }
    Ok(bytes)
}

fn mutex_lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn write_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::thread;

    #[test]
    fn player_names_reject_blank_long_or_controlled_values() {
        assert!(validate_player_name("  ").is_err());
        assert!(validate_player_name(&"x".repeat(33)).is_err());
        assert!(validate_player_name("Alex\nGuest").is_err());
        assert!(validate_player_name("Alex Guest").is_ok());
    }

    #[test]
    fn client_input_is_bounded_and_non_finite_values_are_neutralized() {
        let bounded = sanitize_input(PlayerInput {
            sequence: 1,
            direction: [3.0, 4.0],
            yaw: 2.0,
            sprint: true,
            jump: false,
        });
        assert!((bounded.direction[0] - 0.6).abs() < 0.0001);
        assert!((bounded.direction[1] - 0.8).abs() < 0.0001);

        let safe = sanitize_input(PlayerInput {
            sequence: 2,
            direction: [f32::NAN, 1.0],
            yaw: f32::INFINITY,
            sprint: false,
            jump: true,
        });
        assert_eq!(safe.direction, [0.0, 0.0]);
        assert_eq!(safe.yaw, 0.0);
    }

    #[test]
    fn host_settings_bound_player_count_and_world_definition_size() {
        let mut settings = HostSettings {
            game_name: "Weekend World".to_string(),
            host_name: "Alex".to_string(),
            world_name: "Home".to_string(),
            max_players: 4,
            world_definition_xml: "<world />".to_string(),
        };
        assert!(validate_host_settings(&settings).is_ok());
        settings.max_players = 5;
        assert!(validate_host_settings(&settings).is_err());
        settings.max_players = 4;
        settings.world_definition_xml = "x".repeat(MAX_WORLD_DEFINITION_BYTES + 1);
        assert!(validate_host_settings(&settings).is_err());
    }

    #[test]
    fn wire_messages_round_trip_with_line_delimiter() {
        let input = ClientMessage::Input(PlayerInput {
            sequence: 1,
            direction: [0.25, -0.5],
            yaw: 1.25,
            sprint: true,
            jump: false,
        });
        let mut bytes = serde_json::to_vec(&input).unwrap();
        bytes.push(b'\n');
        let decoded: ClientMessage = decode_line(&bytes).unwrap();
        assert_eq!(decoded, input);
    }

    #[test]
    fn gameplay_messages_validate_topics_and_decode_typed_payloads() {
        let payload = serde_json::json!({ "item_id": 7, "quantity": 2 });
        let message = GameplayMessage::new("inventory.transfer.request", &payload).unwrap();
        let decoded: serde_json::Value = message.decode().unwrap();
        assert_eq!(decoded, payload);
        assert!(GameplayMessage::new("inventory transfer", &payload).is_err());
        assert!(
            GameplayMessage::new("inventory.transfer", &"x".repeat(MAX_MESSAGE_BYTES)).is_err()
        );
    }

    #[test]
    fn loopback_host_accepts_a_client_and_sends_authoritative_snapshots() {
        let host = LanHost::start(HostSettings {
            game_name: "Test LAN World".to_string(),
            host_name: "Host".to_string(),
            world_name: "World".to_string(),
            max_players: 2,
            world_definition_xml: "<world />".to_string(),
        })
        .unwrap();
        let address = SocketAddr::new(
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            host.address().port(),
        );
        assert!(LanClient::connect(address, "host").is_err());
        let client = LanClient::connect(address, "Guest").unwrap();
        assert_eq!(client.advertisement.game_name, "Test LAN World");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut connected = false;
        while Instant::now() < deadline {
            if matches!(
                host.try_recv_event(),
                Some(HostEvent::Connected {
                    player_id: 2,
                    player_name
                }) if player_name == "Guest"
            ) {
                connected = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(connected, "host did not report the joined player");

        client.send_input(PlayerInput {
            sequence: 1,
            direction: [0.5, -0.5],
            yaw: 0.5,
            sprint: true,
            jump: true,
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut input_received = false;
        while Instant::now() < deadline {
            if matches!(
                host.try_recv_event(),
                Some(HostEvent::Input {
                    player_id: 2,
                    input
                }) if input.sequence == 1
                    && input.direction == [0.5, -0.5]
                    && input.sprint
                    && input.jump
            ) {
                input_received = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(input_received, "host did not receive player movement input");

        host.set_snapshot(vec![PlayerSnapshot {
            player_id: 2,
            name: "Guest".to_string(),
            position: [1.0, 2.0, 3.0],
            yaw: 0.5,
            vertical_velocity: 0.0,
            last_processed_input_sequence: 1,
        }]);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut snapshot_received = false;
        while Instant::now() < deadline {
            if matches!(
                client.try_recv_event(),
                Some(ClientEvent::Snapshot(players))
                    if players.len() == 1
                        && players[0].position == [1.0, 2.0, 3.0]
                        && players[0].vertical_velocity == 0.0
                        && players[0].last_processed_input_sequence == 1
            ) {
                snapshot_received = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            snapshot_received,
            "client did not receive the host snapshot"
        );

        let request = serde_json::json!({ "item_id": 7, "quantity": 2 });
        client
            .send_gameplay("inventory.transfer.request", &request)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut request_received = false;
        while Instant::now() < deadline {
            if matches!(
                host.try_recv_event(),
                Some(HostEvent::Gameplay { player_id: 2, message })
                    if message.topic == "inventory.transfer.request" && message.payload == request
            ) {
                request_received = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            request_received,
            "host did not receive the gameplay request"
        );

        let update = serde_json::json!({ "weight": 12.5 });
        assert_eq!(
            host.broadcast_gameplay("inventory.changed", &update)
                .unwrap(),
            1
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut update_received = false;
        while Instant::now() < deadline {
            if matches!(
                client.try_recv_event(),
                Some(ClientEvent::Gameplay(message))
                    if message.topic == "inventory.changed" && message.payload == update
            ) {
                update_received = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            update_received,
            "client did not receive the gameplay update"
        );

        host.send_gameplay_to(
            2,
            "inventory.result",
            &serde_json::json!({"accepted": true}),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut direct_message_received = false;
        while Instant::now() < deadline {
            if matches!(
                client.try_recv_event(),
                Some(ClientEvent::Gameplay(message))
                    if message.topic == "inventory.result"
                        && message.payload == serde_json::json!({"accepted": true})
            ) {
                direct_message_received = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            direct_message_received,
            "client did not receive the targeted gameplay message"
        );
    }
}
