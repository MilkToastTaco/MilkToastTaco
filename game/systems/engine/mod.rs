//! Engine system module root (`game/systems/engine/`).
//!
//! Per `systems_rules.md`: no sub-folders below this directory, and every
//! file in here is prefixed with `engine_` so its purpose is obvious.
//!
//! Currently houses:
//! - [`engine_event_bus`] — port of the Python central command bus
//!   (`game/core/bus.py`): decoupled pub/sub with `*` / `**` wildcards,
//!   priorities, deferred queue, sticky events, history + replay, and
//!   warn-only XML validation against `data/bus_events.xml`.
//! - [`engine_save_codec`] — JSON-like value <-> XML codec for save files
//!   (port of `xml_codec.py`: `type=`-attributed `<system>`/`<entry>`/`<item>`
//!   rows, XML escaping, graceful decode errors).
//! - [`engine_save_registry`] — save provider registry (port of
//!   `save_registry.py`): systems register save/load pairs under a unique
//!   key with mode filtering (`career`/`multiplayer`/`military`/`all`),
//!   legacy aliases, and per-provider warn-and-continue grace.
//! - [`engine_save_manager`] — central save manager (port of
//!   `save_manager.py`): one save per profile
//!   (`saves/profile_<id>/save.xml`, shared with the launcher), atomic
//!   tmp+rename writes, stale-tmp cleanup, version-tolerant loads,
//!   legacy-slot migration, and best-effort `save.game_saved` /
//!   `save.game_loaded` / `save.auto_save` bus hooks.

pub mod engine_event_bus;
pub mod engine_save_codec;
pub mod engine_save_manager;
pub mod engine_save_registry;

// Re-export the bus at `engine::` level for convenient access.
pub use engine_event_bus::*;
