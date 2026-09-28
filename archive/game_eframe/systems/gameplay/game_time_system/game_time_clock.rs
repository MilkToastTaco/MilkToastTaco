//! Internal tick driver for the MTT game time system
//! (`game/systems/gameplay/game_time_system/game_time_clock.rs`).
//!
//! [`GameTimeClock`] converts real `dt` (seconds) → game `dt` (seconds) by
//! applying the active [`TimeScale`] multiplier. It also:
//!
//! - Accumulates total real and game seconds for the session.
//! - Exposes instant skipping: [`GameTimeClock::skip_by`] advances the
//!   calendar by an arbitrary number of in-game seconds with zero real-time
//!   cost, yielding a [`TickResult`] with `was_skip = true` so the caller
//!   can emit a `game.time_skipped` bus event.
//! - Caps the maximum real `dt` per tick (default 0.1 s / 10 Hz min).
//!   This prevents physics explosions when the frame-rate stalls or the
//!   game is paused/backgrounded for a long time.
//!
//! ## Why this is separate from [`GameTimeSystem`]
//!
//! The clock is pure arithmetic — no bus, no save I/O. Separating it makes
//! the maths easy to unit-test in isolation.

use serde::{Deserialize, Serialize};

use super::game_time_calendar::GameDateTime;
use super::game_time_scale::TimeScale;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Maximum real-time dt passed to a single tick (seconds).
///
/// Ticks larger than this are clamped before the scale is applied.
/// Prevents an unlucky 5-second stall from advancing the calendar by
/// 5 * 25 = 125 in-game seconds in one step.
pub const MAX_REAL_DT: f64 = 0.1;

// ---------------------------------------------------------------------------
// TickResult
// ---------------------------------------------------------------------------

/// Return value from [`GameTimeClock::tick`] and [`GameTimeClock::skip_by`].
///
/// The caller (typically [`super::game_time_system::GameTimeSystem`]) uses
/// this to decide which bus events to emit and what payload to attach.
#[derive(Debug, Clone)]
pub struct TickResult {
    /// Game-time seconds that elapsed this tick (after scale and cap applied).
    /// For skips this equals the full skip amount.
    pub game_dt: f64,
    /// Real-time seconds consumed (capped). Zero for skips.
    pub real_dt: f64,
    /// True when this result came from a [`GameTimeClock::skip_by`] call
    /// rather than a normal frame tick.
    pub was_skip: bool,
    /// Snapshot of the clock's datetime *after* this tick was applied.
    /// Cheap clone — the caller may store or log it without re-locking.
    pub datetime_after: GameDateTime,
    /// Total in-game seconds elapsed in the current session (running sum).
    pub total_game_seconds: f64,
}

// ---------------------------------------------------------------------------
// GameTimeClock
// ---------------------------------------------------------------------------

/// Internal tick driver and accumulator.
///
/// Create one per game session; serialize via [`GameTimeClock::to_save_state`]
/// / [`GameTimeClock::from_save_state`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameTimeClock {
    /// Active time scale multiplier.
    scale: TimeScale,
    /// In-game calendar (advances each tick/skip).
    calendar: GameDateTime,
    /// Total in-game seconds accumulated this session.
    total_game_seconds: f64,
    /// Total real seconds accumulated this session (skips excluded).
    total_real_seconds: f64,
    /// Maximum real dt to accept per tick (configurable at build time).
    max_real_dt: f64,
}

impl GameTimeClock {
    /// Create a new clock at the in-game epoch with [`TimeScale::DEFAULT`].
    pub fn new() -> Self {
        GameTimeClock {
            scale: TimeScale::DEFAULT,
            calendar: GameDateTime::default(),
            total_game_seconds: 0.0,
            total_real_seconds: 0.0,
            max_real_dt: MAX_REAL_DT,
        }
    }

    /// Create a clock with a custom max-dt cap (useful in tests / headless sims).
    pub fn with_max_dt(max_real_dt: f64) -> Self {
        let mut c = Self::new();
        c.max_real_dt = max_real_dt.max(1e-6); // Prevent zero/negative caps.
        c
    }

    // ------------------------------------------------------------------
    // Accessors (read-only)
    // ------------------------------------------------------------------

    /// The currently active [`TimeScale`].
    pub fn scale(&self) -> TimeScale {
        self.scale
    }

    /// Snapshot of the current in-game datetime.
    pub fn datetime(&self) -> &GameDateTime {
        &self.calendar
    }

    /// Total in-game seconds since the clock was created (or last restored).
    pub fn total_game_seconds(&self) -> f64 {
        self.total_game_seconds
    }

    /// Total real (wall-clock) seconds since the clock was created.
    /// Skipped time does not count here — this is "how long the game has
    /// actually been running".
    pub fn total_real_seconds(&self) -> f64 {
        self.total_real_seconds
    }

    // ------------------------------------------------------------------
    // Scale changes
    // ------------------------------------------------------------------

