# Game3D Multiplayer API

This guide is for Game3D systems that need to read session state or synchronize
gameplay. The LAN transport and Game3D-facing helpers are available through the
`game3d::multiplayer` module. The Game3D app already installs
`MultiplayerPlugin`; gameplay systems should use its resources and messages,
not open sockets or add another network loop.

Examples below use these imports:

```rust
use bevy::ecs::message::MessageReader;
use bevy::log::{info, warn};
use bevy::prelude::Res;
use serde::{Deserialize, Serialize};
use mtt_game3d::multiplayer::{MultiplayerMessage, MultiplayerSession};
```

## Session roles and player identity

Read `MultiplayerSession` as a Bevy resource. Its helpers describe this process'
role and the stable player IDs assigned by the host:

```rust
fn inspect_session(session: Res<MultiplayerSession>) {
    let local_id = session.local_player_id();
    let hosting = session.is_host();
    let joined = session.is_client();
    let can_commit_shared_state = session.is_authoritative();

    for (player_id, player) in session.players_with_ids() {
        info!("{player_id}: {}", player.name);
    }

    let local_player = session.player(local_id);
}
```

`mode()` returns `SessionMode::{Offline, Hosting, Joined}`. `players()` iterates
listings without IDs, `players_with_ids()` includes IDs, and `player(id)` looks
up one listing. Player 1 is the host. A joined client is not authoritative for
shared world state; offline play and hosting are authoritative locally.

Use `is_authoritative()` for durable shared-world state: offline play and the host
may commit it locally, while joined clients submit intents for the host to
validate and commit. This does not prevent a client from simulating entities it
owns, such as its own player or the vehicle it is driving. `is_host()` is
stricter and is appropriate when handling a network request or sending a host
response.

## Owner-simulated player and vehicle state

The local player simulates its own movement and sends `player.state` to the host
at 20 updates per second. The host associates the state with the actual sender
ID, checks that the values are valid, saves the latest position, and includes
it in the snapshots relayed to clients. Clients smooth remote players from
those snapshots; their own movement is never rewound to a host position.

The driver simulates a catalog vehicle locally and sends `vehicle.state` to the
host. The host accepts it only when that sender is the vehicle's current,
host-approved driver and the vehicle identity matches. Other peers receive the
relayed state and interpolate the vehicle. Vehicle entry and exit remain host
validated; persistent interactions with other shared objects should use the
host-commit request/result pattern below.

## Animated players and placed-object interactions

Remote player visuals use the same character scene as the local player. Their
idle or walk animation is selected from the interpolated player transform, so
the animation does not need a separate network payload.

Placed objects receive stable UUIDs that are saved with their world data and
used to identify the same object in each peer's ECS world. Joined clients ask
the host for a chunked snapshot when they connect. The host also sends
incremental updates when it places another object. Clients restore those
objects through the regular placed-item loader so their catalog model and
saved item data are preserved.

The world-interaction system owns four gameplay topics:

| Topic | Direction | Purpose |
|---|---|---|
| `world.interaction.objects.request` | Client → Host | Request the initial placed-object snapshot |
| `world.interaction.objects` | Host → One client | Deliver snapshot chunks or a newly placed object |
| `world.interaction.update` | Client → Host | Submit a local hold, release, pose, or hinge-angle update |
| `world.interaction.state` | Host → All clients | Relay the accepted object pose, hinge angle, and interaction owner |

Clients predict their own object movement locally, then send updates to the
host. The host checks the sender, object identity, interaction eligibility,
reach, pose, and hinge limits; it arbitrates one interaction owner per object
and relays accepted state. The host applies its own interactions directly and
broadcasts them through the same state topic. This synchronizes physical
holding, rotation, and configured hinges; it does not synchronize inventory,
placement controls, or unrelated item actions.

## Gameplay messages

Gameplay messages have a namespaced topic and a payload that implements
`serde::Serialize`. On receipt, the system decodes the JSON payload into its
own `serde::Deserialize` type. The transport supports these directions:

| Helper | Allowed sender | Receivers |
|---|---|---|
| `send_to_host(topic, payload)` | Joined client | Host gameplay systems |
| `broadcast_gameplay(topic, payload)` | Host | Every connected client |
| `send_gameplay_to_player(id, topic, payload)` | Host | One connected client |

