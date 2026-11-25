//! Backwards-compatible names for the original time-of-day API.

pub use crate::game_time::{
    clock_label, GameDateTime, GameTime as TimeOfDay, GameTimePlugin as TimeOfDayPlugin,
    DEFAULT_DAY_LENGTH_SECONDS, DEFAULT_START_HOUR,
};
