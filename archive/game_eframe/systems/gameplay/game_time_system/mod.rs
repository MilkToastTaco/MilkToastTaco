//! MTT game time system module root
//! (`game/systems/gameplay/game_time_system/`).
//!
//! Drives in-game time progression independently of real-world time.
//! Any game system that needs to react to time passing subscribes to the
//! `game.time_tick` bus topic — no direct import of this module required.
//!
//! ## System overview
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────┐
//! │ GameTimeSystem (public API)                                     │
//! │  tick(real_dt)       → emits game.time_tick                    │
//! │  set_scale(scale)    → emits game.time_scale_changed           │
//! │  skip_by(seconds)    → emits game.time_skipped                 │
//! │  skip_to_hour(hour)  → emits game.time_skipped                 │
//! │  save_state() / load_state()  ← save system integration        │
//! │                                                                 │
//! │  ┌──────────────────────────────────────────────────────────┐  │
//! │  │ GameTimeClock (arithmetic layer)                         │  │
//! │  │  real_dt × TimeScale.multiplier() → game_dt             │  │
//! │  │  max-dt cap: 0.1 s (prevents stall explosions)          │  │
//! │  │  total_game_seconds, total_real_seconds accumulators     │  │
//! │  │                                                          │  │
//! │  │  ┌──────────────────────────────────────────────────┐   │  │
//! │  │  │ GameDateTime (calendar)                          │   │  │
//! │  │  │  year / month / day / hour / minute / second     │   │  │
//! │  │  │  second_frac (sub-second precision at 25×)       │   │  │
//! │  │  │  total_days (monotone, for day-of-week)          │   │  │
//! │  │  │  leap years, month-length carry                  │   │  │
//! │  │  └──────────────────────────────────────────────────┘   │  │
//! │  └──────────────────────────────────────────────────────────┘  │
//! │                                                                 │
//! │  TimeScale enum  1x 2x 5x 7x 10x 15x 20x 25x                  │
//! └─────────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## Bus topics (see `data/bus_events.xml`)
//!
//! | Topic | Payload highlights |
//! |---|---|
//! | `game.time_tick` | `game_dt`, `real_dt`, `scale`, full calendar snapshot |
//! | `game.time_scale_changed` | `old_scale`, `new_scale`, multipliers |
//! | `game.time_skipped` | `skip_seconds`, `skip_reason`, calendar snapshot |
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use mtt_game::gameplay::game_time_system::game_time_system::GameTimeSystem;
//! use mtt_game::gameplay::game_time_system::game_time_scale::TimeScale;
//! use std::sync::Arc;
//!
//! let mut sys = GameTimeSystem::new();
//!
//! // Wire to the event bus (optional — defaults to no-op):
//! // sys.set_event_sink(Arc::new(move |topic, payload| {
//! //     bus.emit(topic, payload, "game_time", false).ok();
//! // }));
//!
//! // Set the speed (can be called any time):
//! sys.set_scale(TimeScale::X10);
//!
//! // Call once per frame from the game loop:
//! sys.tick(0.016); // ~60 FPS frame time
//!
//! // Skip ahead in game time:
//! sys.skip_to_hour(7); // Fast-forward to 07:00
//! ```
//!
//! Per `systems_rules.md`: no sub-folders below this directory; every file
//! is prefixed with `game_time_`.
//!
//! Currently houses:
//! - [`game_time_scale`]  — [`TimeScale`] enum (1× – 25×)
//! - [`game_time_calendar`] — [`GameDateTime`] (year/month/day/hour/…)
//! - [`game_time_clock`]  — [`GameTimeClock`] (arithmetic + skip logic)
//! - [`game_time_system`] — [`GameTimeSystem`] (public API + bus events)

pub mod game_time_calendar;
pub mod game_time_clock;
pub mod game_time_scale;
pub mod game_time_system;

// Convenient re-exports so callers can use the two most common types without
// drilling into sub-modules.
pub use game_time_scale::TimeScale;
pub use game_time_system::GameTimeSystem;
