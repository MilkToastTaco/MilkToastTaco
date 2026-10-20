# Central Command Bus

Decoupled system-to-system pub/sub in `game/systems/engine/engine_event_bus.rs`.
Systems shout into the void with `emit()`/`post()`; other systems listen with
`subscribe()`. Nobody imports anybody — the bus is the only shared dependency.

(The original Python bus lives on in `archive/game_old/core/bus.py`; the Rust
port below is what the game actually runs.)

## Quick start

```rust
use std::sync::Arc;
use mtt_game::engine::engine_event_bus::EventBus;
use serde_json::json;

let bus = Arc::new(EventBus::new());
bus.subscribe("player.move", |e| println!("{}", e.topic), 0, false).unwrap();
bus.emit("player.move", json!({"player_id": 1}), "my_system", false).unwrap();
```

## The Bevy wiring (how the gameplay loop connects)

The game owns ONE shared bus as a Bevy resource (`game/src/bus.rs`):

- `BusResource(pub Arc<EventBus>)` — `Res<BusResource>` in any Bevy system.
- `EventBusPlugin` — adds the resource + drains the deferred queue every
  frame in `Last`. Already added in `run()`; new Bevy code just reads the
  resource.
- `bus_sink_for(&bus.0, "source")` — builds a `BusSink` closure for the
  plain-Rust gameplay sims. Every sim (`game_time`, `bank_wallet`, `radio`,
  `vehicle`, …) takes an `EventSink = Arc<dyn Fn(&str, Value)>` and defaults
  it to a no-op, so wiring a whole sim is one call at startup:

```rust,ignore
// time.set_event_sink(bus_sink_for(&bus.0, "game_time"));
// bank.set_event_sink(bus_sink_for(&bus.0, "bank_wallet"));
// radio.set_events(bus_sink_for(&bus.0, "radio"));
```

Sink delivery failures (bad topic, tripped rate limit) warn inside the bus
and are swallowed — a listener must never break game logic.

## Topics + wildcards

Topics are lowercase dot-strings (`player.move`), namespaced
`domain.entity.verb` (e.g. `bank.loan_created`). Patterns accept:

- `*` — exactly one segment (`player.*` matches `player.move`, not `player.move.fast`)
- `**` — zero or more segments (`player.**` matches everything under `player`; `**` matches all)

## Delivery modes

```rust,ignore
bus.emit("player.move", payload, "my_system", false)?; // immediate
bus.post("game.tick", payload, "my_system", false)?;   // deferred to drain()
bus.drain(None);     // FIFO; posts made during drain wait for the next one
bus.drain(Some(10)); // tick-budgeted delivery, returns count delivered
```

One bad listener never crashes `emit()`/`drain()` — it warns and continues.
Listeners may safely `emit()`/`post()` re-entrantly (the lock is never held
while calling out).

`BusResource` drains automatically once per frame, so Bevy code can `post`
freely and have it delivered at end of frame.

The delivery system emits `delivery.job_accepted` and
`delivery.job_completed` with player, endpoint, distance, and payment data.
Other systems can subscribe without depending on the delivery UI; definitions
live in `data/bus_events.xml`.

## Priorities

Higher runs first; ties keep subscribe order. Sorting is `(-priority, seq)`.

## One-shot listeners

```rust,ignore
bus.once("trade.accepted", |e| println!("got {}", e.topic), 0)?;
// fires on the next match, then unsubscribes itself.
// Returns the id — `unsubscribe(id)` cancels before it fires.
```

Also `once_named` (diagnostics name) and `subscribe_guard` (RAII
unsubscribe-on-drop).

## Sticky events (late-joiner catch-up)

Latest event per exact topic replays to late subscribers that opt in with
`receive_sticky = true`. `get_sticky` / `clear_sticky` included; wildcard
subscribers get every matching sticky event.

## History + replay

```rust,ignore
bus.history("player.**", 50, 0)?;        // oldest 50 matches (legacy order)
bus.history_latest("player.**", 20, 0)?; // NEWEST 20 (dashboards, catch-up)
bus.replay("player.**", None)?;          // re-deliver (fresh ids, replay=true)
```

