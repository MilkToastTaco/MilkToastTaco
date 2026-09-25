//! Engine system module root (`game_new/systems/engine/`).
//!
//! Per `systems_rules.md`: no sub-folders below this directory, and every
//! file in here is prefixed with `engine_` so its purpose is obvious.
//!
//! Currently houses:
//! - [`engine_event_bus`] — port of the Python central command bus
//!   (`game/core/bus.py`): decoupled pub/sub with `*` / `**` wildcards,
//!   priorities, deferred queue, sticky events, history + replay, and
//!   warn-only XML validation against `data/bus_events.xml`.

pub mod engine_event_bus;

// Re-export the bus at `engine::` level for convenient access.
pub use engine_event_bus::*;
