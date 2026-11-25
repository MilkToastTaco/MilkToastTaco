//! World clock for the 3D game.
//!
//! This system owns time independently of lighting and weather. Other game
//! systems can read [`TimeOfDay`] without depending on how the sky is rendered.

use bevy::prelude::*;

/// Default time and duration for one full in-game day.
pub const DEFAULT_START_HOUR: f32 = 10.0;
pub const DEFAULT_DAY_LENGTH_SECONDS: f32 = 360.0;

/// Session world time, expressed as a 24-hour clock and real-time day length.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct TimeOfDay {
    /// Current game hour in the half-open interval `[0, 24)`.
    pub hours: f32,
    /// Whether the clock advances automatically.
    pub running: bool,
    /// Real seconds in one complete in-game day.
    pub day_length_seconds: f32,
}

impl Default for TimeOfDay {
    fn default() -> Self {
        Self {
            hours: DEFAULT_START_HOUR,
            running: true,
            day_length_seconds: DEFAULT_DAY_LENGTH_SECONDS,
        }
    }
}

impl TimeOfDay {
    /// Set the clock, wrapping finite values into the 24-hour day.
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

    /// Advance the clock by a real-time frame, if it is running.
    pub fn advance(&mut self, delta_seconds: f32) {
        self.normalize();
        if self.running && delta_seconds.is_finite() && delta_seconds > 0.0 {
            self.set_hours(self.hours + delta_seconds * 24.0 / self.day_length_seconds);
        }
    }
}

/// Bevy plugin that advances the world clock independently of visual systems.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TimeOfDayPlugin;

impl Plugin for TimeOfDayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TimeOfDay>()
            .add_systems(Update, tick_time_of_day);
    }
}

pub(crate) fn normalize_saved_clock(clock: &mut TimeOfDay, state: &serde_json::Value) {
    if let Some(hours) = state.get("hours").and_then(serde_json::Value::as_f64) {
        clock.set_hours(hours as f32);
    }
    if let Some(running) = state.get("running").and_then(serde_json::Value::as_bool) {
        clock.running = running;
    }
    if let Some(length) = state
        .get("day_length_seconds")
        .and_then(serde_json::Value::as_f64)
    {
        clock.day_length_seconds = length as f32;
    }
    clock.normalize();
}

fn tick_time_of_day(time: Res<Time>, mut clock: ResMut<TimeOfDay>) {
    clock.advance(time.delta_secs());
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
        let mut clock = TimeOfDay::default();
        clock.set_hours(25.5);
        assert_eq!(clock.hours, 1.5);
        clock.set_hours(-1.0);
        assert_eq!(clock.hours, 23.0);
    }

    #[test]
    fn clock_advances_by_day_length_and_stops_when_paused() {
        let mut clock = TimeOfDay {
            hours: 6.0,
            day_length_seconds: 120.0,
            ..default()
        };
        clock.advance(10.0);
        assert!((clock.hours - 8.0).abs() < 1e-6);
        clock.running = false;
        clock.advance(10.0);
        assert!((clock.hours - 8.0).abs() < 1e-6);
    }

    #[test]
    fn invalid_clock_values_are_safe() {
        let mut clock = TimeOfDay {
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
