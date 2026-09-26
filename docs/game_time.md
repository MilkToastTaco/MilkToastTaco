# Game Time System

> **Status:** v1 — 2026-09-25
> **Location:** `game/systems/gameplay/game_time_system/`
> **Bus topics:** `game.time_tick`, `game.time_scale_changed`, `game.time_skipped`

---

## Overview

The game time system drives in-game time independently of real-world time.
It converts real frame-time (`dt`) into game-time seconds by applying a
**time scale multiplier**, then broadcasts the result on the event bus so
any downstream system (weather, NPC schedules, jobs, fuel burn, etc.) can
react to time passing without importing this module.

The system is the single source of truth for "what time is it in the game
world right now?" Every other system that needs the current date/time should
read from the `game.time_tick` event payload rather than keeping their own
clock.

---

## Time Scales

| Scale | Multiplier | 1 real second = |
|---|---|---|
| `1x` | 1 | 1 in-game second (real-time) |
| `2x` | 2 | 2 in-game seconds |
| `5x` | 5 | 5 in-game seconds |
| `7x` | 7 | 7 in-game seconds |
| `10x` | 10 | 10 in-game seconds (~1 game min/6 real secs) |
| `15x` | 15 | 15 in-game seconds |
| `20x` | 20 | 20 in-game seconds (~1 game hour/3 real mins) |
| `25x` | 25 | 25 in-game seconds (~1 game day/~58 real mins) |

At `25x`, one full in-game day takes about **58 real minutes**.

---

## Architecture

```
GameTimeSystem (public API)
  │
  ├─ tick(real_dt)       →  game.time_tick
  ├─ set_scale(scale)    →  game.time_scale_changed
  ├─ skip_by(seconds)    →  game.time_skipped
  ├─ skip_to_hour(hour)  →  game.time_skipped
  ├─ save_state() / load_state()   ← save system
  │
  └─ GameTimeClock (arithmetic layer)
       │  real_dt × multiplier → game_dt
       │  max-dt cap: 0.1 s per tick
       │  total_game_seconds, total_real_seconds
       │
       └─ GameDateTime (calendar)
            year / month / day / hour / minute / second / second_frac
            total_days (monotone, for day-of-week)
            leap years, correct month lengths
```

The three-layer design means:

- **`GameDateTime`** is pure calendar math — no time scale, no bus.
- **`GameTimeClock`** is pure arithmetic — no bus, no save I/O.
- **`GameTimeSystem`** handles bus events and save integration — no math.

Each layer is independently unit-tested.

---

## Calendar Model

- **Epoch:** Year 1, January 1, 00:00:00 (Monday).
  The game world has its own history, so no real-world calendar mapping.
- **Months:** Standard Gregorian month lengths (31/30/28-29 days).
- **Leap years:** Standard rule — divisible by 4, except centuries not
  divisible by 400.
- **Day of week:** Derived from `total_days % 7` (0 = Monday).
- **Sub-second precision:** Stored as `second_frac: f64` so smooth
  interpolation works correctly at high time scales.

---

## Bus Events

All events are documented in `data/bus_events.xml`. Brief summary:

### `game.time_tick`

Emitted every frame where `game_dt > 0`. This is the heartbeat that all
time-dependent systems should subscribe to.

Key payload fields:
```json
{
  "game_dt": 0.25,
  "real_dt": 0.01,
  "scale": "25x",
  "scale_multiplier": 25.0,
  "total_game_seconds": 12345.0,
  "year": 1,  "month": 3,  "day": 15,
  "hour": 14, "minute": 32, "second": 7,
  "day_name": "Wednesday",
  "month_name": "March",
  "display_long": "Wednesday 15 March Year 1, 14:32:07",
  "display_iso": "Y0001-03-15 14:32:07"
}
```

### Boundary flags (added 2026-09-26 for the bank system)

Both `game.time_tick` and `game.time_skipped` also carry these purely
additive fields so time-driven systems (bank interest/fees, schedules) can
react without tracking watermarks from scratch:

| Field | Meaning |
|---|---|
| `prev_total_days` | `total_days` before this tick/skip |
| `days_elapsed` | `total_days - prev_total_days` (saturating, ≥ 0) |
| `day_changed` | calendar date (y/m/d) differs from before |
| `month_changed` | calendar month (y/m) differs from before |
| `year_changed` | calendar year differs from before |

