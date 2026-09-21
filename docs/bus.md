# Central Command Bus

Decoupled system-to-system pub/sub in `game/core/bus.py`. Systems shout into
the void with `emit()`/`post()`; other systems listen with `subscribe()`.
Nobody imports anybody — the bus is the only shared import. Standalone:
no legacy system or ECS file was modified for v1.

## Quick start

```python
from game.core.bus import emit, subscribe

subscribe("player.move", lambda e: print(e.payload))
emit("player.move", {"player_id": 1, "pos": [10, 0, 5]})
```

## Topics + wildcards

Topics are lowercase dot-strings (`player.move`). Patterns accept:

- `*` — exactly one segment (`player.*` matches `player.move`, not `player.move.fast`)
- `**` — zero or more segments (`player.**` matches everything under `player`; `**` matches all)

## Delivery modes

```python
from game.core.bus import emit, post, drain

emit("player.move", {...})   # immediate: all matching listeners run now
post("game.tick", {...})     # deferred: enqueued until drain()
drain()                      # FIFO; posts made during drain wait for the next one
drain(limit=10)              # tick-budgeted delivery, returns count delivered
```

One bad listener never crashes `emit()`/`drain()` — it warns and continues.
Listeners may safely `emit()`/`post()` re-entrantly (RLock-guarded).

## Priorities

```python
subscribe("player.move", on_move, priority=10)  # higher runs first
```

Ties keep subscribe order. Sorting is `(-priority, sequence)`.

## Sticky events (late-joiner catch-up)

```python
emit("game.state", {"tick": 7}, sticky=True)
subscribe("game.state", on_state, receive_sticky=True)  # on_state fires immediately
get_sticky("game.state")   # latest sticky dict or None
clear_sticky("game.state") # 1 cleared; clear_sticky() clears all
```

Wildcard subscribers with `receive_sticky=True` get every matching sticky event.

## History + replay

```python
history("player.**", limit=50, since_id=0)  # recent events, newest last
replay("player.**")  # re-deliver matches (fresh ids, replay=True)
```

History is a 256-entry ring buffer. Replays are NOT re-appended (repeated
replays can't grow the buffer) and never stored as sticky.

## XML event definitions (`data/bus_events.xml`)

```xml
<event topic="player.move">
  <description>A player's position changed.</description>
  <field name="player_id" type="int" required="true" />
  <field name="pos" type="list" required="true" />
</event>
```

Field types: `int | float | bool | str | list`. Validation is **warn-only**:
`emit()`/`post()` always deliver. API: `load_event_defs()`,
`list_event_topics()`, `get_event_def(topic)`, `validate(topic, payload)`.

## ECS hook (opt-in, no ECS files touched)

```python
from game.core.ecs import World
from game.core.bus import attach_world, WorldBusSystem

world = World()
detach = attach_world(world, emit_components=True)
# -> ecs.entity_created {entity_id}, ecs.entity_destroyed,
#    ecs.component_added/removed {entity_id, type}

world.add_system(WorldBusSystem())  # ecs.tick {dt} every World.update()
world.update(0.016)

detach()  # world is quiet again (originals restored)
```

`attach_world` wraps instance methods only; attaching twice returns the
same detach handle.

## Output bridge (opt-in)

```python
disable = enable_output_bridge("**")  # bus traffic appears in dashboards
disable()  # or disable_output_bridge() to remove all bridges
```

Off by default. Forwards matching events to `game.core.output` as
`[topic] payload` messages.

## Dashboard commands (`bus.*`)

`bus.emit`, `bus.post`, `bus.drain`, `bus.history`, `bus.topics`
(known defs + live subscriptions + queue size), `bus.sticky`,
`bus.clear_queue` (dev), `bus.clear_sticky` (dev).

## Introspection / tests

`listener_count(topic?)`, `list_subscriptions()`, `queue_size()`,
`clear_queue()`, `clear_history()`, `_reset_for_tests()` (clears runtime
state but keeps XML defs; `clear_cache()` resets defs).

## Live emitters (v1)

- `state.py` money mutators → `economy.balance_changed {player_id, balance}`
  (covers `wallet`, `bank`, shops, `economy.*` commands — exactly once).
- `player_manager` → `player.add {player_id, pos}`, `player.move`,
  `player.remove {player_id}`.
- Quiet by design: save/load restore, failed ops, and reads emit nothing.
