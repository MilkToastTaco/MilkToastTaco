//! In-game calendar for the MTT game time system
//! (`game/src/gameplay/game_time_system/game_time_calendar.rs`).
//!
//! [`GameDateTime`] tracks the in-game wall-clock date and time. It is
//! completely decoupled from the real-world clock — it advances only when
//! [`GameDateTime::advance`] is called with game-time seconds (i.e. after
//! the time scale has already been applied by the clock layer).
//!
//! ## Calendar model
//!
//! - 12 months, each with their real-world day counts (leap years handled).
//! - 24-hour clock; seconds accumulate as `f64` so sub-second precision is
//!   preserved for smooth interpolation even at 25×.
//! - In-game epoch: **Monday 1 January Year 1** (the game world has its own
//!   history — no mapping to any real-world calendar).
//! - Day-of-week derived from total days elapsed since epoch (0=Monday).
//!
//! ## Save format
//!
//! [`GameDateTime::to_save_state`] → plain JSON object, all integer fields
//! except `second_f` (float).  [`GameDateTime::from_save_state`] is lenient:
//! missing fields fall back to the epoch default so old saves still load.
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::game_time_system::game_time_calendar::GameDateTime;
//!
//! let mut dt = GameDateTime::default(); // Year 1, Jan 1, 00:00:00
//! dt.advance(3600.0 * 25.5);            // advance 25.5 in-game hours
//! assert_eq!(dt.hour, 1);
//! assert_eq!(dt.day, 2);
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Month helper
// ---------------------------------------------------------------------------

/// Days in each month for a given year (1-indexed: index 1 = January).
fn days_in_month(month: u32, year: i32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30, // Defensive fallback for invalid months.
    }
}

/// Returns true for leap years (divisible by 4, except centuries not div by 400).
fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

