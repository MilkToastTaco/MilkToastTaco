//! MTT game time system — public API and bus wiring
//! (`game/src/gameplay/game_time_system/game_time_system.rs`).
//!
//! [`GameTimeSystem`] is the single entry point that game-loop code calls
//! every frame. It delegates all arithmetic to [`GameTimeClock`] and emits
//! structured bus events through an injectable [`EventSink`] so downstream
//! systems (weather, NPC schedules, jobs, spawning, etc.) can react to
//! time changes without importing this module.
//!
//! ## Bus events emitted
//!
//! | Topic | When |
//! |---|---|
//! | `game.time_tick` | Every tick where `game_dt > 0` |
//! | `game.time_scale_changed` | When the active scale changes |
//! | `game.time_skipped` | After any time-skip operation |
//!
//! See `data/bus_events.xml` for the full payload shapes.
//!
//! ## Save / load
//!
//! [`GameTimeSystem::save_state`] / [`GameTimeSystem::load_state`] pair with
//! `engine_save_registry` so the save manager can snapshot/restore the clock
//! automatically. No direct dependency on the save manager is needed here.
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use mtt_game::gameplay::game_time_system::game_time_system::GameTimeSystem;
//! use mtt_game::gameplay::game_time_system::game_time_scale::TimeScale;
//!
//! let mut sys = GameTimeSystem::new();
//! // Wire up a bus sink so bus events flow out:
//! // sys.set_event_sink(Arc::new(|topic, payload| { bus.emit(topic, payload, "game_time", false); }));
//!
//! // Normal game loop usage:
//! sys.tick(0.016); // ~60 FPS frame
//!
//! // Speed up time:
//! sys.set_scale(TimeScale::X10);
//!
//! // Skip to 07:00 next morning:
//! sys.skip_to_hour(7);
//! ```

use std::sync::Arc;

use serde_json::json;

use super::game_time_calendar::GameDateTime;
use super::game_time_clock::GameTimeClock;
use super::game_time_scale::TimeScale;

// ---------------------------------------------------------------------------
// Public type aliases
// ---------------------------------------------------------------------------

/// Event sink: receives `(topic, payload)`.
///
/// Wire this to the central [`crate::engine::engine_event_bus::EventBus`]:
/// ```ignore
/// let bus = Arc::new(EventBus::new());
/// let bus_clone = Arc::clone(&bus);
/// sys.set_event_sink(Arc::new(move |topic, payload| {
///     let _ = bus_clone.emit(topic, payload, "game_time", false);
/// }));
/// ```
/// Defaults to a no-op sink so the system works safely before a bus is
/// available (mirrors the pattern used in `RadioSystem`).
pub type EventSink = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

// ---------------------------------------------------------------------------
// GameTimeSystem
// ---------------------------------------------------------------------------

/// Central game time system. Owns the [`GameTimeClock`], drives ticks, and
/// emits bus events through a configurable sink.
pub struct GameTimeSystem {
    /// The internal tick driver and calendar.
    clock: GameTimeClock,
    /// Where bus events are sent. Defaults to a no-op.
    events: EventSink,
}

impl Default for GameTimeSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl GameTimeSystem {
    /// Create a new system at the in-game epoch, scale `1x`, no-op event sink.
    pub fn new() -> Self {
        GameTimeSystem {
            clock: GameTimeClock::new(),
            events: Arc::new(|_, _| {}), // No-op: safe until bus is wired.
        }
    }

    /// Replace the event sink.
    ///
    /// Call this once during startup to wire in the real event bus. Any
    /// events emitted before this is called are silently dropped (safe).
    pub fn set_event_sink(&mut self, sink: EventSink) {
        self.events = sink;
    }

    // ------------------------------------------------------------------
    // Read-only accessors
    // ------------------------------------------------------------------

    /// Current in-game date and time snapshot.
    pub fn datetime(&self) -> &GameDateTime {
        self.clock.datetime()
    }

    /// Currently active time scale.
    pub fn scale(&self) -> TimeScale {
        self.clock.scale()
    }

    /// Total in-game seconds elapsed since the session started (or was loaded).
    pub fn total_game_seconds(&self) -> f64 {
        self.clock.total_game_seconds()
    }

    /// Total real-time seconds elapsed (skips excluded).
    pub fn total_real_seconds(&self) -> f64 {
        self.clock.total_real_seconds()
    }

    // ------------------------------------------------------------------
    // Frame tick
    // ------------------------------------------------------------------