History is a 256-entry ring buffer. Replays are NOT re-appended (repeated
replays can't grow the buffer) and never stored as sticky.

## Spam guards (rate limits)

Hot per-frame topics (a 60fps `game.tick` wraps the 256-entry history in
~4s) should set an opt-in cap:

```rust,ignore
bus.set_rate_limit("game.tick", 20)?; // max 20/sec; over-budget DROPS
```

Over-budget `emit`/`post` warns and returns `BusError::RateLimited` — the
event never touches history, queue, or listeners. Emitters on hot topics
should use `.ok()` rather than `unwrap()`. Manage with
`clear_rate_limit` / `clear_all_rate_limits` / `list_rate_limits`.

Keep output bridges narrow (`player.**`, never `**` on a hot loop) so one
chatty system can't drown its downstream.

## XML event definitions (`data/bus_events.xml`)

Known topics + payload shapes for agreement between systems. Validation is
**warn-only**: `emit()`/`post()` always deliver (unless rate-limited).

```xml
<event topic="player.move" version="1">
  <description>A player's position changed.</description>
  <field name="player_id" type="int" required="true" />
  <field name="speed" type="float" required="false" since="1.1" />
</event>
```

Field types: `int | float | bool | str | list`. Optional evolution metadata:
`version` / `since` / `deprecated` (+ `deprecated-reason`, `replaced-by`)
on events, `since` / `deprecated` on fields. Old files without them parse
exactly as before.

API: `load_event_defs()`, `list_event_topics()`, `get_event_def(topic)`,
`validate(topic, payload)`, plus `parse_defs_str(xml)` for tooling.

## The extensibility contract (read before touching `bus_events.xml`)

New features MUST extend the bus without breaking old systems. The rules:

1. **Never rename or delete a topic.** Deprecate instead
   (`deprecated="true" deprecated-reason="..." replaced-by="new.topic"`)
   and keep the old one emitting.
2. **New fields MUST be optional** (`required="false"`). Old emitters don't
   send them; validation stays green.
3. **Never change a field's type**, never flip optional → required, never
   remove a field. Relaxing required → optional is fine.
4. **Bump `version="N"`** on every change to a topic.
5. **Listeners MUST ignore unknown fields**; emitters MUST fill every
   required field and SHOULD fill optional ones they know.
6. **New topics are always safe** — pick a fresh `domain.entity.verb` name
   under your system's domain.

`check_compatibility(old, new)` machine-checks two registry snapshots for
exactly these rules (removed topic, version decrease, new required field,
removed field, optional→required, type change) and returns one string per
break — empty means safe to ship. Run it in tests/CI before merging a
`bus_events.xml` change; the bus unit tests show the pattern.

## ECS helpers

`emit_ecs_entity_created/destroyed/component_added/component_removed/tick`
(prefix, …) — call these from world code directly (no monkey-patching;
the Rust ECS calls helpers instead of the Python `attach_world` wrap).

## Output bridge (opt-in)

`bridge(pattern, sink)` forwards matching events into any caller sink.
Off by default; keep the pattern narrow (see spam guards).

## Introspection / tests

`listener_count(topic?)`, `list_subscriptions()`, `listeners_for(topic)`,
`queue_size()`, `clear_queue()`, `clear_history()`, `reset_for_tests()`
(clears runtime state incl. rate limits, keeps XML defs),
`clear_def_cache()`.

## Live emitters

- Save manager `save_with_bus` / `load_with_bus` / `auto_save_with_bus` →
  `save.game_saved` / `save.game_loaded` / `save.auto_save` (best-effort:
  bus failures warn, the save still counts).
- Gameplay sims (`game_time`, `bank_wallet`, `radio`, `vehicle`) expose
  `EventSink`s and default to no-op until `run()`-time code hands them
  `bus_sink_for(...)` — wire each sim once at startup and the rats nest
  grows without touching existing systems.
