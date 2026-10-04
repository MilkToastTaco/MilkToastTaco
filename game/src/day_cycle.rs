//! Day clock (`day_cycle`).
//!
//! Owns the world time of day — deliberately separate from both the lights
//! ([`crate::lighting`] reads this to place the sun) and the full calendar
//! sim (`game/systems/gameplay/game_time_system/`, currently dormant and not
//! compiled into the game). When that sim gets wired into the Bevy app, the
//! bridge is one system: copy its calendar hour into [`TimeOfDay`] here and
//! everything downstream (lighting included) follows with zero changes.
//!
//! [`TimeOfDay`] is 24-hour-wrap pure math ([`wrap_time`], [`clock_label`],
//! unit-tested below); [`DayCyclePlugin`] only ticks it forward each frame
//! (paused while the Map Editor owns the frame — editing is timeless).

use bevy::prelude::*;

// Full day length at the default speed: 24 game-hours over 6 real minutes.
pub const DEFAULT_DAY_SPEED: f32 = 24.0 / 360.0;
// Game-hour the world starts at (late morning, bright).
pub const DEFAULT_START_HOUR: f32 = 10.0;

// Wall-clock of the world. Single resource (one world, one sun).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct TimeOfDay {
    // Game hour in [0, 24).
    pub time_hours: f32,
    // Advance automatically when true.
    pub auto_cycle: bool,
    // Game-hours advanced per real second.
    pub speed: f32,
}

impl Default for TimeOfDay {
    fn default() -> Self {
        TimeOfDay {
            time_hours: DEFAULT_START_HOUR,
            auto_cycle: true,
            speed: DEFAULT_DAY_SPEED,
        }
    }
}

// Hours wrapped into [0, 24). Pure.
pub fn wrap_time(hours: f32) -> f32 {
    hours.rem_euclid(24.0)
}

// Clock label for UI (`21:30`). Pure.
pub fn clock_label(time_hours: f32) -> String {
    let t = wrap_time(time_hours);
    let h = t.floor() as u32;
    let m = ((t - h as f32) * 60.0).floor() as u32;
    format!("{h:02}:{m:02}")
}

// Bevy plugin: owns the [`TimeOfDay`] resource + advances it per frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DayCyclePlugin;

impl Plugin for DayCyclePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TimeOfDay>()
            .add_systems(Update, tick_day_cycle);
    }
}

// Advance the clock when auto-cycle is on. Paused while the Map Editor owns
// the frame (editing is timeless — light shouldn't race the spline work).
fn tick_day_cycle(
    time: Res<Time>,
    mut clock: ResMut<TimeOfDay>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if !clock.auto_cycle {
        return;
    }
    clock.time_hours = wrap_time(clock.time_hours + clock.speed * time.delta_secs());
}

#[cfg(test)]
mod day_cycle_tests {
    use super::*;

    #[test]
    fn clock_wraps_past_midnight() {
        assert!((wrap_time(25.5) - 1.5).abs() < 1e-6);
        assert!((wrap_time(-1.0) - 23.0).abs() < 1e-6);
        assert!((wrap_time(12.0) - 12.0).abs() < 1e-6);
    }

    #[test]
    fn clock_label_reads_like_a_clock() {
        assert_eq!(clock_label(0.0), "00:00");
        assert_eq!(clock_label(12.0), "12:00");
        assert_eq!(clock_label(21.5), "21:30");
    }

    #[test]
    fn default_clock_is_a_brisk_late_morning() {
        let clock = TimeOfDay::default();
        assert!((clock.time_hours - DEFAULT_START_HOUR).abs() < 1e-6);
        assert!(clock.auto_cycle);
        // Full day in about 6 real minutes.
        assert!((24.0 / clock.speed - 360.0).abs() < 1.0);
    }
}
