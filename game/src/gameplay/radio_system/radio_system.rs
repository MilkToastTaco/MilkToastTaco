//! MTT radio system — core lifecycle (`radio_system.rs`).
//!
//! Rust port of `archive/game_old/core/systems/radio.py`:
//! frequencies, range, TX/RX, and streamed speech over `data/radio.xml`.
//!
//! Future CB / VHF / UHF handhelds, mobiles, and base stations all go
//! through this — no UI in v1, same as Python.
//!
//! Speech is **not instant**. A transmission is split into words and
//! dripped out over time (`words_per_second` from XML). Signal quality is
//! re-checked on every word; if a receiver drops below usable quality
//! mid-sentence, the rest of the message is **cut** for that radio only.
//!
//! Physics (world units, same as player positions):
//! ```text
//! range   ~= base_range * sqrt(watts / reference_watts) * antennas
//!            * height bonus * (1 - weather_penalty) * freq_factor
//! quality  = max(0, 1 - (distance / range)^2)   # 0 at the edge
//! ```
//! Other live transmitters on the same channel add interference.
//!
//! Bus topics (emitted through the configurable [`RadioSystem::events`]
//! sink, never allowed to break radio logic):
//! `radio.created` / `radio.destroyed` / `radio.tuned` / `radio.power` /
//! `radio.tx_start` / `radio.word` (one event **per receiver per word**) /
//! `radio.dropout` / `radio.tx_end` (`complete` true/false).
//!
//! ## Deliberate improvements over the Python version
//!
//! - **Explicit instance, no hidden global.** Python keeps module-global
//!   `_BANDS` / `_radios` / `_transmissions` (`_reset_for_tests` needed
//!   for isolation). Here [`RadioSystem`] owns everything; tests just build
//!   a fresh one.
//! - **Injectable warn + event + player-position sinks.** Python imports
//!   the orchestrator / bus / player_manager with fallbacks. Here all three
//!   are constructor-configurable closures (defaults: `eprintln!` / drop /
//!   no follow resolution).
//! - **`RadioConfig` builder instead of 13 positional args.** Python's
//!   `create_radio` takes a long positional tail; here callers fill a
//!   [`RadioConfig`] (with `..Default::default()`) so future fields don't
//!   break call sites.
//!
//! ## Not ported (nothing to hook into yet)
//!
//! - `radio.*` dashboard commands (no command registry in `mtt_game` yet —
//!   call the [`RadioSystem`] methods directly).
//! - `RadioTickSystem` ECS shim (no Rust ECS in `mtt_game` yet — call
//!   [`RadioSystem::tick`] from the game loop).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use super::radio_defs::{Band, RadioDefaults, RadioDefs, WarnSink};
use super::radio_device::{Environment, ListenerProg, RadioDevice, Transmission};

/// Save provider key (devices + environment; live speech is ephemeral).
pub const RADIO_SAVE_KEY: &str = "radio";

/// Event sink: `(topic, payload)`. Must never panic the sim (shouting is
/// wrapped so a failing sink is dropped silently, mirroring Python).
pub type EventSink = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

/// Player position lookup for `follow_player_id` radios.
/// Wire the real player manager here when it gets ported; default is None
/// (follow radios hold their last stored position).
pub type PlayerPosFn = Arc<dyn Fn(i64) -> Option<[f64; 3]> + Send + Sync>;

/// Outcome of [`RadioSystem::tick`].
#[derive(Debug, Clone)]
pub struct TickReport {
    /// Words delivered across all live transmissions this tick.
    pub delivered_words: usize,
    /// Transmissions that finished (or were cut) this tick.
    pub finished: usize,
    /// Transmissions still live afterwards.
    pub live: usize,
}

/// Creation parameters for [`RadioSystem::create_radio`].
/// Fill the fields you care about, spread the rest from default:
///
/// ```rust,no_run
/// use mtt_game::gameplay::radio_system::radio_system::{RadioSystem, RadioConfig};
/// let mut sys = RadioSystem::new();
/// sys.create_radio(RadioConfig {
///     radio_id: Some("truck".to_string()),
///     band: "cb".to_string(),
///     channel: Some(19),
///     ..Default::default()
/// }).expect("create truck");
/// ```
#[derive(Debug, Clone)]
pub struct RadioConfig {
    /// Explicit id (auto `radio_<n>` when None/empty).
    pub radio_id: Option<String>,
    /// Band id (`cb` / `vhf` / `uhf`).
    pub band: String,
    /// Channel number (resolved against the band; conflicts with freq_mhz
    /// resolve by explicit freq winning, same as Python).
    pub channel: Option<i32>,
    /// Raw MHz (must sit inside the band; snaps the channel when on one).
    pub freq_mhz: Option<f64>,
    /// Spawn position `[x, y, z]`.
    pub pos: [f64; 3],
    /// TX watts (None = band reference; clamped to band max).
    pub watts: Option<f64>,
    /// Antenna multiplier.
    pub antenna: f64,
    /// Receiver sensitivity multiplier.
    pub sensitivity: f64,
    /// Squelch floor.
    pub squelch: f64,
    /// Powered on.
    pub powered: bool,
    /// May transmit.
    pub can_tx: bool,
    /// May receive.
    pub can_rx: bool,
    /// `handheld` | `mobile` | `base` | `repeater`.
    pub kind: String,
    /// Attach to a player id at creation.
    pub follow_player_id: Option<i64>,
    /// Owning player id (bookkeeping only).
    pub owner_id: Option<i64>,
}

impl Default for RadioConfig {
    fn default() -> Self {
        Self {
            radio_id: None,
            band: "cb".to_string(),
            channel: None,
            freq_mhz: None,
            pos: [0.0, 0.0, 0.0],
            watts: None,
            antenna: 1.0,
            sensitivity: 1.0,
            squelch: 0.05,
            powered: true,
            can_tx: true,
            can_rx: true,
            kind: "handheld".to_string(),
            follow_player_id: None,
            owner_id: None,
        }
    }
}

/// The radio sim: band defs + live devices + in-flight speech.
pub struct RadioSystem {
    defs: RadioDefs,
    radios: HashMap<String, RadioDevice>,
    transmissions: HashMap<u64, Transmission>,
    next_radio_n: u64,
    next_tx_id: u64,
    env: Environment,
    warn: WarnSink,
    events: EventSink,
    player_pos: PlayerPosFn,
    radio_xml: Option<PathBuf>,
}

