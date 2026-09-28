//! Radio runtime entities (`radio_device.rs`).
//!
//! Rust port of the `RadioDevice` / `Transmission` / `Environment`
//! dataclasses in `archive/game_old/core/systems/radio.py`.
//!
//! A [`RadioDevice`] is a transmitter, receiver, or both (`can_tx` /
//! `can_rx`); RX-only scanners and TX-only beacons are just one-sided
//! flags. A [`Transmission`] is one PTT burst whose words drip out over
//! time, tracked independently per listener so a dropout cuts only the
//! radios that actually lost the signal.

use std::collections::HashMap;

use serde_json::json;

/// Device kinds (free-form string on the device; these are the known ones).
/// `repeater` rebroadcast is a later milestone — stored today, not acted on.
pub const RADIO_KINDS: &[&str] = &["handheld", "mobile", "base", "repeater"];

/// Global modifiers a future weather/solar system can poke.
#[derive(Debug, Clone)]
pub struct Environment {
    /// 0 = clear, 1 = radio-dead storm (scales range linearly to zero).
    pub weather_penalty: f64,
    /// Extra floor noise subtracted from quality, 0-1.
    pub noise: f64,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            weather_penalty: 0.0,
            noise: 0.0,
        }
    }
}

/// A transmitter, receiver, or transceiver sitting in the world.
#[derive(Debug, Clone)]
pub struct RadioDevice {
    /// Unique id (`radio_1` style when auto-allocated).
    pub radio_id: String,
    /// Band id (`cb` / `vhf` / `uhf` / ...).
    pub band_id: String,
    /// Tuned frequency in MHz.
    pub freq_mhz: f64,
    /// Front-panel channel number when tuned onto one (else None).
    pub channel: Option<i32>,
    /// Stored world position `[x, y, z]` (player-follow overwrites this).
    pub pos: [f64; 3],
    /// Transmit power in watts (clamped to the band's `max_watts`).
    pub watts: f64,
    /// Antenna multiplier (both TX and RX antennas scale range).
    pub antenna: f64,
    /// Receiver sensitivity multiplier.
    pub sensitivity: f64,
    /// Minimum quality before audio mutes (floor is max(squelch, min_quality)).
    pub squelch: f64,
    /// Unpowered radios neither TX nor RX.
    pub powered: bool,
    /// May start transmissions.
    pub can_tx: bool,
    /// May hear transmissions.
    pub can_rx: bool,
    /// `handheld` | `mobile` | `base` | `repeater`.
    pub kind: String,
    /// When set, live position resolves through the player lookup instead.
    pub follow_player_id: Option<i64>,
    /// Owning player id (bookkeeping only, no gameplay yet).
    pub owner_id: Option<i64>,
    /// Words/dropouts delivered but not yet `listen()`'d (cleared on consume).
    pub inbox: Vec<serde_json::Value>,
}

impl RadioDevice {
    /// Dashboard-shaped snapshot (mirrors Python's `as_dict()`).
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "radio_id": self.radio_id,
            "band_id": self.band_id,
            "freq_mhz": self.freq_mhz,
            "channel": self.channel,
            "pos": [self.pos[0], self.pos[1], self.pos[2]],
            "watts": self.watts,
            "antenna": self.antenna,
            "sensitivity": self.sensitivity,
            "squelch": self.squelch,
            "powered": self.powered,
            "can_tx": self.can_tx,
            "can_rx": self.can_rx,
            "kind": self.kind,
            "follow_player_id": self.follow_player_id,
            "owner_id": self.owner_id,
            "inbox_count": self.inbox.len(),
        })
    }
}

/// Per-receiver progress on one live transmission.
#[derive(Debug, Clone, Default)]
pub struct ListenerProg {
    /// Words this receiver has actually heard so far.
    pub heard: Vec<String>,
    /// True once the rest of the sentence was cut for this receiver.
    pub dropped: bool,
    /// True once at least one word arrived (dropouts only cut starters).
    pub started: bool,
}

/// One PTT burst: words drip out over time, independently per listener.
#[derive(Debug, Clone)]
pub struct Transmission {
    /// Monotonic id for bus payloads + inbox rows.
    pub tx_id: u64,
    /// Transmitting radio.
    pub radio_id: String,
    /// Tokenized message.
    pub words: Vec<String>,
    /// Snapshot of `words_per_second` at key-down (retunes don't respeed it).
    pub words_per_second: f64,
    /// Seconds since key-down (first word leaves at t=0).
    pub elapsed: f64,
    /// Next word index to deliver.
    pub next_index: usize,
    /// True once finished or cut (rows are pruned from the live table).
    pub done: bool,
    /// Per-receiver progress keyed by radio id.
    pub listeners: HashMap<String, ListenerProg>,
}

impl Transmission {
    /// How many words should have been spoken by `elapsed` (word 0 at t=0).
    pub fn words_due(&self) -> usize {
        if self.words_per_second <= 0.0 {
            return self.words.len();
        }
        let due = (self.elapsed * self.words_per_second) as usize + 1;
        due.min(self.words.len())
    }
}