    /// Advance the clock by one real-time frame and emit `game.time_tick`.
    ///
    /// Call this once per frame from the main game loop (or from a fixed
    /// update step if the loop is fixed-rate). `real_dt` is the elapsed
    /// real seconds since the last call.
    ///
    /// The event payload matches the `game.time_tick` definition in
    /// `data/bus_events.xml`.
    pub fn tick(&mut self, real_dt: f64) {
        // Snapshot before the tick so boundary flags compare correctly.
        let before = self.clock.datetime().clone();
        let result = self.clock.tick(real_dt);

        if result.game_dt > 0.0 {
            let after = &result.datetime_after;
            self.emit(
                "game.time_tick",
                json!({
                    // Core time fields consumed by all downstream systems.
                    "game_dt":            result.game_dt,
                    "real_dt":            result.real_dt,
                    "scale":              self.clock.scale().label(),
                    "scale_multiplier":   self.clock.scale().multiplier(),
                    "total_game_seconds": result.total_game_seconds,
                    // Full calendar snapshot — systems can consume what they need.
                    "year":       after.year,
                    "month":      after.month,
                    "day":        after.day,
                    "hour":       after.hour,
                    "minute":     after.minute,
                    "second":     after.second,
                    "second_frac":after.second_frac,
                    "total_days": after.total_days,
                    "day_name":   after.day_name(),
                    "month_name": after.month_name(),
                    // Boundary flags — lets time-driven systems (bank interest,
                    // fees, schedules) react without tracking watermarks from
                    // scratch. Always present; purely additive (backwards compat).
                    "prev_total_days": before.total_days,
                    "days_elapsed": after.total_days.saturating_sub(before.total_days),
                    "day_changed": (after.year, after.month, after.day)
                        != (before.year, before.month, before.day),
                    "month_changed": (after.year, after.month) != (before.year, before.month),
                    "year_changed": after.year != before.year,
                    // Human-readable display strings.
                    "display_long":  after.display_long(),
                    "display_short": after.display_date_short(),
                    "display_iso":   after.display_iso(),
                    "display_time":  after.display_time(),
                }),
            );
        }
    }

    // ------------------------------------------------------------------
    // Scale changes
    // ------------------------------------------------------------------

    /// Change the active time scale and emit `game.time_scale_changed`.
    ///
    /// If the new scale equals the current scale the event is still emitted
    /// (allows UI to confirm the set). Returns the previous scale.
    pub fn set_scale(&mut self, new_scale: TimeScale) -> TimeScale {
        let old_scale = self.clock.set_scale(new_scale);
        let dt_snapshot = self.clock.datetime().clone();

        self.emit(
            "game.time_scale_changed",
            json!({
                "old_scale":            old_scale.label(),
                "new_scale":            new_scale.label(),
                "old_multiplier":       old_scale.multiplier(),
                "new_multiplier":       new_scale.multiplier(),
                // Calendar snapshot at the moment of the change.
                "year":                 dt_snapshot.year,
                "month":                dt_snapshot.month,
                "day":                  dt_snapshot.day,
                "hour":                 dt_snapshot.hour,
                "minute":               dt_snapshot.minute,
                "second":               dt_snapshot.second,
                "total_game_seconds":   self.clock.total_game_seconds(),
                "display_iso":          dt_snapshot.display_iso(),
            }),
        );

        old_scale
    }

    // ------------------------------------------------------------------
    // Time skipping
    // ------------------------------------------------------------------

    /// Skip ahead by `seconds` in-game seconds and emit `game.time_skipped`.
    ///
    /// Returns an error string if `seconds <= 0`.
    pub fn skip_by(&mut self, seconds: f64) -> Result<(), String> {
        let before = self.clock.datetime().clone();
        let result = self.clock.skip_by(seconds)?;
        let after = &result.datetime_after;

        self.emit(
            "game.time_skipped",
            json!({
                "skip_seconds":       result.game_dt,
                "skip_reason":        "skip_by",
                "total_game_seconds": result.total_game_seconds,
                "year":               after.year,
                "month":              after.month,
                "day":                after.day,
                "hour":               after.hour,
                "minute":             after.minute,
                "second":             after.second,
                "total_days":         after.total_days,
                // Same boundary flags as game.time_tick (bank interest needs
                // them most on skips — a "sleep until morning" jump can cross
                // day/month/year lines in one event).
                "prev_total_days": before.total_days,
                "days_elapsed": after.total_days.saturating_sub(before.total_days),
                "day_changed": (after.year, after.month, after.day)
                    != (before.year, before.month, before.day),
                "month_changed": (after.year, after.month) != (before.year, before.month),
                "year_changed": after.year != before.year,
                "display_iso":        after.display_iso(),
                "display_long":       after.display_long(),
            }),
        );

        Ok(())
    }