/// English month names, 1-indexed (index 0 is unused).
const MONTH_NAMES: [&str; 13] = [
    "", // 0 — unused
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// English day names starting Monday (in-game epoch is a Monday).
const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// Short month names (used in compact display).
const MONTH_SHORT: [&str; 13] = [
    "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// ---------------------------------------------------------------------------
// GameDateTime
// ---------------------------------------------------------------------------

/// In-game calendar date and time.
///
/// All fields are public for read access. Mutate only via [`GameDateTime::advance`]
/// or [`GameDateTime::from_save_state`] so the derived fields stay consistent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameDateTime {
    /// In-game year (starts at 1 — no year zero in the MTT calendar).
    pub year: i32,
    /// Month 1–12.
    pub month: u32,
    /// Day of month 1–31 (respects month lengths and leap years).
    pub day: u32,
    /// Hour 0–23.
    pub hour: u32,
    /// Minute 0–59.
    pub minute: u32,
    /// Integer second 0–59.
    pub second: u32,
    /// Sub-second remainder in `[0.0, 1.0)`. Combined with `second` gives
    /// a smooth time signal for systems that need it.
    pub second_frac: f64,

    /// Total in-game days elapsed since epoch (monotonically increasing).
    /// Derived from year/month/day on construction; kept in sync by `advance`.
    pub total_days: u64,
}

impl Default for GameDateTime {
    /// In-game epoch: Year 1, January 1, 00:00:00 (Monday).
    fn default() -> Self {
        GameDateTime {
            year: 1,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            second_frac: 0.0,
            total_days: 0,
        }
    }
}

impl GameDateTime {
    /// Construct from explicit date/time components.
    ///
    /// `total_days` is computed from the year/month/day values so callers
    /// don't need to supply it.
    pub fn new(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Self {
        let total_days = days_since_epoch(year, month, day);
        GameDateTime {
            year,
            month: month.clamp(1, 12),
            day: day.clamp(1, days_in_month(month.clamp(1, 12), year)),
            hour: hour.clamp(0, 23),
            minute: minute.clamp(0, 59),
            second: second.clamp(0, 59),
            second_frac: 0.0,
            total_days,
        }
    }

    // ------------------------------------------------------------------
    // Advance
    // ------------------------------------------------------------------

    /// Advance the calendar by `dt_seconds` **game-time** seconds.
    ///
    /// The caller is responsible for applying the time scale *before* calling
    /// this (i.e. pass `real_dt * scale.multiplier()` here).
    ///
    /// Handles carry correctly across seconds → minutes → hours → days →
    /// months → years, including month-length and leap-year boundaries.
    pub fn advance(&mut self, dt_seconds: f64) {
        if dt_seconds <= 0.0 {
            return;
        }

        // Accumulate into sub-second first, then spill into integer seconds.
        let total_secs = self.second_frac + dt_seconds;
        let extra_full_secs = total_secs.floor() as u64;
        self.second_frac = total_secs.fract();

        if extra_full_secs == 0 {
            return; // Nothing to carry — sub-second only.
        }

        // Carry seconds → minutes → hours → days, then normalize calendar.
        let new_second = self.second as u64 + extra_full_secs;
        let extra_minutes = new_second / 60;
        self.second = (new_second % 60) as u32;

        let new_minute = self.minute as u64 + extra_minutes;
        let extra_hours = new_minute / 60;
        self.minute = (new_minute % 60) as u32;

        let new_hour = self.hour as u64 + extra_hours;
        let extra_days = new_hour / 24;
        self.hour = (new_hour % 24) as u32;

        if extra_days > 0 {
            self.advance_days(extra_days);
        }
    }

    /// Skip ahead by a whole number of in-game days.
    fn advance_days(&mut self, mut days: u64) {
        self.total_days += days;
        while days > 0 {
            let month_days = days_in_month(self.month, self.year) as u64;
            let remaining_in_month = month_days - (self.day as u64 - 1);

            if days < remaining_in_month {
                self.day += days as u32;
                days = 0;
            } else {
                // Roll over to next month.
                days -= remaining_in_month;
                self.day = 1;
                self.month += 1;
                if self.month > 12 {
                    self.month = 1;
                    self.year += 1;
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Derived helpers
    // ------------------------------------------------------------------

    /// Total in-game seconds elapsed since the epoch.
    ///
    /// Accurate to sub-second via `second_frac`. Useful for comparing
    /// dates or computing durations without disassembling fields.
    pub fn total_seconds(&self) -> f64 {
        (self.total_days as f64) * 86400.0
            + (self.hour as f64) * 3600.0
            + (self.minute as f64) * 60.0
            + self.second as f64
            + self.second_frac
    }

    /// Day of the week (0 = Monday … 6 = Sunday) derived from `total_days`.
    pub fn day_of_week(&self) -> u32 {
        (self.total_days % 7) as u32
    }

    /// English name of the current day of the week.
    pub fn day_name(&self) -> &'static str {
        DAY_NAMES[self.day_of_week() as usize]
    }

    /// English name of the current month.
    pub fn month_name(&self) -> &'static str {
        MONTH_NAMES[self.month.clamp(1, 12) as usize]
    }

    /// Short month name (e.g. `"Jan"`).
    pub fn month_short(&self) -> &'static str {
        MONTH_SHORT[self.month.clamp(1, 12) as usize]
    }

    /// Is the current year a leap year?
    pub fn is_leap_year(&self) -> bool {
        is_leap_year(self.year)
    }

    // ------------------------------------------------------------------
    // Display helpers
    // ------------------------------------------------------------------

    /// Long human-readable string: `"Monday 1 January Year 1, 08:30:00"`.
    pub fn display_long(&self) -> String {
        format!(
            "{} {} {} Year {}, {:02}:{:02}:{:02}",
            self.day_name(),
            self.day,
            self.month_name(),
            self.year,
            self.hour,
            self.minute,
            self.second,
        )
    }

    /// Short date string: `"01 Jan Y1"`.
    pub fn display_date_short(&self) -> String {
        format!("{:02} {} Y{}", self.day, self.month_short(), self.year)
    }

    /// ISO-like datetime string: `"Y0001-01-01 08:30:00"`.
    pub fn display_iso(&self) -> String {
        format!(
            "Y{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second,
        )
    }

    /// Time-of-day only: `"08:30:00"`.
    pub fn display_time(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    // ------------------------------------------------------------------
    // Save / load
    // ------------------------------------------------------------------

    /// Serialise to a flat JSON object (compatible with the MTT save codec).
    pub fn to_save_state(&self) -> Value {
        json!({
            "year":        self.year,
            "month":       self.month,
            "day":         self.day,
            "hour":        self.hour,
            "minute":      self.minute,
            "second":      self.second,
            "second_frac": self.second_frac,
            "total_days":  self.total_days,
        })
    }

    /// Restore from a save state JSON object.
    ///
    /// Lenient: any missing field falls back to the epoch default so old
    /// saves continue to load. Out-of-range values are clamped rather than
    /// erroring (hand-edited saves should still produce a usable result).
    pub fn from_save_state(v: &Value) -> Self {
        let year = v["year"].as_i64().unwrap_or(1) as i32;
        let month = (v["month"].as_u64().unwrap_or(1) as u32).clamp(1, 12);
        let day = (v["day"].as_u64().unwrap_or(1) as u32).clamp(1, days_in_month(month, year));
        let hour = (v["hour"].as_u64().unwrap_or(0) as u32).clamp(0, 23);
        let minute = (v["minute"].as_u64().unwrap_or(0) as u32).clamp(0, 59);
        let second = (v["second"].as_u64().unwrap_or(0) as u32).clamp(0, 59);
        let second_frac = v["second_frac"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0);
        // Prefer the stored total_days; recompute as fallback for old saves.
        let total_days = v["total_days"]
            .as_u64()
            .unwrap_or_else(|| days_since_epoch(year, month, day));

        GameDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
            second_frac,
            total_days,
        }
    }
}

// ---------------------------------------------------------------------------
// Days-since-epoch helper
// ---------------------------------------------------------------------------

/// Compute the number of whole days elapsed from the epoch (Y1-Jan-1)
/// to the given date (inclusive of the start day means day 0 = Jan 1, Y1).
///
/// Used to seed `total_days` in `GameDateTime::new` and as a fallback
/// in `from_save_state` for pre-`total_days` saves.
fn days_since_epoch(year: i32, month: u32, day: u32) -> u64 {
    let mut days: i64 = 0;

    // Add full years from year 1 up to (but not including) the target year.
    for y in 1..year {
        days += if is_leap_year(y) { 366 } else { 365 };
    }

    // Add full months in the target year up to (but not including) target month.
    let month_clamped = month.clamp(1, 12);
    for m in 1..month_clamped {
        days += days_in_month(m, year) as i64;
    }

    // Add days within the target month (day 1 = total_days 0).
    days += (day.saturating_sub(1)) as i64;

    days.max(0) as u64
}

// ---------------------------------------------------------------------------
// Display (fmt::Display)
// ---------------------------------------------------------------------------

impl std::fmt::Display for GameDateTime {
    /// Defaults to the ISO-like format: `"Y0001-01-01 08:30:00"`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display_iso())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn epoch() -> GameDateTime {
        GameDateTime::default()
    }

    #[test]
    fn default_is_epoch() {
        let dt = epoch();
        assert_eq!(dt.year, 1);
        assert_eq!(dt.month, 1);
        assert_eq!(dt.day, 1);
        assert_eq!(dt.hour, 0);
        assert_eq!(dt.total_days, 0);
    }

    #[test]
    fn advance_sub_second_only() {
        let mut dt = epoch();
        dt.advance(0.5);
        assert_eq!(dt.second, 0);
        assert!((dt.second_frac - 0.5).abs() < 1e-9);
    }

    #[test]
    fn advance_one_minute() {
        let mut dt = epoch();
        dt.advance(60.0);
        assert_eq!(dt.minute, 1);
        assert_eq!(dt.second, 0);
    }

    #[test]
    fn advance_one_hour() {
        let mut dt = epoch();
        dt.advance(3600.0);
        assert_eq!(dt.hour, 1);
        assert_eq!(dt.minute, 0);
    }

    #[test]
    fn advance_one_day() {
        let mut dt = epoch();
        dt.advance(86400.0);
        assert_eq!(dt.day, 2);
        assert_eq!(dt.total_days, 1);
    }

    #[test]
    fn advance_month_boundary() {
        let mut dt = epoch(); // Jan 1
        dt.advance(86400.0 * 31.0); // + 31 days = Feb 1
        assert_eq!(dt.month, 2);
        assert_eq!(dt.day, 1);
    }

    #[test]
    fn advance_year_boundary() {
        let mut dt = epoch();
        dt.advance(86400.0 * 365.0); // Year 1 is not a leap year
        assert_eq!(dt.year, 2);
        assert_eq!(dt.month, 1);
        assert_eq!(dt.day, 1);
    }

    #[test]
    fn leap_year_february() {
        // Year 4 is a leap year in the MTT calendar.
        let mut dt = GameDateTime::new(4, 2, 1, 0, 0, 0);
        dt.advance(86400.0 * 28.0); // Feb 1 + 28 days = Feb 29 (leap year)
        assert_eq!(dt.month, 2);
        assert_eq!(dt.day, 29);
    }

    #[test]
    fn non_leap_february() {
        let mut dt = GameDateTime::new(1, 2, 1, 0, 0, 0);
        dt.advance(86400.0 * 28.0); // Feb 1 + 28 days = Mar 1 (non-leap)
        assert_eq!(dt.month, 3);
        assert_eq!(dt.day, 1);
    }

    #[test]
    fn day_of_week_epoch_is_monday() {
        assert_eq!(epoch().day_of_week(), 0); // 0 = Monday
        assert_eq!(epoch().day_name(), "Monday");
    }

    #[test]
    fn day_of_week_tuesday_after_one_day() {
        let mut dt = epoch();
        dt.advance(86400.0);
        assert_eq!(dt.day_of_week(), 1); // Tuesday
    }

    #[test]
    fn total_seconds_is_monotone() {
        let mut dt = epoch();
        let t0 = dt.total_seconds();
        dt.advance(3661.0);
        let t1 = dt.total_seconds();
        assert!(t1 > t0);
        assert!((t1 - t0 - 3661.0).abs() < 1e-6);
    }

    #[test]
    fn save_round_trip() {
        let mut dt = GameDateTime::new(3, 7, 15, 14, 30, 45);
        dt.advance(1234.56);
        let state = dt.to_save_state();
        let back = GameDateTime::from_save_state(&state);
        assert_eq!(back.year, dt.year);
        assert_eq!(back.month, dt.month);
        assert_eq!(back.day, dt.day);
        assert_eq!(back.hour, dt.hour);
        assert_eq!(back.minute, dt.minute);
        assert_eq!(back.second, dt.second);
        assert!((back.second_frac - dt.second_frac).abs() < 1e-9);
        assert_eq!(back.total_days, dt.total_days);
    }

    #[test]
    fn from_save_state_lenient_missing_fields() {
        // An empty object should produce the epoch default without panicking.
        let dt = GameDateTime::from_save_state(&serde_json::json!({}));
        assert_eq!(dt.year, 1);
        assert_eq!(dt.month, 1);
        assert_eq!(dt.day, 1);
    }

    #[test]
    fn display_iso_format() {
        let dt = GameDateTime::new(1, 3, 7, 8, 5, 3);
        assert_eq!(dt.display_iso(), "Y0001-03-07 08:05:03");
    }
}
