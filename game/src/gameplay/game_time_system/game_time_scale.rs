//! Time scale enum for the MTT game time system
//! (`game/src/gameplay/game_time_system/game_time_scale.rs`).
//!
//! [`TimeScale`] controls how fast in-game time flows relative to real time.
//! A scale of `1x` means 1 real second == 1 in-game second; `10x` means
//! 1 real second == 10 in-game seconds, and so on.
//!
//! The available scales were chosen to match common simulation game patterns:
//! low scales for careful work (planting, repairs), high scales for fast travel
//! and overnight skips.
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::game_time_system::game_time_scale::TimeScale;
//!
//! assert_eq!(TimeScale::X10.multiplier(), 10.0);
//! assert_eq!(TimeScale::from_multiplier(5.0), Some(TimeScale::X5));
//! assert_eq!(TimeScale::from_multiplier(3.0), None); // not a valid scale
//!
//! let s: TimeScale = "10x".parse().unwrap();
//! assert_eq!(s, TimeScale::X10);
//! ```

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// TimeScale enum
// ---------------------------------------------------------------------------

/// All supported time compression scales.
///
/// Each variant corresponds to one named speed available to the player.
/// The numeric suffix is the integer multiplier (e.g. `X10` → 10× real time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeScale {
    /// 1 real second = 1 in-game second (real-time mode).
    X1,
    /// 1 real second = 2 in-game seconds.
    X2,
    /// 1 real second = 5 in-game seconds.
    X5,
    /// 1 real second = 7 in-game seconds.
    X7,
    /// 1 real second = 10 in-game seconds.
    X10,
    /// 1 real second = 15 in-game seconds.
    X15,
    /// 1 real second = 20 in-game seconds.
    X20,
    /// 1 real second = 25 in-game seconds (fastest normal scale).
    X25,
}

impl TimeScale {
    /// All valid scales in ascending order (useful for UI stepping).
    pub const ALL: &'static [TimeScale] = &[
        TimeScale::X1,
        TimeScale::X2,
        TimeScale::X5,
        TimeScale::X7,
        TimeScale::X10,
        TimeScale::X15,
        TimeScale::X20,
        TimeScale::X25,
    ];

    /// The default scale used when the system is first created.
    pub const DEFAULT: TimeScale = TimeScale::X1;

    /// Returns the floating-point multiplier for this scale.
    ///
    /// Multiply real `dt` by this to get game `dt`:
    /// `game_dt = real_dt * scale.multiplier()`
    pub fn multiplier(self) -> f64 {
        match self {
            TimeScale::X1 => 1.0,
            TimeScale::X2 => 2.0,
            TimeScale::X5 => 5.0,
            TimeScale::X7 => 7.0,
            TimeScale::X10 => 10.0,
            TimeScale::X15 => 15.0,
            TimeScale::X20 => 20.0,
            TimeScale::X25 => 25.0,
        }
    }

    /// Returns an integer representation of the multiplier (for display / save).
    pub fn multiplier_int(self) -> u32 {
        self.multiplier() as u32
    }

    /// Look up a [`TimeScale`] by its exact multiplier value.
    ///
    /// Returns `None` if `value` doesn't correspond to any valid scale —
    /// callers should fall back to a sensible default rather than crashing.
    ///
    /// ```rust,ignore
    /// // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
    /// use mtt_game::gameplay::game_time_system::game_time_scale::TimeScale;
    /// assert_eq!(TimeScale::from_multiplier(25.0), Some(TimeScale::X25));
    /// assert_eq!(TimeScale::from_multiplier(3.0), None);
    /// ```
    pub fn from_multiplier(value: f64) -> Option<TimeScale> {
        // Use integer comparison to avoid float equality pitfalls.
        let rounded = value.round() as u64;
        match rounded {
            1 => Some(TimeScale::X1),
            2 => Some(TimeScale::X2),
            5 => Some(TimeScale::X5),
            7 => Some(TimeScale::X7),
            10 => Some(TimeScale::X10),
            15 => Some(TimeScale::X15),
            20 => Some(TimeScale::X20),
            25 => Some(TimeScale::X25),
            _ => None,
        }
    }

    /// Step to the next faster scale. Returns `None` at the max scale.
    ///
    /// Useful for "speed up" button logic.
    pub fn faster(self) -> Option<TimeScale> {
        let idx = Self::ALL.iter().position(|s| *s == self)?;
        Self::ALL.get(idx + 1).copied()
    }

    /// Step to the next slower scale. Returns `None` at the min scale.
    ///
    /// Useful for "slow down" button logic.
    pub fn slower(self) -> Option<TimeScale> {
        let idx = Self::ALL.iter().position(|s| *s == self)?;
        if idx == 0 {
            None
        } else {
            Self::ALL.get(idx - 1).copied()
        }
    }

    /// Short label used in serialisation and display (e.g. `"10x"`).
    pub fn label(self) -> &'static str {
        match self {
            TimeScale::X1 => "1x",
            TimeScale::X2 => "2x",
            TimeScale::X5 => "5x",
            TimeScale::X7 => "7x",
            TimeScale::X10 => "10x",
            TimeScale::X15 => "15x",
            TimeScale::X20 => "20x",
            TimeScale::X25 => "25x",
        }
    }
}