    /// Skip forward so the in-game time reads exactly `target_hour:00:00`,
    /// today or tomorrow (whichever is sooner). Emits `game.time_skipped`.
    ///
    /// `target_hour` is clamped to `[0, 23]`.
    pub fn skip_to_hour(&mut self, target_hour: u32) {
        let before = self.clock.datetime().clone();
        let result = self.clock.skip_to_hour(target_hour);
        let after = &result.datetime_after;

        self.emit(
            "game.time_skipped",
            json!({
                "skip_seconds":       result.game_dt,
                "skip_reason":        format!("skip_to_hour_{:02}", target_hour),
                "target_hour":        target_hour,
                "total_game_seconds": result.total_game_seconds,
                "year":               after.year,
                "month":              after.month,
                "day":                after.day,
                "hour":               after.hour,
                "minute":             after.minute,
                "second":             after.second,
                "total_days":         after.total_days,
                "prev_total_days": before.total_days,
                "days_elapsed": after.total_days.saturating_sub(before.total_days),
                "day_changed": (after.year, after.month, after.day)
                    != (before.year, before.month, before.day),
                "month_changed": (after.year, after.month) != (before.year, before.month),
                "year_changed": after.year != before.year,
                "display_iso":        after.display_iso(),
                "display_long":       after.display_long(),
            }),
        );
    }

    // ------------------------------------------------------------------
    // Save / load (wires into engine_save_registry)
    // ------------------------------------------------------------------

    /// Snapshot current state for the save system.
    ///
    /// Store the result under the key `"game_time"` via
    /// `engine_save_registry::FnProvider`.
    pub fn save_state(&self) -> serde_json::Value {
        self.clock.to_save_state()
    }

    /// Restore state from a save file entry.
    ///
    /// Lenient: missing/old fields fall back to defaults — pre-game-time
    /// saves will load cleanly with the clock at the epoch.
    pub fn load_state(&mut self, state: &serde_json::Value) {
        self.clock = GameTimeClock::from_save_state(state);
    }

    // ------------------------------------------------------------------
    // Internal helpers
    // ------------------------------------------------------------------