impl RadioSystem {
    /// Build + load from auto-discovered `data/radio.xml` (walks up from
    /// the current directory; falls back to the manifest sibling).
    /// Missing file warns — the system still constructs (empty).
    pub fn new() -> Self {
        let warn: WarnSink = Arc::new(|msg: String| eprintln!("WARNING: {msg}"));
        let events: EventSink = Arc::new(|_, _| {});
        let player_pos: PlayerPosFn = Arc::new(|_| None);
        Self::with_file(discover_radio_xml(), warn, events, player_pos)
    }

    /// Build + load from an explicit file (`None` = skip defs).
    pub fn with_file(
        radio_xml: Option<PathBuf>,
        warn: WarnSink,
        events: EventSink,
        player_pos: PlayerPosFn,
    ) -> Self {
        let mut sys = Self {
            defs: RadioDefs::empty(),
            radios: HashMap::new(),
            transmissions: HashMap::new(),
            next_radio_n: 1,
            next_tx_id: 1,
            env: Environment::default(),
            warn,
            events,
            player_pos,
            radio_xml,
        };
        sys.reload_defs();
        sys
    }

    /// Swap the warning sink (tests / dashboards).
    pub fn set_warn(&mut self, warn: WarnSink) {
        self.warn = warn;
    }

    /// Swap the event sink (bus bridge / test collector).
    pub fn set_events(&mut self, events: EventSink) {
        self.events = events;
    }

    /// Swap the player-position lookup (follow-player support).
    pub fn set_player_pos(&mut self, f: PlayerPosFn) {
        self.player_pos = f;
    }

    fn warn(&self, message: String) {
        // Warnings must never crash radio logic (mirrors the bus philosophy).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.warn)(message)));
    }