// ---------------------------------------------------------------------------
// Display
// ---------------------------------------------------------------------------

impl fmt::Display for TimeScale {
    /// Formats as `"1x"`, `"10x"`, etc.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

// ---------------------------------------------------------------------------
// FromStr (parses "10x", "10X", "10" all the same way)
// ---------------------------------------------------------------------------

/// Parsing error for [`TimeScale::from_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseTimeScaleError(String);

impl fmt::Display for ParseTimeScaleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid time scale {:?}; valid: 1x 2x 5x 7x 10x 15x 20x 25x",
            self.0
        )
    }
}

impl std::error::Error for ParseTimeScaleError {}

impl FromStr for TimeScale {
    type Err = ParseTimeScaleError;

    /// Parse `"1x"`, `"10x"`, `"10X"`, or bare numbers like `"10"`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim().to_ascii_lowercase();
        let digits = trimmed.trim_end_matches('x');
        let value: f64 = digits
            .parse()
            .map_err(|_| ParseTimeScaleError(s.to_string()))?;
        TimeScale::from_multiplier(value).ok_or_else(|| ParseTimeScaleError(s.to_string()))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipliers_are_correct() {
        assert_eq!(TimeScale::X1.multiplier(), 1.0);
        assert_eq!(TimeScale::X2.multiplier(), 2.0);
        assert_eq!(TimeScale::X5.multiplier(), 5.0);
        assert_eq!(TimeScale::X7.multiplier(), 7.0);
        assert_eq!(TimeScale::X10.multiplier(), 10.0);
        assert_eq!(TimeScale::X15.multiplier(), 15.0);
        assert_eq!(TimeScale::X20.multiplier(), 20.0);
        assert_eq!(TimeScale::X25.multiplier(), 25.0);
    }

    #[test]
    fn from_multiplier_round_trips() {
        for &scale in TimeScale::ALL {
            assert_eq!(TimeScale::from_multiplier(scale.multiplier()), Some(scale));
        }
    }

    #[test]
    fn from_multiplier_unknown_returns_none() {
        assert_eq!(TimeScale::from_multiplier(3.0), None);
        assert_eq!(TimeScale::from_multiplier(0.0), None);
        assert_eq!(TimeScale::from_multiplier(100.0), None);
    }

    #[test]
    fn display_matches_label() {
        assert_eq!(TimeScale::X10.to_string(), "10x");
        assert_eq!(TimeScale::X1.to_string(), "1x");
        assert_eq!(TimeScale::X25.to_string(), "25x");
    }

    #[test]
    fn from_str_parses_label() {
        assert_eq!("10x".parse::<TimeScale>().unwrap(), TimeScale::X10);
        assert_eq!("10X".parse::<TimeScale>().unwrap(), TimeScale::X10);
        assert_eq!("10".parse::<TimeScale>().unwrap(), TimeScale::X10);
        assert_eq!("1x".parse::<TimeScale>().unwrap(), TimeScale::X1);
    }

    #[test]
    fn from_str_invalid_returns_err() {
        assert!("3x".parse::<TimeScale>().is_err());
        assert!("abc".parse::<TimeScale>().is_err());
    }

    #[test]
    fn faster_slower_step() {
        assert_eq!(TimeScale::X1.faster(), Some(TimeScale::X2));
        assert_eq!(TimeScale::X25.faster(), None);
        assert_eq!(TimeScale::X25.slower(), Some(TimeScale::X20));
        assert_eq!(TimeScale::X1.slower(), None);
    }

    #[test]
    fn all_ascending_order() {
        let mults: Vec<f64> = TimeScale::ALL.iter().map(|s| s.multiplier()).collect();
        for pair in mults.windows(2) {
            assert!(pair[0] < pair[1], "ALL must be ascending");
        }
    }

    #[test]
    fn serde_round_trip() {
        let scale = TimeScale::X15;
        let json = serde_json::to_string(&scale).unwrap();
        let back: TimeScale = serde_json::from_str(&json).unwrap();
        assert_eq!(back, scale);
    }
}