`broadcast_gameplay` returns the number of connected clients the message was
queued for. Each helper returns an error when used in the wrong session role,
when serialization fails, or when the message cannot be queued.

Use `MultiplayerMessage` with a Bevy `MessageReader` to receive messages. The
plugin registers this message type. Each system gets its own reader and should
ignore topics it does not own:

```rust
#[derive(Serialize, Deserialize)]
struct TransferRequest {
    item_id: u64,
    quantity: u32,
}

#[derive(Serialize)]
struct TransferUpdate {
    item_id: u64,
    quantity: u32,
}

fn handle_transfer_requests(
    mut incoming: MessageReader<MultiplayerMessage>,
    session: Res<MultiplayerSession>,
) {
    for message in incoming.read() {
        if message.topic != "inventory.transfer.request" || !session.is_host() {
            continue;
        }
        if session.player(message.from_player_id).is_none() {
            continue;
        }

        let request: TransferRequest = match message.decode() {
            Ok(request) => request,
            Err(error) => {
                warn!("Ignoring invalid inventory request: {error}");
                continue;
            }
        };

        // Validate the request against authoritative inventory and player state.
        // `message.from_player_id` identifies the connected client that asked.
        let _ = (request, message.from_player_id);
    }
}
```

A client can send a request like this:

```rust
fn request_transfer(
    session: Res<MultiplayerSession>,
    request: &TransferRequest,
) {
    if let Err(error) = session.send_to_host("inventory.transfer.request", request) {
        warn!("Could not send inventory request: {error}");
    }
}
```

The catalog wheeled-vehicle system uses the same channel: clients send
`vehicle.interact.request` when asking to enter or exit, then send
`vehicle.state` while driving. The host validates occupancy and vehicle
identity, but does not simulate client-driven vehicle physics.

After validating and applying a request, the host should send the resulting
authoritative state, not echo an untrusted client state:

```rust
fn publish_transfer_result(
    session: Res<MultiplayerSession>,
    update: &TransferUpdate,
) {
    if let Err(error) = session.broadcast_gameplay("inventory.changed", update) {
        warn!("Could not publish inventory update: {error}");
    }
}
```

For private results, such as a request rejection, use
`send_gameplay_to_player(message.from_player_id, topic, payload)`. On a client,
host-originated messages identify player 1 in `from_player_id`; use
`message.is_from_host()` when a handler needs to check that explicitly.

Topics are 1–64 ASCII letters, numbers, `.`, `_`, `-`, or `/`; use lowercase
dot-separated names and include the owning system and purpose, for example
`vehicle.spawn.request` and `vehicle.spawned`. A complete encoded message is
limited to 16 KiB. Messages are delivered over the connected TCP session; they
are not an application-level acknowledgement that the receiver accepted or
applied the payload. Owner state remains client-authored; the host checks
sender ownership before relaying it. The transport sends player snapshots every
50 ms, while Game3D renders remote movement slightly behind arrival time to
smooth packet timing. This transport change uses protocol version 4, so hosts
and clients need mutually compatible builds.

## Rules for new synchronized systems

1. Decide who owns the truth. Durable shared-world state is host-committed.
   Player movement and the physics of a vehicle's current driver are owner
   simulated, then relayed by the host after sender/ownership checks.
2. Give the system its own topic namespace and small, versionable payload
   structs. Do not send ECS entities, `Transform`s, or whole save documents.
3. Read `MultiplayerMessage` in a dedicated system. Check the topic, session
   role, sender identity, payload shape, permissions, and current world state
   before applying anything.
4. For durable shared changes, broadcast only after the host commit succeeds
   and use a targeted response for private results. For owner-simulated state,
   relay only after validating the sender's ownership. Report send/decode
   errors through the game's normal logging path.
5. Add persistence through the existing save system when the data belongs in a
   world save. Network delivery does not save gameplay state automatically.
6. Add tests for invalid requests, role restrictions, successful state changes,
   and the messages other clients should observe.

The generic message channel makes systems easy to extend, but it does not
automatically synchronize vehicles, inventory, jobs, tools, terrain, or any
other feature. Each system still needs its own authority rules, validation,
replication behavior, persistence, and tests.