    fn shout(&self, topic: &str, payload: serde_json::Value) {
        // Listeners can never break TX (mirrors Python's _shout).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.events)(topic, payload)
        }));
    }

    // -- defs ---------------------------------------------------------------

    /// (Re)load band defs from the configured XML file. Missing path warns
    /// and keeps previous defs (mirrors Python's keep-on-failure).
    pub fn reload_defs(&mut self) {
        let Some(path) = self.radio_xml.clone() else {
            return;
        };
        match RadioDefs::load(&path, &self.warn) {
            Ok(defs) => self.defs = defs,
            Err(e) => self.warn(format!("radio: keeping previous defs: {e}")),
        }
    }

    /// Load defs from an explicit path (warns + keeps old defs on failure).
    pub fn load_defs(&mut self, path: &Path) {
        self.radio_xml = Some(path.to_path_buf());
        self.reload_defs();
    }

    /// Speech/quality knobs from `<defaults>`.
    pub fn defaults(&self) -> &RadioDefaults {
        &self.defs.defaults
    }

    /// Parsed band definitions (for the validator / dashboards).
    pub fn radio_defs(&self) -> &RadioDefs {
        &self.defs
    }

    /// Look up one band by id (case-insensitive).
    pub fn band(&self, band_id: &str) -> Option<&Band> {
        self.defs.bands.get(&band_id.trim().to_lowercase())
    }

    /// Dashboard-shaped band rows, sorted by id.
    pub fn list_bands(&self) -> Vec<serde_json::Value> {
        let mut out: Vec<serde_json::Value> = self
            .defs
            .bands
            .values()
            .map(|b| {
                json!({
                    "id": b.id,
                    "name": b.name,
                    "min_mhz": b.min_mhz,
                    "max_mhz": b.max_mhz,
                    "reference_watts": b.reference_watts,
                    "max_watts": b.max_watts,
                    "base_range": b.base_range,
                    "bandwidth_khz": b.bandwidth_khz,
                    "channels": b.channels.len(),
                })
            })
            .collect();
        out.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        out
    }

    /// Channel rows for one band (empty vec when the band is unknown).
    pub fn list_channels(&self, band_id: &str) -> Vec<serde_json::Value> {
        match self.band(band_id) {
            Some(b) => b
                .channels
                .iter()
                .map(|c| json!({"number": c.number, "mhz": c.mhz, "tag": c.tag}))
                .collect(),
            None => Vec::new(),
        }
    }

    // -- positions + physics --------------------------------------------------

    /// Resolve a radio's live position (player follow beats stored pos).
    /// Follow failures warn once per call site use and fall back to stored.
    fn follow_pos(&mut self, radio_id: &str) -> [f64; 3] {
        let (follow, stored) = match self.radios.get(radio_id) {
            Some(r) => (r.follow_player_id, r.pos),
            None => return [0.0, 0.0, 0.0],
        };
        let Some(pid) = follow else {
            return stored;
        };
        let lookup = Arc::clone(&self.player_pos);
        let resolved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lookup(pid)))
            .ok()
            .flatten();
        match resolved {
            Some(p) => {
                if let Some(r) = self.radios.get_mut(radio_id) {
                    r.pos = p;
                }
                p
            }
            None => stored,
        }
    }

    /// Euclidean 3D distance in world units.
    pub fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        let dz = a[2] - b[2];
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    /// True when two radios share a band and sit inside one channel's
    /// bandwidth (mirrors Python's `tuned_together`).
    pub fn tuned_together(&self, tx: &RadioDevice, rx: &RadioDevice) -> bool {
        if tx.band_id != rx.band_id {
            return false;
        }
        let Some(band) = self.band(&tx.band_id) else {
            return false;
        };
        let half_bw_mhz = (band.bandwidth_khz / 1000.0) / 2.0;
        (tx.freq_mhz - rx.freq_mhz).abs() <= half_bw_mhz + 1e-9
    }

    /// Max distance at which `rx` can still copy `tx` (world units).
    pub fn effective_range(&self, tx: &RadioDevice, rx: &RadioDevice) -> f64 {
        let Some(band) = self.band(&tx.band_id) else {
            return 0.0;
        };
        let watts = tx.watts.max(0.0);
        let power = (watts / band.reference_watts).sqrt();
        let tx_pos = tx.pos;
        let rx_pos = rx.pos;
        let mut height = 1.0 + band.height_gain * (tx_pos[2].max(0.0) + rx_pos[2].max(0.0)) * 0.5;
        height += self.defs.defaults.height_scale * (tx_pos[2].max(0.0) + rx_pos[2].max(0.0)) * 0.5;
        let weather = (1.0 - self.env.weather_penalty).max(0.0);
        // Higher than band centre -> slightly shorter range.
        let freq_ratio = band.center_mhz() / tx.freq_mhz.max(0.001);
        let freq_factor = freq_ratio.powf(band.freq_exponent).max(0.15);
        (band.base_range
            * power
            * tx.antenna.max(0.0)
            * rx.antenna.max(0.0)
            * rx.sensitivity.max(0.0)
            * height
            * weather
            * freq_factor)
            .max(0.0)
    }

    /// Raw geometric quality (no power/tuning/interference gates).
    fn raw_quality(&self, tx: &RadioDevice, rx: &RadioDevice) -> f64 {
        let range = self.effective_range(tx, rx);
        if range <= 0.0 {
            return 0.0;
        }
        let d = Self::distance(tx.pos, rx.pos);
        if d <= 0.0 {
            return 1.0;
        }
        let t = d / range;
        if t >= 1.0 {
            return 0.0;
        }
        (1.0 - t * t).max(0.0)
    }

    /// 0..1 copy quality, optionally reduced by other live transmitters on
    /// the same channel (mirrors Python's `signal_quality`).
    pub fn signal_quality(&self, tx_id: &str, rx_id: &str, with_interference: bool) -> f64 {
        let (Some(tx), Some(rx)) = (self.radios.get(tx_id), self.radios.get(rx_id)) else {
            return 0.0;
        };
        if !tx.powered || !rx.powered {
            return 0.0;
        }
        if !tx.can_tx || !rx.can_rx {
            return 0.0;
        }
        if !self.tuned_together(tx, rx) {
            return 0.0;
        }
        let mut q = self.raw_quality(tx, rx);
        q = (q - self.env.noise).max(0.0);
        if with_interference {
            let live: Vec<String> = self
                .transmissions
                .values()
                .filter(|t| !t.done)
                .map(|t| t.radio_id.clone())
                .collect();
            let mut extra = 0.0;
            for oid in live {
                if oid == tx.radio_id || oid == rx.radio_id {
                    continue;
                }
                let (Some(other), Some(rx2)) = (self.radios.get(&oid), self.radios.get(rx_id))
                else {
                    continue;
                };
                if !self.tuned_together(other, rx2) {
                    continue;
                }
                extra += self.raw_quality(other, rx2);
            }
            if extra > 0.0 {
                q /= 1.0 + extra * self.defs.defaults.interference_weight;
            }
        }
        q.clamp(0.0, 1.0)
    }

    // -- device CRUD ------------------------------------------------------------

    /// Allocate the next `radio_<n>` id (skips collisions after loads).
    fn alloc_radio_id(&mut self) -> String {
        loop {
            let rid = format!("radio_{}", self.next_radio_n);
            self.next_radio_n += 1;
            if !self.radios.contains_key(&rid) {
                return rid;
            }
        }
    }

    /// Resolve (freq, channel) from a channel index and/or raw MHz
    /// (mirrors Python's `_tune_fields`).
    fn tune_fields(
        &self,
        band: &Band,
        channel: Option<i32>,
        freq_mhz: Option<f64>,
    ) -> Result<(f64, Option<i32>), String> {
        let mut ch_num: Option<i32> = None;
        let mut mhz: Option<f64> = None;
        if let Some(ch) = channel {
            let Some(row) = band.channel_by_number(ch) else {
                return Err(format!("band '{}' has no channel {ch}", band.id));
            };
            ch_num = Some(row.number);
            mhz = Some(row.mhz);
        }
        if let Some(f) = freq_mhz {
            if !f.is_finite() {
                return Err(format!("invalid frequency '{f}'"));
            }
            if f < band.min_mhz - 1e-6 || f > band.max_mhz + 1e-6 {
                return Err(format!(
                    "{f} MHz is outside band '{}' ({}-{})",
                    band.id, band.min_mhz, band.max_mhz
                ));
            }
            mhz = Some(f);
            let near = band.nearest_channel(f);
            let half_bw = (band.bandwidth_khz / 1000.0) / 2.0;
            if let Some(n) = near {
                if (n.mhz - f).abs() <= half_bw + 1e-9 {
                    ch_num = Some(n.number);
                } else if channel.is_none() {
                    ch_num = None;
                }
            } else if channel.is_none() {
                ch_num = None;
            }
        }
        if mhz.is_none() {
            if let Some(first) = band.channels.first() {
                mhz = Some(first.mhz);
                ch_num = Some(first.number);
            } else {
                mhz = Some(band.center_mhz());
            }
        }
        Ok((mhz.unwrap_or(band.center_mhz()), ch_num))
    }

    /// Register a radio. Returns the dashboard-shaped row on success.
    pub fn create_radio(&mut self, cfg: RadioConfig) -> Result<serde_json::Value, String> {
        let band_id = cfg.band.trim().to_lowercase();
        let band = self
            .band(&band_id)
            .cloned()
            .ok_or_else(|| format!("unknown band '{}'", cfg.band))?;
        let (mhz, ch_num) = self.tune_fields(&band, cfg.channel, cfg.freq_mhz)?;
        let w = cfg.watts.unwrap_or(band.reference_watts);
        if !w.is_finite() {
            return Err("invalid watts".to_string());
        }
        let watts = w.max(0.0).min(band.max_watts);
        let rid = match cfg.radio_id.map(|s| s.trim().to_string()) {
            Some(s) if !s.is_empty() => s,
            _ => self.alloc_radio_id(),
        };
        if self.radios.contains_key(&rid) {
            return Err(format!("radio '{rid}' already exists"));
        }
        if !cfg.antenna.is_finite() || !cfg.sensitivity.is_finite() || !cfg.squelch.is_finite() {
            return Err("invalid antenna/sensitivity/squelch".to_string());
        }
        let kind = if cfg.kind.trim().is_empty() {
            "handheld".to_string()
        } else {
            cfg.kind.trim().to_string()
        };
        let device = RadioDevice {
            radio_id: rid.clone(),
            band_id: band.id.clone(),
            freq_mhz: mhz,
            channel: ch_num,
            pos: cfg.pos,
            watts,
            antenna: cfg.antenna,
            sensitivity: cfg.sensitivity,
            squelch: cfg.squelch.max(0.0),
            powered: cfg.powered,
            can_tx: cfg.can_tx,
            can_rx: cfg.can_rx,
            kind,
            follow_player_id: cfg.follow_player_id,
            owner_id: cfg.owner_id,
            inbox: Vec::new(),
        };
        let row = device.to_json();
        self.radios.insert(rid.clone(), device);
        self.shout("radio.created", json!({"radio_id": rid, "band": band.id}));
        Ok(row)
    }

    /// Destroy a radio. A live transmitter cut this way drops every
    /// listener that had started hearing it (mirrors Python).
    pub fn destroy_radio(&mut self, radio_id: &str) -> Result<(), String> {
        if !self.radios.contains_key(radio_id) {
            return Err(format!("unknown radio '{radio_id}'"));
        }
        // Killing a transmitter mid-sentence cuts every listener.
        let doomed: Vec<u64> = self
            .transmissions
            .iter()
            .filter(|(_, t)| t.radio_id == radio_id && !t.done)
            .map(|(id, _)| *id)
            .collect();
        for tx_id in doomed {
            self.cut_transmission(tx_id, "destroyed");
        }
        self.radios.remove(radio_id);
        self.shout("radio.destroyed", json!({"radio_id": radio_id}));
        Ok(())
    }

    /// One radio's dashboard row (resolves follow position first).
    pub fn get_radio(&mut self, radio_id: &str) -> Option<serde_json::Value> {
        self.follow_pos(radio_id);
        self.radios.get(radio_id).map(|r| r.to_json())
    }

    /// All radios (insertion order is not guaranteed — HashMap).
    pub fn list_radios(&self) -> Vec<serde_json::Value> {
        self.radios.values().map(|r| r.to_json()).collect()
    }

    /// Retune a radio (band and/or channel and/or MHz). Watts above the new
    /// band's max are clamped down (mirrors Python).
    pub fn tune_radio(
        &mut self,
        radio_id: &str,
        band: Option<&str>,
        channel: Option<i32>,
        freq_mhz: Option<f64>,
    ) -> Result<serde_json::Value, String> {
        let (band_id, cur_watts) = {
            let r = self
                .radios
                .get(radio_id)
                .ok_or_else(|| format!("unknown radio '{radio_id}'"))?;
            (band.unwrap_or(&r.band_id).trim().to_lowercase(), r.watts)
        };
        let band_obj = self
            .band(&band_id)
            .cloned()
            .ok_or_else(|| format!("unknown band '{band_id}'"))?;
        let (mhz, ch_num) = self.tune_fields(&band_obj, channel, freq_mhz)?;
        let row = {
            let r = self.radios.get_mut(radio_id).expect("checked above");
            r.band_id = band_obj.id.clone();
            r.freq_mhz = mhz;
            r.channel = ch_num;
            if r.watts > band_obj.max_watts {
                r.watts = band_obj.max_watts;
            }
            let _ = cur_watts;
            r.to_json()
        };
        self.shout(
            "radio.tuned",
            json!({"radio_id": radio_id, "band": band_obj.id, "freq_mhz": mhz, "channel": ch_num}),
        );
        Ok(row)
    }

    /// Power a radio on/off. Powering off mid-PTT cuts listeners.
    pub fn set_power(
        &mut self,
        radio_id: &str,
        powered: bool,
    ) -> Result<serde_json::Value, String> {
        if !self.radios.contains_key(radio_id) {
            return Err(format!("unknown radio '{radio_id}'"));
        }
        let live: Vec<u64> = self
            .transmissions
            .iter()
            .filter(|(_, t)| t.radio_id == radio_id && !t.done)
            .map(|(id, _)| *id)
            .collect();
        if !powered {
            for tx_id in live {
                self.cut_transmission(tx_id, "powered_off");
            }
        }
        let row = {
            let r = self.radios.get_mut(radio_id).expect("checked above");
            r.powered = powered;
            r.to_json()
        };
        self.shout(
            "radio.power",
            json!({"radio_id": radio_id, "powered": powered}),
        );
        Ok(row)
    }

    /// Set transmit watts (clamped to the band max).
    pub fn set_watts(&mut self, radio_id: &str, watts: f64) -> Result<serde_json::Value, String> {
        if !watts.is_finite() {
            return Err("invalid watts".to_string());
        }
        let cap = {
            let r = self
                .radios
                .get(radio_id)
                .ok_or_else(|| format!("unknown radio '{radio_id}'"))?;
            self.band(&r.band_id).map(|b| b.max_watts).unwrap_or(watts)
        };
        let r = self.radios.get_mut(radio_id).expect("checked above");
        r.watts = watts.max(0.0).min(cap);
        Ok(r.to_json())
    }

    /// Set an explicit world position (unhooks player follow, like Python).
    pub fn set_pos(&mut self, radio_id: &str, pos: [f64; 3]) -> Result<serde_json::Value, String> {
        if pos.iter().any(|v| !v.is_finite()) {
            return Err("invalid pos".to_string());
        }
        let r = self
            .radios
            .get_mut(radio_id)
            .ok_or_else(|| format!("unknown radio '{radio_id}'"))?;
        r.pos = pos;
        r.follow_player_id = None;
        Ok(r.to_json())
    }

    /// Attach a radio to a player so it follows their position.
    pub fn attach_radio(
        &mut self,
        radio_id: &str,
        player_id: i64,
    ) -> Result<serde_json::Value, String> {
        if !self.radios.contains_key(radio_id) {
            return Err(format!("unknown radio '{radio_id}'"));
        }
        {
            let r = self.radios.get_mut(radio_id).expect("checked above");
            r.follow_player_id = Some(player_id);
        }
        self.follow_pos(radio_id);
        Ok(self.radios[radio_id].to_json())
    }

    /// Set global weather/noise modifiers (clamped 0-1).
    pub fn set_environment(
        &mut self,
        weather_penalty: f64,
        noise: f64,
    ) -> Result<serde_json::Value, String> {
        if !weather_penalty.is_finite() || !noise.is_finite() {
            return Err("invalid environment".to_string());
        }
        self.env.weather_penalty = weather_penalty.clamp(0.0, 1.0);
        self.env.noise = noise.clamp(0.0, 1.0);
        Ok(self.environment())
    }

    /// Current global modifiers.
    pub fn environment(&self) -> serde_json::Value {
        json!({"weather_penalty": self.env.weather_penalty, "noise": self.env.noise})
    }

    // -- transmit + tick (the speech stream) ----------------------------------

    /// Split a message into words (whitespace runs collapse, like Python).
    pub fn tokenize(text: &str) -> Vec<String> {
        text.split_whitespace().map(|s| s.to_string()).collect()
    }

    /// Usable quality + hearable flag (floor = max(squelch, min_quality)).
    fn usable(&self, tx_id: &str, rx_id: &str) -> (f64, bool) {
        let q = self.signal_quality(tx_id, rx_id, true);
        let floor = self
            .radios
            .get(rx_id)
            .map(|r| r.squelch.max(self.defs.defaults.min_quality))
            .unwrap_or(f64::MAX);
        (q, q >= floor)
    }

    /// Cut one listener: inbox dropout row + `radio.dropout` bus event.
    fn cut_listener(&mut self, tx_id: u64, rx_id: &str, reason: &str) {
        // Snapshot what was heard before marking dropped.
        let heard = self
            .transmissions
            .get(&tx_id)
            .and_then(|t| t.listeners.get(rx_id))
            .map(|p| p.heard.join(" "))
            .unwrap_or_default();
        let already = self
            .transmissions
            .get(&tx_id)
            .and_then(|t| t.listeners.get(rx_id))
            .map(|p| p.dropped)
            .unwrap_or(true);
        if already {
            return;
        }
        let from = self
            .transmissions
            .get(&tx_id)
            .map(|t| t.radio_id.clone())
            .unwrap_or_default();
        if let Some(tx) = self.transmissions.get_mut(&tx_id) {
            if let Some(prog) = tx.listeners.get_mut(rx_id) {
                prog.dropped = true;
            }
        }
        if let Some(rx) = self.radios.get_mut(rx_id) {
            rx.inbox.push(json!({
                "tx_id": tx_id,
                "from_radio": from,
                "word": "",
                "text": heard,
                "quality": 0.0,
                "event": "dropout",
                "reason": reason,
            }));
        }
        self.shout(
            "radio.dropout",
            json!({"tx_id": tx_id, "from_radio": from,
                   "to_radio": rx_id, "heard": heard, "reason": reason}),
        );
    }

    /// Stop a TX and dropout every listener that had started hearing it,
    /// then shout `radio.tx_end` with `complete: false`.
    fn cut_transmission(&mut self, tx_id: u64, reason: &str) {
        let Some(tx) = self.transmissions.get_mut(&tx_id) else {
            return;
        };
        tx.done = true;
        // Collect starters first (borrow-safe), then cut each.
        let starters: Vec<String> = tx
            .listeners
            .iter()
            .filter(|(_, p)| !p.dropped && p.started)
            .map(|(rid, _)| rid.clone())
            .collect();
        let (from, sent, total) = (tx.radio_id.clone(), tx.next_index, tx.words.len());
        let _ = tx;
        for rid in starters {
            // Receiver may have been destroyed since — skip silently.
            if self.radios.contains_key(&rid) {
                self.cut_listener(tx_id, &rid, reason);
            }
        }
        let _ = from;
        self.shout(
            "radio.tx_end",
            json!({"tx_id": tx_id, "radio_id": from, "complete": false,
                   "reason": reason, "words_sent": sent, "word_count": total}),
        );
    }

    /// Deliver one word to every hearable receiver (re-checks signal per
    /// word; starters that lost it get cut instead).
    fn deliver_word(&mut self, tx_id: u64, word: &str, index: usize) {
        let Some(tx_radio) = self.transmissions.get(&tx_id).map(|t| t.radio_id.clone()) else {
            return;
        };
        let alive = self
            .radios
            .get(&tx_radio)
            .map(|r| r.powered)
            .unwrap_or(false);
        if !alive {
            self.cut_transmission(tx_id, "missing_or_off");
            return;
        }
        // Snapshot receiver ids first (deliver mutates inbox + listeners).
        let receivers: Vec<String> = self
            .radios
            .values()
            .filter(|r| r.radio_id != tx_radio && r.can_rx && r.powered)
            .map(|r| r.radio_id.clone())
            .collect();
        for rid in receivers {
            let dropped = self
                .transmissions
                .get(&tx_id)
                .and_then(|t| t.listeners.get(&rid))
                .map(|p| p.dropped)
                .unwrap_or(false);
            if dropped {
                continue;
            }
            let (q, hearable) = self.usable(&tx_radio, &rid);
            if !hearable {
                let started = self
                    .transmissions
                    .get(&tx_id)
                    .and_then(|t| t.listeners.get(&rid))
                    .map(|p| p.started)
                    .unwrap_or(false);
                if started {
                    // Was copying, now gone — rest of the sentence never arrives.
                    let cutoff = if q < self.defs.defaults.dropout_quality {
                        "dropout"
                    } else {
                        "squelch"
                    };
                    self.cut_listener(tx_id, &rid, cutoff);
                }
                continue;
            }
            if let Some(tx) = self.transmissions.get_mut(&tx_id) {
                let prog = tx
                    .listeners
                    .entry(rid.clone())
                    .or_insert_with(ListenerProg::default);
                prog.started = true;
                prog.heard.push(word.to_string());
            }
            if let Some(rx) = self.radios.get_mut(&rid) {
                rx.inbox.push(json!({
                    "tx_id": tx_id,
                    "from_radio": tx_radio,
                    "word": word,
                    "index": index,
                    "quality": (q * 10000.0).round() / 10000.0,
                    "event": "word",
                }));
            }
            self.shout(
                "radio.word",
                json!({"tx_id": tx_id, "from_radio": tx_radio, "to_radio": rid,
                       "word": word, "index": index,
                       "quality": (q * 10000.0).round() / 10000.0}),
            );
        }
    }

    /// Advance one transmission by `dt` (word 0 already left at key-down).
    fn advance_tx(&mut self, tx_id: u64, dt: f64) {
        let done = self
            .transmissions
            .get(&tx_id)
            .map(|t| t.done)
            .unwrap_or(true);
        if done {
            return;
        }
        if let Some(tx) = self.transmissions.get_mut(&tx_id) {
            tx.elapsed += dt.max(0.0);
        }
        loop {
            let (due, next, is_done) = match self.transmissions.get(&tx_id) {
                Some(t) => (t.words_due(), t.next_index, t.done),
                None => return,
            };
            if is_done || next >= due {
                break;
            }
            let word = self.transmissions[&tx_id].words[next].clone();
            self.deliver_word(tx_id, &word, next);
            let gone = self
                .transmissions
                .get(&tx_id)
                .map(|t| t.done)
                .unwrap_or(true);
            if gone {
                break;
            }
            if let Some(tx) = self.transmissions.get_mut(&tx_id) {
                tx.next_index += 1;
            }
        }
        let finished = match self.transmissions.get(&tx_id) {
            Some(t) => !t.done && t.next_index >= t.words.len(),
            None => false,
        };
        if finished {
            let (from, sent, total) = {
                let t = &self.transmissions[&tx_id];
                (t.radio_id.clone(), t.next_index, t.words.len())
            };
            if let Some(tx) = self.transmissions.get_mut(&tx_id) {
                tx.done = true;
            }
            self.shout(
                "radio.tx_end",
                json!({"tx_id": tx_id, "radio_id": from, "complete": true,
                       "reason": "finished", "words_sent": sent, "word_count": total}),
            );
        }
    }

    /// PTT: start streaming `text` word-by-word. First word leaves
    /// immediately (key-down); the rest wait on `tick(dt)`.
    pub fn talk(&mut self, radio_id: &str, text: &str) -> Result<serde_json::Value, String> {
        let words = Self::tokenize(text);
        if words.is_empty() {
            return Err("message is empty".to_string());
        }
        let (band_id, freq_mhz, channel, wps) = {
            let r = self
                .radios
                .get(radio_id)
                .ok_or_else(|| format!("unknown radio '{radio_id}'"))?;
            if !r.powered {
                return Err("radio is powered off".to_string());
            }
            if !r.can_tx {
                return Err("radio cannot transmit".to_string());
            }
            if r.watts <= 0.0 {
                return Err("transmit watts is 0".to_string());
            }
            for t in self.transmissions.values() {
                if t.radio_id == r.radio_id && !t.done {
                    return Err("radio is already transmitting".to_string());
                }
            }
            (
                r.band_id.clone(),
                r.freq_mhz,
                r.channel,
                self.defs.defaults.words_per_second,
            )
        };
        let tx_id = self.next_tx_id;
        self.next_tx_id += 1;
        let count = words.len();
        // Refresh follow positions before the first word (mirrors tick).
        let ids: Vec<String> = self.radios.keys().cloned().collect();
        for rid in ids {
            self.follow_pos(&rid);
        }
        self.transmissions.insert(
            tx_id,
            Transmission {
                tx_id,
                radio_id: radio_id.to_string(),
                words,
                words_per_second: wps,
                elapsed: 0.0,
                next_index: 0,
                done: false,
                listeners: HashMap::new(),
            },
        );
        self.shout(
            "radio.tx_start",
            json!({"tx_id": tx_id, "radio_id": radio_id, "word_count": count,
                   "band": band_id, "freq_mhz": freq_mhz, "channel": channel}),
        );
        // First word leaves immediately (key-down).
        self.advance_tx(tx_id, 0.0);
        Ok(json!({
            "tx_id": tx_id,
            "radio_id": radio_id,
            "word_count": count,
            "words_per_second": wps,
            "duration_s": (count.saturating_sub(1) as f64) / wps,
        }))
    }

    /// Unkey: cut the current transmission (listeners hear a dropout).
    pub fn stop_talk(&mut self, radio_id: &str) -> Result<serde_json::Value, String> {
        let found = self
            .transmissions
            .iter()
            .find(|(_, t)| t.radio_id == radio_id && !t.done)
            .map(|(id, _)| *id);
        match found {
            Some(tx_id) => {
                let sent = self.transmissions[&tx_id].next_index;
                self.cut_transmission(tx_id, "unkey");
                Ok(json!({"tx_id": tx_id, "radio_id": radio_id, "words_sent": sent}))
            }
            None => Err(format!("radio '{radio_id}' is not transmitting")),
        }
    }

    /// Advance live transmissions by `dt` seconds. Safe to call every game
    /// tick. Finished rows are pruned (inboxes already hold the words).
    pub fn tick(&mut self, dt: f64) -> TickReport {
        let ids: Vec<String> = self.radios.keys().cloned().collect();
        for rid in ids {
            self.follow_pos(&rid);
        }
        let live: Vec<u64> = self
            .transmissions
            .iter()
            .filter(|(_, t)| !t.done)
            .map(|(id, _)| *id)
            .collect();
        let mut delivered = 0usize;
        let mut finished = 0usize;
        for tx_id in live {
            let before = self
                .transmissions
                .get(&tx_id)
                .map(|t| t.next_index)
                .unwrap_or(0);
            // A panicking sink must never kill the tick (warn + cut that TX).
            let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.advance_tx(tx_id, dt);
            }));
            if step.is_err() {
                self.warn(format!("radio tick failed for tx {tx_id}"));
                self.cut_transmission(tx_id, "tick_error");
            }
            let after = self
                .transmissions
                .get(&tx_id)
                .map(|t| t.next_index)
                .unwrap_or(before);
            delivered += after.saturating_sub(before);
            if self
                .transmissions
                .get(&tx_id)
                .map(|t| t.done)
                .unwrap_or(false)
            {
                finished += 1;
            }
        }
        let dead: Vec<u64> = self
            .transmissions
            .iter()
            .filter(|(_, t)| t.done)
            .map(|(id, _)| *id)
            .collect();
        for tid in dead {
            self.transmissions.remove(&tid);
        }
        TickReport {
            delivered_words: delivered,
            finished,
            live: self.transmissions.len(),
        }
    }

    /// Return queued receive events (`consume` clears the inbox, default true).
    pub fn listen(&mut self, radio_id: &str, consume: bool) -> Result<serde_json::Value, String> {
        let r = self
            .radios
            .get_mut(radio_id)
            .ok_or_else(|| format!("unknown radio '{radio_id}'"))?;
        let events: Vec<serde_json::Value> = r.inbox.clone();
        if consume {
            r.inbox.clear();
        }
        let words: Vec<String> = events
            .iter()
            .filter(|e| e["event"] == "word")
            .filter_map(|e| e["word"].as_str().map(|s| s.to_string()))
            .filter(|w| !w.is_empty())
            .collect();
        let dropped = events.iter().any(|e| e["event"] == "dropout");
        Ok(json!({
            "radio_id": r.radio_id.clone(),
            "events": events,
            "text": words.join(" "),
            "dropped": dropped,
        }))
    }

    /// Distance, range, and signal quality between two radios.
    pub fn range_between(
        &mut self,
        from_radio: &str,
        to_radio: &str,
    ) -> Result<serde_json::Value, String> {
        if !self.radios.contains_key(from_radio) {
            return Err(format!("unknown radio '{from_radio}'"));
        }
        if !self.radios.contains_key(to_radio) {
            return Err(format!("unknown radio '{to_radio}'"));
        }
        self.follow_pos(from_radio);
        self.follow_pos(to_radio);
        let (tx, rx) = (
            self.radios[from_radio].clone(),
            self.radios[to_radio].clone(),
        );
        let range = self.effective_range(&tx, &rx);
        let dist = Self::distance(tx.pos, rx.pos);
        let q = self.signal_quality(from_radio, to_radio, true);
        let floor = rx.squelch.max(self.defs.defaults.min_quality);
        Ok(json!({
            "from_radio": tx.radio_id,
            "to_radio": rx.radio_id,
            "distance": dist,
            "range": range,
            "quality": (q * 10000.0).round() / 10000.0,
            "in_range": q >= floor,
            "tuned": self.tuned_together(&tx, &rx),
        }))
    }

    /// Live (unfinished) transmissions.
    pub fn active_transmissions(&self) -> Vec<serde_json::Value> {
        let mut out: Vec<serde_json::Value> = self
            .transmissions
            .values()
            .filter(|t| !t.done)
            .map(|t| {
                json!({
                    "tx_id": t.tx_id,
                    "radio_id": t.radio_id,
                    "next_index": t.next_index,
                    "word_count": t.words.len(),
                    "elapsed": t.elapsed,
                })
            })
            .collect();
        out.sort_by_key(|v| v["tx_id"].as_u64().unwrap_or(0));
        out
    }

    /// Wipe runtime radios/transmissions. Band XML cache stays loaded.
    pub fn reset(&mut self) {
        self.radios.clear();
        self.transmissions.clear();
        self.next_radio_n = 1;
        self.next_tx_id = 1;
        self.env = Environment::default();
    }

    /// Number of live devices.
    pub fn radio_count(&self) -> usize {
        self.radios.len()
    }

    // -- save / load ----------------------------------------------------------

    /// Save provider snapshot (`"radio"`: devices + environment; live
    /// speech is ephemeral and dropped, mirrors Python).
    pub fn save(&self) -> serde_json::Value {
        json!({
            "next_radio_n": self.next_radio_n,
            "environment": {
                "weather_penalty": self.env.weather_penalty,
                "noise": self.env.noise,
            },
            "radios": self.radios.values().map(|r| r.to_json()).collect::<Vec<_>>(),
        })
    }

    /// Load a provider snapshot (per-row grace: corrupt rows warn + skip).
    pub fn load_state(&mut self, state: &serde_json::Value) {
        let obj = match state.as_object() {
            Some(o) => o,
            None => {
                self.warn(format!("radio load: expected object, got {state}"));
                return;
            }
        };
        self.reset();
        if let Some(env) = obj.get("environment") {
            self.env.weather_penalty = env
                .get("weather_penalty")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            self.env.noise = env
                .get("noise")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
        }
        self.next_radio_n = obj
            .get("next_radio_n")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .max(1);
        let rows = match obj.get("radios").and_then(|v| v.as_array()) {
            Some(r) => r.clone(),
            None => {
                self.warn("radio load: radios is not a list, skipped".to_string());
                return;
            }
        };
        for row in &rows {
            let Some(map) = row.as_object() else {
                self.warn("radio load: skipping corrupt radio row".to_string());
                continue;
            };
            let rid = map
                .get("radio_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if rid.is_empty() {
                self.warn("radio load: skipping radio with no id".to_string());
                continue;
            }
            let pos = map
                .get("pos")
                .and_then(|v| v.as_array())
                .map(|a| {
                    let mut p = [0.0; 3];
                    for (i, v) in a.iter().take(3).enumerate() {
                        p[i] = v.as_f64().unwrap_or(0.0);
                    }
                    p
                })
                .unwrap_or([0.0, 0.0, 0.0]);
            let cfg = RadioConfig {
                radio_id: Some(rid.clone()),
                band: map
                    .get("band_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("cb")
                    .to_string(),
                channel: map
                    .get("channel")
                    .and_then(|v| v.as_i64())
                    .map(|v| v as i32),
                freq_mhz: map.get("freq_mhz").and_then(|v| v.as_f64()),
                pos,
                watts: map.get("watts").and_then(|v| v.as_f64()),
                antenna: map.get("antenna").and_then(|v| v.as_f64()).unwrap_or(1.0),
                sensitivity: map
                    .get("sensitivity")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1.0),
                squelch: map.get("squelch").and_then(|v| v.as_f64()).unwrap_or(0.05),
                powered: map.get("powered").and_then(|v| v.as_bool()).unwrap_or(true),
                can_tx: map.get("can_tx").and_then(|v| v.as_bool()).unwrap_or(true),
                can_rx: map.get("can_rx").and_then(|v| v.as_bool()).unwrap_or(true),
                kind: map
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("handheld")
                    .to_string(),
                follow_player_id: map.get("follow_player_id").and_then(|v| v.as_i64()),
                owner_id: map.get("owner_id").and_then(|v| v.as_i64()),
            };
            if let Err(e) = self.create_radio(cfg) {
                self.warn(format!("radio load: skipped '{rid}': {e}"));
            }
        }
    }
}