    /// Set a new time scale. Returns the previous scale (so the caller can
    /// emit a `game.time_scale_changed` bus event with old + new values).
    ///
    /// The change takes effect on the *next* call to [`GameTimeClock::tick`].
    pub fn set_scale(&mut self, new_scale: TimeScale) -> TimeScale {
        let old = self.scale;
        self.scale = new_scale;
        old
    }

    // ------------------------------------------------------------------
    // Normal tick
    // ------------------------------------------------------------------

    /// Advance the clock by one real-time frame.
    ///
    /// `real_dt` is the elapsed real seconds since the last tick (e.g.
    /// the egui frame time). The value is clamped to [`MAX_REAL_DT`] before
    /// the scale is applied so stalled frames don't produce huge jumps.
    ///
    /// Returns a [`TickResult`] describing what happened. The caller should
    /// emit `game.time_tick` on the bus if `game_dt > 0`.
    pub fn tick(&mut self, real_dt: f64) -> TickResult {
        // Clamp to prevent physics explosions from long stalls.
        let capped_dt = real_dt.clamp(0.0, self.max_real_dt);
        let game_dt = capped_dt * self.scale.multiplier();

        self.calendar.advance(game_dt);
        self.total_game_seconds += game_dt;
        self.total_real_seconds += capped_dt;

        TickResult {
            game_dt,
            real_dt: capped_dt,
            was_skip: false,
            datetime_after: self.calendar.clone(),
            total_game_seconds: self.total_game_seconds,
        }
    }

    // ------------------------------------------------------------------
    // Time skipping
    // ------------------------------------------------------------------

    /// Instantly advance in-game time by `skip_seconds` game-time seconds.
    ///
    /// Real time is *not* advanced — skips are zero-cost and intended for
    /// things like fast-forwarding to morning, skipping overnight, etc.
    /// Returns a [`TickResult`] with `was_skip = true`.
    ///
    /// Returns an error string if `skip_seconds <= 0`.
    pub fn skip_by(&mut self, skip_seconds: f64) -> Result<TickResult, String> {
        if skip_seconds <= 0.0 {
            return Err(format!(
                "skip_by: skip_seconds must be positive, got {skip_seconds}"
            ));
        }

        self.calendar.advance(skip_seconds);
        self.total_game_seconds += skip_seconds;
        // total_real_seconds intentionally NOT advanced for skips.

        Ok(TickResult {
            game_dt: skip_seconds,
            real_dt: 0.0,
            was_skip: true,
            datetime_after: self.calendar.clone(),
            total_game_seconds: self.total_game_seconds,
        })
    }

    /// Skip forward so the in-game clock reads exactly `target_hour:00:00`
    /// on the *same day or next day* (whichever comes first).
    ///
    /// - If `target_hour` is in the future today, skips to it today.
    /// - If we're already past `target_hour` today, skips to it tomorrow.
    /// - Does *not* clear minutes/seconds; wraps at midnight if needed.
    ///
    /// `target_hour` is clamped to `[0, 23]`.
    ///
    /// Returns the skip result (same as [`skip_by`]).
    pub fn skip_to_hour(&mut self, target_hour: u32) -> TickResult {
        let target_hour = target_hour.clamp(0, 23);
        let current_hour = self.calendar.hour;
        let current_minute = self.calendar.minute;
        let current_second = self.calendar.second;
        let current_frac = self.calendar.second_frac;

        // Seconds elapsed in today after midnight.
        let today_secs = (current_hour as f64) * 3600.0
            + (current_minute as f64) * 60.0
            + current_second as f64
            + current_frac;

        // Seconds from midnight to target hour on the same day.
        let target_secs_today = (target_hour as f64) * 3600.0;

        let skip_secs = if target_secs_today > today_secs {
            // Target is later today.
            target_secs_today - today_secs
        } else {
            // Target has already passed today — skip to tomorrow.
            86400.0 - today_secs + target_secs_today
        };

        // skip_secs is always > 0 here because either branch is strictly positive
        // (if equal, the second branch gives exactly 86400 which is also fine).
        self.skip_by(skip_secs)
            .expect("skip_to_hour: computed skip_secs should always be positive")
    }

    // ------------------------------------------------------------------
    // Save / load
    // ------------------------------------------------------------------

    /// Serialise to a JSON object for the save system.
    pub fn to_save_state(&self) -> serde_json::Value {
        serde_json::json!({
            "scale":               self.scale.label(),
            "calendar":            self.calendar.to_save_state(),
            "total_game_seconds":  self.total_game_seconds,
            "total_real_seconds":  self.total_real_seconds,
        })
    }

    /// Restore from a save state JSON object.
    ///
    /// Lenient: unknown/missing fields fall back to defaults so old saves
    /// (pre-game-time-system) still load cleanly.
    pub fn from_save_state(v: &serde_json::Value) -> Self {
        let scale = v["scale"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(TimeScale::DEFAULT);

        let calendar = GameDateTime::from_save_state(&v["calendar"]);
        let total_game_seconds = v["total_game_seconds"].as_f64().unwrap_or(0.0);
        let total_real_seconds = v["total_real_seconds"].as_f64().unwrap_or(0.0);

        GameTimeClock {
            scale,
            calendar,
            total_game_seconds,
            total_real_seconds,
            max_real_dt: MAX_REAL_DT,
        }
    }
}

impl Default for GameTimeClock {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn clock() -> GameTimeClock {
        // Use a large cap so test ticks aren't clamped.
        GameTimeClock::with_max_dt(f64::MAX)
    }

