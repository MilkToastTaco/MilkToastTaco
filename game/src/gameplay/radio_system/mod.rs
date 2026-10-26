//! MTT radio system module root (`game/src/gameplay/radio_system/`).
//!
//! Rust port of `archive/game_old/core/systems/radio.py` (see
//! `docs/radio_rust.md`). Per `systems_rules.md` there are no sub-folders
//! below this directory, and every file in here is prefixed with `radio_`
//! so its purpose is obvious.
//!
//! Reads the same `data/radio.xml` as the Python system — no `data/`
//! changes needed:
//!
//! ```rust,no_run
//! use mtt_game::gameplay::radio_system::radio_system::{RadioSystem, RadioConfig};
//!
//! let mut sys = RadioSystem::new(); // auto-discovers data/radio.xml
//! sys.create_radio(RadioConfig {
//!     radio_id: Some("truck".to_string()),
//!     band: "cb".to_string(),
//!     channel: Some(19),
//!     ..Default::default()
//! }).expect("create truck");
//! sys.create_radio(RadioConfig {
//!     radio_id: Some("handheld".to_string()),
//!     band: "cb".to_string(),
//!     channel: Some(19),
//!     pos: [10.0, 0.0, 0.0],
//!     ..Default::default()
//! }).expect("create handheld");
//! sys.talk("truck", "breaker breaker milk toast").expect("talk");
//! let rep = sys.tick(2.0); // ~2.5 words/sec — call from the game loop
//! let heard = sys.listen("handheld", true).expect("listen");
//! assert!(heard["text"].as_str().unwrap().starts_with("breaker"));
//! ```
//!
//! Currently houses:
//! - [`radio_system`] — core lifecycle (create/tune/talk/tick/save)
//! - [`radio_device`] — runtime entities (devices, transmissions, env)
//! - [`radio_defs`] — `data/radio.xml` loader (bands, channels, defaults)
//! - [`radio_validate`] — strict authoring-time validator
//!
//! ## Not ported (nothing to hook into yet)
//!
//! - `radio.*` dashboard commands (no command registry in `mtt_game` yet —
//!   call the [`radio_system::RadioSystem`] methods directly).
//! - `RadioTickSystem` ECS shim (no Rust ECS in `mtt_game` yet — call
//!   [`radio_system::RadioSystem::tick`] from the game loop).
//! - Repeater rebroadcast (`kind: repeater` is stored, not acted on).

pub mod radio_defs;
pub mod radio_device;
pub mod radio_system;
pub mod radio_validate;