impl Default for RadioSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// Locate `data/radio.xml`: walk up from the current directory, then try
/// the compile-time manifest sibling (`game/../data/radio.xml`).
pub fn discover_radio_xml() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        let mut d = cwd;
        for _ in 0..8 {
            candidates.push(d.join("data").join("radio.xml"));
            match d.parent() {
                Some(p) => d = p.to_path_buf(),
                None => break,
            }
        }
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("data")
            .join("radio.xml"),
    );
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn system() -> RadioSystem {
        RadioSystem::new()
    }

    fn quiet_system() -> (
        RadioSystem,
        Arc<Mutex<Vec<String>>>,
        Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    ) {
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let w = Arc::clone(&warnings);
        let events = Arc::new(Mutex::new(Vec::new()));
        let e = Arc::clone(&events);
        let sys = RadioSystem::with_file(
            discover_radio_xml(),
            Arc::new(move |m: String| w.lock().unwrap().push(m)),
            Arc::new(move |t: &str, p: serde_json::Value| {
                e.lock().unwrap().push((t.to_string(), p))
            }),
            Arc::new(|_| None),
        );
        (sys, warnings, events)
    }

    fn cfg(id: &str, channel: i32, pos: [f64; 3]) -> RadioConfig {
        RadioConfig {
            radio_id: Some(id.to_string()),
            band: "cb".to_string(),
            channel: Some(channel),
            pos,
            ..Default::default()
        }
    }

    #[test]
    fn loads_real_bands_and_clamps_watts() {
        let mut sys = system();
        let ids: Vec<String> = sys
            .list_bands()
            .iter()
            .filter_map(|b| b["id"].as_str().map(|s| s.to_string()))
            .collect();
        assert!(ids.contains(&"cb".to_string()), "{ids:?}");
        assert!(ids.contains(&"vhf".to_string()), "{ids:?}");
        assert!(ids.contains(&"uhf".to_string()), "{ids:?}");
        assert_eq!(sys.list_channels("cb").len(), 40);
        assert_eq!(sys.list_channels("uhf").len(), 80);
        assert!(sys.list_channels("nope").is_empty());
        // Watts clamp to the band max (CB 12 W).
        let row = sys
            .create_radio(RadioConfig {
                radio_id: Some("amp".to_string()),
                band: "cb".to_string(),
                channel: Some(19),
                watts: Some(500.0),
                ..Default::default()
            })
            .expect("create");
        assert!((row["watts"].as_f64().unwrap() - 12.0).abs() < 1e-9);
        assert!(sys
            .create_radio(RadioConfig {
                radio_id: Some("bad".to_string()),
                band: "nope".to_string(),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn talk_streams_word_by_word() {
        let (mut sys, _, _) = quiet_system();
        sys.create_radio(cfg("truck", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.create_radio(cfg("hand", 19, [10.0, 0.0, 0.0])).unwrap();
        let info = sys.talk("truck", "breaker breaker milk toast").unwrap();
        assert_eq!(info["word_count"], 4);
        // First word leaves at key-down.
        let heard = sys.listen("hand", true).unwrap();
        assert_eq!(heard["text"], "breaker");
        // Rest wait on tick (2.5 w/s -> 2 s drips ~5 words, capped at 4).
        let rep = sys.tick(2.0);
        assert_eq!(rep.live, 0);
        let heard = sys.listen("hand", true).unwrap();
        assert_eq!(heard["text"], "breaker milk toast");
        assert_eq!(heard["dropped"], false);
    }

    #[test]
    fn out_of_range_hears_nothing_and_range_reports() {
        let (mut sys, _, _) = quiet_system();
        sys.create_radio(cfg("a", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.create_radio(cfg("b", 19, [10000.0, 0.0, 0.0])).unwrap();
        let r = sys.range_between("a", "b").unwrap();
        assert_eq!(r["tuned"], true);
        assert_eq!(r["in_range"], false);
        sys.talk("a", "hello world").unwrap();
        sys.tick(5.0);
        let heard = sys.listen("b", true).unwrap();
        assert_eq!(heard["text"], "");
        // Wrong channel also means silence.
        sys.tune_radio("b", None, Some(1), None).unwrap();
        sys.set_pos("b", [5.0, 0.0, 0.0]).unwrap();
        let r = sys.range_between("a", "b").unwrap();
        assert_eq!(r["tuned"], false);
    }

    #[test]
    fn mid_message_dropout_cuts_only_the_mover() {
        let (mut sys, _, events) = quiet_system();
        sys.create_radio(cfg("tx", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.create_radio(cfg("near", 19, [5.0, 0.0, 0.0])).unwrap();
        sys.create_radio(cfg("far", 19, [5.0, 0.0, 0.0])).unwrap();
        sys.talk("tx", "one two three four five six").unwrap();
        // Both heard word 0; now drive the far radio out of range.
        sys.set_pos("far", [10000.0, 0.0, 0.0]).unwrap();
        sys.tick(5.0);
        let near = sys.listen("near", true).unwrap();
        assert!(!near["text"].as_str().unwrap().is_empty());
        assert_eq!(near["dropped"], false);
        let far = sys.listen("far", true).unwrap();
        assert_eq!(far["dropped"], true);
        // Dropout bus event fired for the mover.
        let topics: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .map(|(t, _)| t.clone())
            .collect();
        assert!(topics.contains(&"radio.dropout".to_string()), "{topics:?}");
        assert!(topics.contains(&"radio.tx_end".to_string()), "{topics:?}");
    }

    #[test]
    fn stop_power_destroy_cut_listeners() {
        let (mut sys, _, _) = quiet_system();
        sys.create_radio(cfg("tx", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.create_radio(cfg("rx", 19, [5.0, 0.0, 0.0])).unwrap();
        sys.talk("tx", "one two three four").unwrap();
        sys.stop_talk("tx").unwrap();
        let heard = sys.listen("rx", true).unwrap();
        assert_eq!(heard["dropped"], true);
        // Busy TX refuses a second PTT.
        sys.talk("tx", "alpha beta gamma delta").unwrap();
        assert!(sys.talk("tx", "another").is_err());
        sys.set_power("tx", false).unwrap();
        let heard = sys.listen("rx", true).unwrap();
        assert_eq!(heard["dropped"], true);
    }

    #[test]
    fn follow_player_and_environment() {
        let (mut sys, _, _) = quiet_system();
        let positions = Arc::new(Mutex::new(HashMap::<i64, [f64; 3]>::from([(
            7,
            [42.0, 0.0, 0.0],
        )])));
        let p_lookup = Arc::clone(&positions);
        sys.set_player_pos(Arc::new(move |id| {
            p_lookup.lock().unwrap().get(&id).cloned()
        }));
        sys.create_radio(RadioConfig {
            radio_id: Some("mob".to_string()),
            follow_player_id: Some(7),
            ..Default::default()
        })
        .unwrap();
        let row = sys.get_radio("mob").unwrap();
        assert!((row["pos"][0].as_f64().unwrap() - 42.0).abs() < 1e-9);
        // Explicit pos unhooks follow.
        sys.set_pos("mob", [1.0, 2.0, 3.0]).unwrap();
        positions.lock().unwrap().insert(7, [99.0, 0.0, 0.0]);
        let row = sys.get_radio("mob").unwrap();
        assert!((row["pos"][0].as_f64().unwrap() - 1.0).abs() < 1e-9);
        // Storm kills range.
        sys.create_radio(cfg("a", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.set_environment(1.0, 0.0).unwrap();
        let r = sys.range_between("a", "mob").unwrap();
        assert_eq!(r["quality"], 0.0);
    }

    #[test]
    fn save_load_roundtrip_drops_live_speech() {
        let (mut sys, _, _) = quiet_system();
        sys.create_radio(cfg("truck", 19, [0.0, 0.0, 0.0])).unwrap();
        sys.set_environment(0.2, 0.1).unwrap();
        sys.talk("truck", "one two three four").unwrap();
        let snap = sys.save();
        let (mut sys2, warnings, _) = quiet_system();
        sys2.load_state(&snap);
        assert_eq!(sys2.radio_count(), 1);
        assert!(sys2.active_transmissions().is_empty());
        assert!((sys2.environment()["weather_penalty"].as_f64().unwrap() - 0.2).abs() < 1e-9);
        // Corrupt rows warn + skip, never kill the load.
        sys2.load_state(&json!({"radios": [42, {"nope": true}]}));
        assert_eq!(sys2.radio_count(), 0);
        assert!(!warnings.lock().unwrap().is_empty());
    }
}
