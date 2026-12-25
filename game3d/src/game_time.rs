//! Shared Game3D calendar and clock, independent from lighting and finance.

use std::fmt;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Default clock settings for a new world.
pub const DEFAULT_START_HOUR: f32 = 10.0;
pub const DEFAULT_DAY_LENGTH_SECONDS: f32 = 360.0;
const DAYS_PER_MONTH: u64 = 30;
const MONTHS_PER_YEAR: u64 = 12;

/// Calendar date and clock time at one instant in the Game3D world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDateTime {
    pub year: u64,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Default for GameDateTime {
    fn default() -> Self {
        Self {
            year: 1,
            month: 1,
            day: 1,
            hour: DEFAULT_START_HOUR as u8,
            minute: 0,
            second: 0,
        }
    }
}

impl GameDateTime {
    pub fn date_label(self) -> String {
        format!("Year {}, Month {}, Day {}", self.year, self.month, self.day)
    }

    fn is_valid(self) -> bool {
        self.year > 0
            && (1..=12).contains(&self.month)
            && (1..=30).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
    }

    pub(crate) fn to_value(self) -> Value {
        json!({
            "year": self.year,
            "month": self.month,
            "day": self.day,
            "hour": self.hour,
            "minute": self.minute,
            "second": self.second,
        })
    }

    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        let date_time = Self {
            year: value.get("year")?.as_u64()?,
            month: u8::try_from(value.get("month")?.as_u64()?).ok()?,
            day: u8::try_from(value.get("day")?.as_u64()?).ok()?,
            hour: u8::try_from(value.get("hour")?.as_u64()?).ok()?,
            minute: u8::try_from(value.get("minute")?.as_u64()?).ok()?,
            second: u8::try_from(value.get("second")?.as_u64()?).ok()?,
        };
        date_time.is_valid().then_some(date_time)
    }
}

impl fmt::Display for GameDateTime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Year {}, Month {}, Day {} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// The authoritative 30-day-month calendar and 24-hour world clock.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct GameTime {
    /// Current fractional game hour in the half-open interval `[0, 24)`.
    pub hours: f32,
    /// Whether the clock advances automatically.
    pub running: bool,
    /// Real seconds in one complete in-game day.
    pub day_length_seconds: f32,
    /// Whole in-game days elapsed since Year 1, Month 1, Day 1.
    pub total_days: u64,
}

impl Default for GameTime {
    fn default() -> Self {
        Self {
            hours: DEFAULT_START_HOUR,
            running: true,
            day_length_seconds: DEFAULT_DAY_LENGTH_SECONDS,
            total_days: 0,
        }
    }
}

impl GameTime {
    /// Set the clock face, wrapping finite values into the current 24-hour day.
    pub fn set_hours(&mut self, hours: f32) {
        if hours.is_finite() {
            self.hours = hours.rem_euclid(24.0);
        }
    }

    /// Keep clock settings bounded so malformed values cannot stop the world.
    pub fn normalize(&mut self) {
        if !self.hours.is_finite() {
            self.hours = DEFAULT_START_HOUR;
        }
        self.set_hours(self.hours);
        if !self.day_length_seconds.is_finite() {
            self.day_length_seconds = DEFAULT_DAY_LENGTH_SECONDS;
        }
        self.day_length_seconds = self.day_length_seconds.clamp(60.0, 7_200.0);
    }

    /// Return the current calendar date and second-resolution clock time.
    pub fn date_time(&self) -> GameDateTime {
        let day_of_year = self.total_days % (DAYS_PER_MONTH * MONTHS_PER_YEAR);
        let seconds = (f64::from(self.hours) * 3_600.0)
            .floor()
            .clamp(0.0, 86_399.0) as u32;
        GameDateTime {
            year: self.total_days / (DAYS_PER_MONTH * MONTHS_PER_YEAR) + 1,
            month: (day_of_year / DAYS_PER_MONTH + 1) as u8,
            day: (day_of_year % DAYS_PER_MONTH + 1) as u8,
            hour: (seconds / 3_600) as u8,
            minute: ((seconds % 3_600) / 60) as u8,
            second: (seconds % 60) as u8,
        }
    }

    /// Advance the calendar and clock together when the world is running.
    pub fn advance(&mut self, delta_seconds: f32) {
        self.normalize();
        if !self.running || !delta_seconds.is_finite() || delta_seconds <= 0.0 {
            return;
        }

        let elapsed_hours = f64::from(self.hours)
            + f64::from(delta_seconds) * 24.0 / f64::from(self.day_length_seconds);
        if !elapsed_hours.is_finite() {
            return;
        }
        let days_elapsed = (elapsed_hours / 24.0).floor();
        if days_elapsed > 0.0 {
            self.total_days = self.total_days.saturating_add(days_elapsed as u64);
        }
        self.hours = elapsed_hours.rem_euclid(24.0) as f32;
    }
}