    /// Emit a bus event through the configured sink.
    ///
    /// A panicking sink is caught and silently ignored — bus errors must
    /// never crash game logic (mirrors the Python warn-and-continue pattern).
    fn emit(&self, topic: &str, payload: serde_json::Value) {
        let sink = &self.events;
        // Catch any panic from the sink (e.g. a poisoned mutex inside the bus).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sink(topic, payload);
        }));
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Build a system wired to a capture buffer.
    fn sys_with_capture() -> (GameTimeSystem, Arc<Mutex<Vec<(String, serde_json::Value)>>>) {
        let captured: Arc<Mutex<Vec<(String, serde_json::Value)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let cap_clone = Arc::clone(&captured);
        let mut sys = GameTimeSystem::new();
        sys.set_event_sink(Arc::new(move |topic, payload| {
            cap_clone.lock().unwrap().push((topic.to_string(), payload));
        }));
        (sys, captured)
    }

    #[test]
    fn tick_emits_time_tick_event() {
        let (mut sys, cap) = sys_with_capture();
        sys.tick(1.0);
        let events = cap.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "game.time_tick");
        assert!(events[0].1["game_dt"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn tick_payload_has_full_calendar_fields() {
        let (mut sys, cap) = sys_with_capture();
        sys.tick(3601.0); // > 1 hour with large max_dt; need to use default cap
        let events = cap.lock().unwrap();
        let p = &events[0].1;
        // All these fields must be present.
        assert!(p["year"].is_number());
        assert!(p["month"].is_number());
        assert!(p["day"].is_number());
        assert!(p["hour"].is_number());
        assert!(p["day_name"].is_string());
        assert!(p["display_long"].is_string());
        assert!(p["display_iso"].is_string());
    }

    #[test]
    fn set_scale_emits_scale_changed_event() {
        let (mut sys, cap) = sys_with_capture();
        sys.set_scale(TimeScale::X10);
        let events = cap.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "game.time_scale_changed");
        assert_eq!(events[0].1["old_scale"].as_str().unwrap(), "1x");
        assert_eq!(events[0].1["new_scale"].as_str().unwrap(), "10x");
    }

    #[test]
    fn set_scale_returns_old_scale() {
        let (mut sys, _) = sys_with_capture();
        let old = sys.set_scale(TimeScale::X5);
        assert_eq!(old, TimeScale::X1);
    }

    #[test]
    fn skip_by_emits_time_skipped_event() {
        let (mut sys, cap) = sys_with_capture();
        sys.skip_by(3600.0).unwrap();
        let events = cap.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "game.time_skipped");
        assert_eq!(events[0].1["skip_reason"].as_str().unwrap(), "skip_by");
        assert!((events[0].1["skip_seconds"].as_f64().unwrap() - 3600.0).abs() < 1e-9);
    }

    #[test]
    fn skip_by_negative_returns_error_no_event() {
        let (mut sys, cap) = sys_with_capture();
        assert!(sys.skip_by(-1.0).is_err());
        assert!(cap.lock().unwrap().is_empty());
    }

    #[test]
    fn skip_to_hour_emits_time_skipped() {
        let (mut sys, cap) = sys_with_capture();
        sys.skip_to_hour(8);
        let events = cap.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "game.time_skipped");
        assert_eq!(sys.datetime().hour, 8);
    }

    #[test]
    fn no_event_when_game_dt_is_zero() {
        // With a very small real_dt and X1 scale, the capped dt might still be
        // > 0, but with dt=0.0 exactly nothing should be emitted.
        let (mut sys, cap) = sys_with_capture();
        sys.tick(0.0);
        assert!(cap.lock().unwrap().is_empty());
    }

    #[test]
    fn save_load_round_trip_preserves_state() {
        let (mut sys, _) = sys_with_capture();
        sys.set_scale(TimeScale::X15);
        sys.tick(1000.0);
        sys.skip_by(5000.0).unwrap();
        let state = sys.save_state();

        let (mut sys2, _) = sys_with_capture();
        sys2.load_state(&state);

        assert_eq!(sys2.scale(), TimeScale::X15);
        assert!((sys2.total_game_seconds() - sys.total_game_seconds()).abs() < 1e-6);
        assert_eq!(sys2.datetime().hour, sys.datetime().hour);
    }

    #[test]
    fn scale_affects_game_dt_not_real_dt() {
        let (mut sys, cap) = sys_with_capture();
        sys.set_scale(TimeScale::X25);
        // Clear the scale_changed event.
        cap.lock().unwrap().clear();

        // Tick with the default MAX_REAL_DT cap: real_dt will be clamped to 0.1.
        // game_dt = 0.1 * 25 = 2.5
        sys.tick(1.0);
        let events = cap.lock().unwrap();
        let p = &events[0].1;
        assert!((p["real_dt"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        assert!((p["game_dt"].as_f64().unwrap() - 2.5).abs() < 1e-6);
    }

    #[test]
    fn tick_payload_has_boundary_flags() {
        let (mut sys, cap) = sys_with_capture();
        sys.tick(1.0);
        let events = cap.lock().unwrap();
        let p = &events[0].1;
        // New (additive) fields — always present, backwards compatible.
        assert!(p["prev_total_days"].is_number());
        assert!(p["days_elapsed"].is_number());
        assert!(p["day_changed"].is_boolean());
        assert!(p["month_changed"].is_boolean());
        assert!(p["year_changed"].is_boolean());
    }

    #[test]
    fn skip_across_midnight_sets_day_changed() {
        let (mut sys, cap) = sys_with_capture();
        // Epoch is midnight; skip 1h eleven times via skip_by, then check
        // a skip that crosses midnight reports the boundary.
        sys.skip_by(3600.0 * 23.0).unwrap(); // 23:00 day 1
        cap.lock().unwrap().clear();
        sys.skip_by(3600.0 * 2.0).unwrap(); // 01:00 day 2
        let events = cap.lock().unwrap();
        let p = &events[0].1;
        assert!(p["day_changed"].as_bool().unwrap());
        assert_eq!(p["days_elapsed"].as_u64().unwrap(), 1);
        assert!(p["total_days"].is_number());
    }

    #[test]
    fn panicking_sink_does_not_crash_tick() {
        let mut sys = GameTimeSystem::new();
        // Install a sink that always panics.
        sys.set_event_sink(Arc::new(|_, _| panic!("deliberate test panic")));
        // tick() must not propagate the panic.
        sys.tick(1.0);
        // If we get here, the panic was caught. Datetime should still advance.
        assert!(sys.clock.total_game_seconds() > 0.0);
    }
}
