//! MTT vehicle system module root (`game/systems/gameplay/vehicle_system/`).
//!
//! Rust port of `game/core/systems/vehicles/` (see
//! `game/core/systems/vehicles/vehicle_system.md`). Per `systems_rules.md`
//! there are no sub-folders below this directory, and every file in here is
//! prefixed with `vehicle_` so its purpose is obvious.
//!
//! Reads the same `data/vehicles/` + `data/vehicle_parts/` XML as the Python
//! system — no `data/` changes needed:
//!
//! ```rust,no_run
//! use mtt_game::gameplay::vehicle_system::vehicle_system::VehicleSystem;
//!
//! let mut sim = VehicleSystem::new(); // auto-discovers data/ dirs
//! let v = sim.spawn("sim_sedan", None, 0.0).expect("spawn sim_sedan");
//! let iid = v["instance_id"].as_str().unwrap().to_string();
//! sim.start_engine(&iid).expect("crank");
//! sim.set_input(&iid, Some(1.0), None, None).expect("throttle");
//! let rep = sim.tick(1.0).expect("tick");
//! assert_eq!(rep.moved, 1);
//! ```
//!
//! Currently houses:
//! - [`vehicle_system`] — core lifecycle (spawn/tick/damage/save)
//! - [`vehicle`] — runtime instance entity
//! - [`vehicle_defs`] — `data/vehicles/` loader (extends, part refs, fitment)
//! - [`vehicle_parts`] — `data/vehicle_parts/` catalog registry
//! - [`vehicle_engine_sim`] — formula-based combustion model
//! - [`vehicle_engine`] — simulator-derived ratings + fuel burn
//! - [`vehicle_turbo`] — boost scaling + fuel penalty
//! - [`vehicle_transmission`] — gearbox spec + gear estimate
//! - [`vehicle_physics`] — v1 arcade kinematics
//! - [`vehicle_arcade`] — top-down `<arcade>` tuning + art fallback bridge
//!   into the Bevy freeroam driving model (`game/src/drive.rs`)
//! - [`vehicle_fuel`] — tank math
//! - [`vehicle_damage`] — weighted condition
//! - [`vehicle_controller`] — input clamping + steering
//! - [`vehicle_brakes`] / [`vehicle_steering`] / [`vehicle_suspension`] /
//!   [`vehicle_drivetrain`] / [`vehicle_differential`] / [`vehicle_wheels`] /
//!   [`vehicle_tires`] / [`vehicle_electrical`] — v1 spec holders
//! - [`vehicle_spec`] — shared spec-block primitives
//! - [`vehicle_validate`] — strict authoring-time validator
//!
//! ## Not ported (nothing to hook into yet)
//!
//! - `vehicle_shop.py` (shop/ownership/economy live outside the sim's v1
//!   scope in Python too — the docstring calls it standalone-first).
//! - `vehicle.*` dashboard commands (no command registry in `mtt_game` yet —
//!   call the [`vehicle_system::VehicleSystem`] methods directly).
//! - Cargo-mass coupling: Python reaches into `game.core.systems.cargo`
//!   mid-tick; here [`vehicle_system::VehicleSystem::set_cargo_weight`]
//!   supplies the lookup (defaults to unladen).

pub mod vehicle_arcade;
pub mod vehicle_brakes;
pub mod vehicle_controller;
pub mod vehicle_damage;
pub mod vehicle_defs;
pub mod vehicle_differential;
pub mod vehicle_drivetrain;
pub mod vehicle_electrical;
pub mod vehicle_engine;
pub mod vehicle_engine_sim;
pub mod vehicle_fuel;
pub mod vehicle_parts;
pub mod vehicle_physics;
pub mod vehicle_spec;
pub mod vehicle_steering;
pub mod vehicle_suspension;
pub mod vehicle_system;
pub mod vehicle_tires;
pub mod vehicle_transmission;
pub mod vehicle_turbo;
pub mod vehicle_validate;
pub mod vehicle_wheels;
pub mod vehicle;