/// Bevy plugin that advances the shared world calendar and clock.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameTime>()
            .add_systems(Update, tick_game_time);
    }
}

pub(crate) fn normalize_saved_time(clock: &mut GameTime, state: &Value) {
    clock.total_days = state
        .get("total_days")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    if let Some(hours) = state.get("hours").and_then(Value::as_f64) {
        clock.set_hours(hours as f32);
    }
    if let Some(running) = state.get("running").and_then(Value::as_bool) {
        clock.running = running;
    }
    if let Some(length) = state.get("day_length_seconds").and_then(Value::as_f64) {
        clock.day_length_seconds = length as f32;
    }
    clock.normalize();
}

pub(crate) fn tick_game_time(time: Res<Time>, mut game_time: ResMut<GameTime>) {
    game_time.advance(time.delta_secs());
}

/// Format a 24-hour clock label for UI.
pub fn clock_label(hours: f32) -> String {
    let hours = if hours.is_finite() {
        hours.rem_euclid(24.0)
    } else {
        0.0
    };
    let hour = hours.floor() as u32;
    let minute = ((hours - hour as f32) * 60.0).floor() as u32;
    format!("{hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_wraps_in_both_directions() {
        let mut clock = GameTime::default();
        clock.set_hours(25.5);
        assert_eq!(clock.hours, 1.5);
        clock.set_hours(-1.0);
        assert_eq!(clock.hours, 23.0);
    }

    #[test]
    fn clock_advance_updates_the_calendar_at_midnight() {
        let mut clock = GameTime {
            hours: 23.0,
            day_length_seconds: 120.0,
            ..default()
        };

        clock.advance(10.0);

        assert_eq!(clock.date_time().date_label(), "Year 1, Month 1, Day 2");
        assert_eq!(clock_label(clock.hours), "01:00");
    }

    #[test]
    fn calendar_uses_thirty_day_months_and_twelve_month_years() {
        let mut clock = GameTime::default();
        assert_eq!(clock.date_time().date_label(), "Year 1, Month 1, Day 1");

        clock.total_days = 29;
        assert_eq!(clock.date_time().date_label(), "Year 1, Month 1, Day 30");
        clock.total_days = 30;
        assert_eq!(clock.date_time().date_label(), "Year 1, Month 2, Day 1");
        clock.total_days = 359;
        assert_eq!(clock.date_time().date_label(), "Year 1, Month 12, Day 30");
        clock.total_days = 360;
        assert_eq!(clock.date_time().date_label(), "Year 2, Month 1, Day 1");
    }

    #[test]
    fn paused_clock_does_not_advance_date_or_time() {
        let mut clock = GameTime {
            running: false,
            ..default()
        };
        let before = clock;

        clock.advance(60.0);

        assert_eq!(clock, before);
    }

    #[test]
    fn saved_time_round_trips_and_legacy_clock_starts_at_year_one() {
        let saved = json!({
            "hours": 23.5,
            "running": false,
            "day_length_seconds": 720.0,
            "total_days": 371,
        });
        let mut clock = GameTime::default();
        normalize_saved_time(&mut clock, &saved);
        assert_eq!(clock.date_time().date_label(), "Year 2, Month 1, Day 12");
        assert_eq!(clock_label(clock.hours), "23:30");
        assert!(!clock.running);

        normalize_saved_time(&mut clock, &json!({"hours": 8.0}));
        assert_eq!(clock.total_days, 0);
        assert_eq!(clock.date_time().date_label(), "Year 1, Month 1, Day 1");
    }

    #[test]
    fn invalid_clock_values_are_safe() {
        let mut clock = GameTime {
            hours: f32::NAN,
            day_length_seconds: f32::INFINITY,
            ..default()
        };
        clock.normalize();
        assert_eq!(clock.hours, DEFAULT_START_HOUR);
        assert_eq!(clock.day_length_seconds, DEFAULT_DAY_LENGTH_SECONDS);
        assert_eq!(clock_label(f32::NAN), "00:00");
    }

    #[test]
    fn clock_label_uses_24_hour_time() {
        assert_eq!(clock_label(0.0), "00:00");
        assert_eq!(clock_label(12.5), "12:30");
        assert_eq!(clock_label(23.999), "23:59");
    }
}