    #[test]
    fn tick_1x_advances_calendar_one_second() {
        let mut c = clock();
        c.set_scale(TimeScale::X1);
        let r = c.tick(1.0);
        assert!((r.game_dt - 1.0).abs() < 1e-9);
        assert_eq!(r.datetime_after.second, 1);
        assert!(!r.was_skip);
    }

    #[test]
    fn tick_10x_advances_calendar_ten_seconds() {
        let mut c = clock();
        c.set_scale(TimeScale::X10);
        let r = c.tick(1.0);
        assert!((r.game_dt - 10.0).abs() < 1e-9);
        assert_eq!(r.datetime_after.second, 10);
    }

    #[test]
    fn tick_25x_one_real_hour_equals_25_game_hours() {
        let mut c = clock();
        c.set_scale(TimeScale::X25);
        // Advance one real hour in 60 one-minute steps.
        let step = 60.0; // 1 real minute
        for _ in 0..60 {
            c.tick(step);
        }
        // 60 real minutes × 25 = 1500 in-game minutes = 90 000 in-game seconds.
        // Check total_game_seconds rather than calendar fields because the
        // calendar wraps at 24 h (25 game hours mod 24 = 1 game hour on clock).
        let expected = 60.0 * 60.0 * 25.0; // 90 000.0
        let actual = c.total_game_seconds();
        // Allow up to 1 second of float drift across 60 accumulations.
        assert!(
            (actual - expected).abs() < 1.0,
            "expected ~{expected} game seconds, got {actual}"
        );
    }

    #[test]
    fn max_dt_clamp_limits_jump() {
        // With a small max_real_dt cap, a large tick should be clamped.
        let mut c = GameTimeClock::with_max_dt(0.05);
        c.set_scale(TimeScale::X1);
        let r = c.tick(10.0); // Would be 10 s; capped at 0.05 s.
        assert!((r.real_dt - 0.05).abs() < 1e-9);
        assert!((r.game_dt - 0.05).abs() < 1e-9);
    }

    #[test]
    fn set_scale_returns_old_scale() {
        let mut c = clock();
        let old = c.set_scale(TimeScale::X10);
        assert_eq!(old, TimeScale::X1); // Default was X1.
        assert_eq!(c.scale(), TimeScale::X10);
    }

    #[test]
    fn skip_by_advances_calendar_instantly() {
        let mut c = clock();
        let r = c.skip_by(3600.0).unwrap(); // Skip 1 in-game hour.
        assert_eq!(r.datetime_after.hour, 1);
        assert!(r.was_skip);
        assert_eq!(r.real_dt, 0.0);
    }

    #[test]
    fn skip_by_zero_returns_error() {
        let mut c = clock();
        assert!(c.skip_by(0.0).is_err());
        assert!(c.skip_by(-1.0).is_err());
    }

    #[test]
    fn skip_to_hour_same_day() {
        let mut c = clock();
        // Epoch is midnight; skip to 06:00 same day.
        let r = c.skip_to_hour(6);
        assert_eq!(r.datetime_after.hour, 6);
        assert_eq!(r.datetime_after.day, 1);
        assert!(r.was_skip);
    }

    #[test]
    fn skip_to_hour_wraps_to_next_day() {
        let mut c = clock();
        c.skip_by(3600.0 * 12.0).unwrap(); // Now at 12:00:00.
        let r = c.skip_to_hour(6); // 06:00 already passed today → next day.
        assert_eq!(r.datetime_after.hour, 6);
        assert_eq!(r.datetime_after.day, 2);
    }

    #[test]
    fn total_game_seconds_accumulate() {
        let mut c = clock();
        c.set_scale(TimeScale::X5);
        c.tick(10.0); // 10 real * 5 = 50 game seconds.
        c.skip_by(100.0).unwrap();
        assert!((c.total_game_seconds() - 150.0).abs() < 1e-9);
    }

    #[test]
    fn total_real_seconds_excludes_skips() {
        let mut c = clock();
        c.tick(5.0);
        c.skip_by(1000.0).unwrap(); // Should NOT add to real seconds.
        assert!((c.total_real_seconds() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn save_round_trip() {
        let mut c = clock();
        c.set_scale(TimeScale::X7);
        c.tick(3600.0);
        c.skip_by(7200.0).unwrap();
        let state = c.to_save_state();
        let back = GameTimeClock::from_save_state(&state);
        assert_eq!(back.scale(), TimeScale::X7);
        assert!((back.total_game_seconds() - c.total_game_seconds()).abs() < 1e-6);
        assert_eq!(back.datetime().hour, c.datetime().hour);
    }

    #[test]
    fn from_save_state_lenient_empty() {
        let back = GameTimeClock::from_save_state(&serde_json::json!({}));
        assert_eq!(back.scale(), TimeScale::X1);
        assert_eq!(back.total_game_seconds(), 0.0);
    }
}
