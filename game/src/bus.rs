//! Central event-bus Bevy glue (`game/src/bus.rs`).
//!
//! The bus itself ([`EventBus`]) is pure logic under `game/systems/engine/`
//! with no Bevy dependency. This module makes ONE shared instance available
//! to every Bevy system as a [`Resource`](bevy::prelude::Resource), drains
//! the deferred queue once per frame, and hands gameplay sims their
//! `EventSink` closures — the rats-nest wiring in three lines:
//!
//! ```rust,ignore
//! // ignore: doctests linking Bevy/`mtt_game` can't build here (staticlib
//! // rustdoc quirk, pre-existing). Covered by the unit tests below.
//! use std::sync::Arc;
//! use bevy::prelude::*;
//! use mtt_game::engine::engine_event_bus::EventBus;
//! use mtt_game::bus::{BusResource, bus_sink_for};
//!
//! fn wire_time(bus: Res<BusResource>) {
//!     // let mut time = GameTimeSystem::new();
//!     // time.set_event_sink(bus_sink_for(&bus.0, "game_time"));
//! }
//! ```
//!
//! ## Gameplay-loop rules for new systems
//!
//! - Emit with `bus.emit(..)` for immediate delivery, `bus.post(..)` for
//!   end-of-tick delivery (drained automatically — see [`drain_bus_queue`]).
//! - Hot per-frame topics MUST set [`EventBus::set_rate_limit`] (a 60fps
//!   `game.tick` wraps the 256-entry history in ~4s otherwise).
//! - Bridges stay narrow (`player.**`, never `**`) so one chatty system
//!   can't drown the rest.
//! - Payloads follow `data/bus_events.xml`: new fields are optional-only,
//!   listeners ignore unknown fields. See [`check_compatibility`](crate::engine::engine_event_bus::check_compatibility).

use std::sync::Arc;

use bevy::prelude::*;

use crate::engine::engine_event_bus::{BusSink, EventBus};

/// Shared central event bus, available to every Bevy system.
///
/// Holds an [`Arc`] so gameplay sims (which live outside Bevy's ECS) can
/// keep a handle too: clone `bus.0` at startup and hand each sim
/// [`bus_sink_for`] / [`EventBus::event_sink`].
#[derive(Resource, Clone, Debug)]
pub struct BusResource(pub Arc<EventBus>);

impl Default for BusResource {
    fn default() -> Self {
        Self(Arc::new(EventBus::new()))
    }
}

/// Build an `EventSink`-shaped closure (`Arc<dyn Fn(&str, Value)>`) that
/// emits into the shared bus under `source`.
///
/// Every gameplay system takes this exact shape and defaults it to a no-op,
/// so one call wires a whole sim into the rats nest with zero imports
/// between systems:
///
/// ```rust,ignore
/// // ignore: same Bevy-staticlib rustdoc quirk as the module example;
/// // covered by `sink_helper_emits_under_source` below.
/// # use std::sync::Arc;
/// # use bevy::prelude::*;
/// # use mtt_game::bus::{BusResource, bus_sink_for};
/// # fn wire(bus: Res<BusResource>) {
/// // time.set_event_sink(bus_sink_for(&bus.0, "game_time"));
/// // bank.set_event_sink(bus_sink_for(&bus.0, "bank_wallet"));
/// // radio.set_events(bus_sink_for(&bus.0, "radio"));
/// # }
/// ```
///
/// Delivery failures (bad topic, tripped rate limit) warn inside the bus
/// and are swallowed here — a listener must never break game logic.
pub fn bus_sink_for(
    bus: &Arc<EventBus>,
    source: &str,
) -> BusSink {
    bus.event_sink(source)
}

/// Drain deferred (`post`) events once per frame.
///
/// Runs in [`Last`] so a whole frame's posts deliver together, in FIFO
/// order. Posts made *during* the drain wait for the next frame (same
/// guarantee as the core bus).
pub fn drain_bus_queue(bus: Res<BusResource>) {
    bus.0.drain(None);
}

/// Adds the shared [`BusResource`] and the per-frame [`drain_bus_queue`].
///
/// Insert once in [`crate::run`]; gameplay systems then take
/// `Res<BusResource>` (to subscribe/emit) or get an [`bus_sink_for`]
/// closure at startup (for the plain-Rust sims behind `EventSink`).
pub struct EventBusPlugin;

impl Plugin for EventBusPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BusResource>()
            .add_systems(Last, drain_bus_queue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_registers_shared_bus_and_drain() {
        let mut app = App::new();
        app.add_plugins(EventBusPlugin);
        // Resource exists exactly once.
        assert!(app.world().contains_resource::<BusResource>());
        // Deferred posts flow on drain (the per-frame path).
        let bus = app.world().resource::<BusResource>().0.clone();
        bus.post("bus.selftest", serde_json::json!({"n": 1}), "bus", false)
            .unwrap();
        assert_eq!(bus.queue_size(), 1);
        app.update();
        assert_eq!(bus.queue_size(), 0);
    }

    #[test]
    fn sink_helper_emits_under_source() {
        let bus = Arc::new(EventBus::new());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "bus.sinktest",
            move |e| seen_c.lock().unwrap().push(e.source.clone()),
            0,
            false,
        )
        .unwrap();
        let sink = bus_sink_for(&bus, "my_system");
        sink("bus.sinktest", serde_json::json!({}));
        assert_eq!(*seen.lock().unwrap(), vec!["my_system".to_string()]);
    }
}