`game.time_skipped` additionally carries `total_days` now (previously only
`time_tick` had it). Old listeners that ignore the new fields are
unaffected.

### `game.time_scale_changed`

Emitted immediately when `set_scale()` is called.

Key payload fields:
```json
{
  "old_scale": "1x",
  "new_scale": "10x",
  "old_multiplier": 1.0,
  "new_multiplier": 10.0
}
```

### `game.time_skipped`

Emitted after any skip operation. Real time did **not** advance.
Systems must treat this as a discontinuity and re-evaluate all
time-based state immediately.

Key payload fields:
```json
{
  "skip_seconds": 28800.0,
  "skip_reason": "skip_to_hour_08",
  "target_hour": 8
}
```

---

## Usage

### Basic setup

```rust
use mtt_game::gameplay::game_time_system::game_time_system::GameTimeSystem;
use mtt_game::gameplay::game_time_system::game_time_scale::TimeScale;
use std::sync::Arc;

let mut time = GameTimeSystem::new();

// Wire to the event bus (strongly recommended):
let bus = Arc::clone(&my_event_bus);
time.set_event_sink(Arc::new(move |topic, payload| {
    bus.emit(topic, payload, "game_time", false).ok();
}));
```

### Game loop integration

```rust
// Call once per frame from your update loop.
// The system handles clamping, scale multiplication, and event emission.
time.tick(frame_dt_seconds);
```

### Changing speed

```rust
// Jump to 10× speed:
time.set_scale(TimeScale::X10);

// Use the step helpers for a speed-up button:
if let Some(faster) = time.scale().faster() {
    time.set_scale(faster);
}
```

### Skipping time

```rust
// Skip ahead 8 in-game hours (e.g. "sleep until morning"):
time.skip_by(8.0 * 3600.0).unwrap();

// Skip to the next 07:00 (same day or tomorrow):
time.skip_to_hour(7);
```

### Subscribing to time events from another system

```rust
// In your system's setup:
bus.subscribe("game.time_tick", move |event| {
    let hour = event.payload["hour"].as_u64().unwrap_or(0);
    // React to the new hour...
}, 0, false).unwrap();

// React to skips:
bus.subscribe("game.time_skipped", move |event| {
    // A discontinuity happened — re-evaluate schedules, weather, etc.
}, 0, false).unwrap();
```

### Save/load integration

```rust
// Register with the save registry during startup:
use mtt_game::engine::engine_save_registry::FnProvider;
use std::sync::{Arc, Mutex};

let time_arc = Arc::new(Mutex::new(time));
let t_save = Arc::clone(&time_arc);
let t_load = Arc::clone(&time_arc);

registry.register(FnProvider::new(
    "game_time",
    move || Ok(t_save.lock().unwrap().save_state()),
    move |v| { t_load.lock().unwrap().load_state(v); Ok(()) },
    vec!["all".to_string()],
).unwrap()).unwrap();
```

---

## Max-DT Cap

The clock clamps incoming `real_dt` to **0.1 seconds** per tick before
applying the scale. This prevents a 5-second frame stall from advancing
the calendar by `5 × 25 = 125` in-game seconds in a single step.

At 60 FPS the typical frame time is ~0.016 s — well under the cap, so
normal play is unaffected. The cap only fires during lag spikes or when
the process is backgrounded.

---

## Files

| File | Purpose |
|---|---|
| `game_time_scale.rs` | `TimeScale` enum, multipliers, step helpers |
| `game_time_calendar.rs` | `GameDateTime` calendar math, save/load |
| `game_time_clock.rs` | `GameTimeClock` tick driver, skip logic |
| `game_time_system.rs` | `GameTimeSystem` public API, bus events |
| `mod.rs` | Module root, re-exports |

---

## Design notes

- **No global state.** `GameTimeSystem` is an explicit instance, not a
  singleton. Tests create fresh instances for isolation.
- **Injectable event sink.** The bus is passed in as a closure; the system
  has no direct dependency on `EventBus`. If no sink is set, events are
  silently discarded.
- **Panicking sinks are caught.** A bad bus connection can never crash the
  game loop — panics inside the sink are caught and dropped (mirrors the
  Python warn-and-continue pattern).
- **Skips are discontinuities.** `real` time doesn't advance during a skip.
  `total_real_seconds` stays flat. `total_game_seconds` does advance.
  Systems subscribed to `game.time_skipped` should treat it as a jump-cut.
