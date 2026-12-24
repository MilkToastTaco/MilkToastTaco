//! Radio band definitions (`radio_defs.rs`).
//!
//! Rust port of the XML-loading half of
//! `archive/game_old/core/systems/radio.py`.
//!
//! Layout mirrored 1:1 (no `data/` changes needed):
//!
//! ```text
//! data/radio.xml   # <defaults> + <bands> (cb / vhf / uhf)
//! ```
//!
//! Semantics ported faithfully:
//! - Explicit `<channel>` rows first; `<channel_plan>` fills numbered gaps;
//!   later `<channel>` rows overlay tags (and MHz when present) — so UHF
//!   channels 1-80 come from the plan and 5/11/22/23/35 gain tags.
//! - One corrupt row warns and is skipped — it never kills the whole load.
//! - Missing file warns and keeps previous defs (caller decides).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Warning sink (mirrors the Python orchestrator warning import).
/// Never allowed to break loading logic.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync>;

/// One named/numbered frequency inside a band.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    /// Channel number as shown on the set (e.g. CB 19, VHF 16, UHF 35).
    pub number: i32,
    /// Centre frequency in MHz.
    pub mhz: f64,
    /// Usage tag (`emergency` / `highway` / `calling` / ... or empty).
    pub tag: String,
}

/// A frequency allocation (cb / vhf / uhf) plus physics knobs.
#[derive(Debug, Clone)]
pub struct Band {
    /// Lowercase id (`cb`, `vhf`, `uhf`, ...).
    pub id: String,
    /// Display name (`Citizen Band`, ...).
    pub name: String,
    /// Band edges in MHz.
    pub min_mhz: f64,
    /// Band edges in MHz.
    pub max_mhz: f64,
    /// Watts the `base_range` is quoted at (range scales with sqrt(watts/ref)).
    pub reference_watts: f64,
    /// Hard TX cap; `watts` above this is clamped on create/tune.
    pub max_watts: f64,
    /// Nominal copy distance in world units (same units as player positions).
    pub base_range: f64,
    /// Channel width in kHz; two radios copy when |df| <= half of this.
    pub bandwidth_khz: f64,
    /// Higher-than-centre frequencies lose a little range (see `freq_factor`).
    pub freq_exponent: f64,
    /// Height bonus per metre of combined antenna height (band-specific).
    pub height_gain: f64,
    /// Numbered channels, sorted ascending.
    pub channels: Vec<Channel>,
}

impl Band {
    /// Mid-band frequency in MHz.
    pub fn center_mhz(&self) -> f64 {
        (self.min_mhz + self.max_mhz) / 2.0
    }

    /// Look up one channel by number.
    pub fn channel_by_number(&self, number: i32) -> Option<&Channel> {
        self.channels.iter().find(|c| c.number == number)
    }

    /// Closest channel to a raw MHz value (for front-panel snapping).
    pub fn nearest_channel(&self, mhz: f64) -> Option<&Channel> {
        self.channels.iter().min_by(|a, b| {
            (a.mhz - mhz)
                .abs()
                .partial_cmp(&(b.mhz - mhz).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }
}

/// Speech + quality knobs from `<defaults>` (tune in XML, not code).
#[derive(Debug, Clone)]
pub struct RadioDefaults {
    /// Words dripped out per second of `tick(dt)`.
    pub words_per_second: f64,
    /// Quality below this mid-sentence reads as a `dropout` (else `squelch`).
    pub dropout_quality: f64,
    /// Floor below which a word is never delivered.
    pub min_quality: f64,
    /// How much other live transmitters on the same channel muddy quality.
    pub interference_weight: f64,
    /// Global height bonus per metre (adds to the band's own `height_gain`).
    pub height_scale: f64,
}

impl Default for RadioDefaults {
    fn default() -> Self {
        Self {
            words_per_second: 2.5,
            dropout_quality: 0.08,
            min_quality: 0.02,
            interference_weight: 0.65,
            height_scale: 0.002,
        }
    }
}

// -- small coercion helpers (mirror Python's _f / _i: garbage -> default) ---

/// Parse a float, falling back to `default` on garbage.
pub fn parse_f(raw: Option<&str>, default: f64) -> f64 {
    match raw {
        Some(s) => s.trim().parse::<f64>().unwrap_or(default),
        None => default,
    }
}

/// Parse an int (via float, so "19.0" works), falling back on garbage.
pub fn parse_i(raw: Option<&str>, default: i32) -> i32 {
    match raw {
        Some(s) => s.trim().parse::<f64>().map(|f| f as i32).unwrap_or(default),
        None => default,
    }
}

/// Child element text (e.g. `<words_per_second>2.5</...>`).
fn child_text(parent: &roxmltree::Node, name: &str, default: &str) -> String {
    for c in parent.children() {
        if c.is_element() && c.tag_name().name() == name {
            return c.text().unwrap_or(default).to_string();
        }
    }
    default.to_string()
}

// -- parsing ---------------------------------------------------------------

/// Expand `<channel_plan start_mhz step_khz count start_channel>` rows.
fn parse_channel_plan(band_el: roxmltree::Node, warn: &WarnSink) -> Vec<Channel> {
    let mut out = Vec::new();
    for c in band_el.children() {
        if !c.is_element() || c.tag_name().name() != "channel_plan" {
            continue;
        }
        let start_mhz = parse_f(c.attribute("start_mhz"), 0.0);
        let step_khz = parse_f(c.attribute("step_khz"), 12.5);
        let count = parse_i(c.attribute("count"), 0);
        let start_ch = parse_i(c.attribute("start_channel"), 1);
        if start_mhz <= 0.0 || count <= 0 {
            warn("radio.xml: skipping invalid channel_plan".to_string());
            continue;
        }
        let step_mhz = step_khz / 1000.0;
        for i in 0..count {
            out.push(Channel {
                number: start_ch + i,
                mhz: start_mhz + i as f64 * step_mhz,
                tag: String::new(),
            });
        }
    }
    out
}

/// Parse one `<band>` element (explicit channels overlay the plan).
fn parse_band(band_el: roxmltree::Node, warn: &WarnSink) -> Option<Band> {
    let band_id = band_el.attribute("id").unwrap_or("").trim().to_lowercase();
    if band_id.is_empty() {
        warn("radio.xml: band missing id, skipped".to_string());
        return None;
    }
    // Explicit channels first; channel_plan fills gaps; later <channel>
    // overlays tags (and MHz when the row carries one).
    let mut by_number: HashMap<i32, Channel> = HashMap::new();
    for ch in parse_channel_plan(band_el, warn) {
        by_number.insert(ch.number, ch);
    }
    for c in band_el.children() {
        if !c.is_element() || c.tag_name().name() != "channel" {
            continue;
        }
        let number = parse_i(c.attribute("number"), 0);
        if number <= 0 {
            warn(format!(
                "radio.xml: band '{band_id}' has a channel with no number"
            ));
            continue;
        }
        let existing = by_number.get(&number).cloned();
        let mhz_raw = c.attribute("mhz").unwrap_or("");
        let mhz = if mhz_raw.trim().is_empty() {
            existing.as_ref().map(|e| e.mhz).unwrap_or(0.0)
        } else {
            mhz_raw
                .trim()
                .parse::<f64>()
                .unwrap_or_else(|_| existing.as_ref().map(|e| e.mhz).unwrap_or(0.0))
        };
        let tag_raw = c.attribute("tag");
        let tag = tag_raw
            .map(|t| t.to_string())
            .unwrap_or_else(|| existing.as_ref().map(|e| e.tag.clone()).unwrap_or_default());
        if mhz <= 0.0 {
            warn(format!(
                "radio.xml: band '{band_id}' channel {number} missing mhz"
            ));
            continue;
        }
        by_number.insert(
            number,
            Channel {
                number,
                mhz,
                tag: tag.trim().to_string(),
            },
        );
    }
    let mut numbers: Vec<i32> = by_number.keys().cloned().collect();
    numbers.sort_unstable();
    let channels: Vec<Channel> = numbers
        .into_iter()
        .filter_map(|n| by_number.remove(&n))
        .collect();
    Some(Band {
        id: band_id.clone(),
        name: band_el
            .attribute("name")
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| band_id.clone()),
        min_mhz: parse_f(band_el.attribute("min_mhz"), 0.0),
        max_mhz: parse_f(band_el.attribute("max_mhz"), 0.0),
        reference_watts: parse_f(band_el.attribute("reference_watts"), 4.0).max(0.001),
        max_watts: parse_f(band_el.attribute("max_watts"), 4.0).max(0.001),
        base_range: parse_f(band_el.attribute("base_range"), 50.0).max(0.0),
        bandwidth_khz: parse_f(band_el.attribute("bandwidth_khz"), 10.0).max(0.001),
        freq_exponent: parse_f(band_el.attribute("freq_exponent"), 0.4),
        height_gain: parse_f(band_el.attribute("height_gain"), 0.002),
        channels,
    })
}

/// Parsed radio definitions file: speech defaults + bands keyed by id.
#[derive(Debug, Clone)]
pub struct RadioDefs {
    /// Speech/quality knobs from `<defaults>`.
    pub defaults: RadioDefaults,
    /// Bands keyed by lowercase id.
    pub bands: HashMap<String, Band>,
}

impl RadioDefs {
    /// Empty defs (used when the XML file is missing — system still builds).
    pub fn empty() -> Self {
        Self {
            defaults: RadioDefaults::default(),
            bands: HashMap::new(),
        }
    }

    /// Parse one `radio.xml` document. Warns + skips bad rows, never throws
    /// away previously loaded defs on failure (caller decides).
    pub fn parse(text: &str, warn: &WarnSink) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(text)
            .map_err(|e| format!("radio.xml: XML parse error: {e}"))?;
        let root = doc.root_element();
        let mut defaults = RadioDefaults::default();
        for c in root.children() {
            if c.is_element() && c.tag_name().name() == "defaults" {
                defaults = RadioDefaults {
                    words_per_second: child_text(&c, "words_per_second", "2.5")
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(2.5)
                        .max(0.1),
                    dropout_quality: child_text(&c, "dropout_quality", "0.08")
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(0.08),
                    min_quality: child_text(&c, "min_quality", "0.02")
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(0.02),
                    interference_weight: child_text(&c, "interference_weight", "0.65")
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(0.65),
                    height_scale: child_text(&c, "height_scale", "0.002")
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(0.002),
                };
                break;
            }
        }
        // <bands> wrapper when present, else band rows straight under root.
        let mut bands: HashMap<String, Band> = HashMap::new();
        let mut band_els = Vec::new();
        for c in root.children() {
            if !c.is_element() {
                continue;
            }
            if c.tag_name().name() == "bands" {
                for b in c.children() {
                    if b.is_element() && b.tag_name().name() == "band" {
                        band_els.push(b);
                    }
                }
            } else if c.tag_name().name() == "band" {
                band_els.push(c);
            }
        }
        for b in band_els {
            if let Some(band) = parse_band(b, warn) {
                if bands.contains_key(&band.id) {
                    warn(format!(
                        "radio.xml: duplicate band '{}', overwriting",
                        band.id
                    ));
                }
                bands.insert(band.id.clone(), band);
            }
        }
        if bands.is_empty() {
            warn("radio.xml: no bands parsed".to_string());
        }
        Ok(Self { defaults, bands })
    }

    /// Load + parse a `radio.xml` file.
    pub fn load(path: &Path, warn: &WarnSink) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("radio: could not read '{}': {e}", path.display()))?;
        Self::parse(&text, warn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn quiet() -> (WarnSink, Arc<Mutex<Vec<String>>>) {
        let w = Arc::new(Mutex::new(Vec::new()));
        let c = Arc::clone(&w);
        (Arc::new(move |m: String| c.lock().unwrap().push(m)), w)
    }

    fn real_path() -> Option<std::path::PathBuf> {
        super::super::radio_system::discover_radio_xml()
    }

    #[test]
    fn loads_real_bands() {
        let Some(path) = real_path() else {
            return;
        };
        let (warn, _) = quiet();
        let defs = RadioDefs::load(&path, &warn).expect("load radio.xml");
        let cb = defs.bands.get("cb").expect("cb band");
        assert_eq!(cb.channels.len(), 40);
        let ch19 = cb.channel_by_number(19).expect("ch19");
        assert!((ch19.mhz - 27.185).abs() < 1e-9);
        assert_eq!(ch19.tag, "highway");
        assert_eq!(cb.channel_by_number(9).unwrap().tag, "emergency");
        let uhf = defs.bands.get("uhf").expect("uhf band");
        assert_eq!(uhf.channels.len(), 80);
        // Tag overlays on plan-generated channels keep plan MHz.
        let u5 = uhf.channel_by_number(5).expect("uhf 5");
        assert_eq!(u5.tag, "emergency");
        assert!(u5.mhz > 476.0 && u5.mhz < 478.0);
        let vhf = defs.bands.get("vhf").expect("vhf band");
        assert_eq!(vhf.channel_by_number(16).unwrap().tag, "distress");
        assert!((defs.defaults.words_per_second - 2.5).abs() < 1e-9);
    }

    #[test]
    fn corrupt_rows_skipped_gracefully() {
        let (warn, warnings) = quiet();
        let xml = r#"<radio><bands>
          <band id="cb" reference_watts="4" max_watts="12" base_range="80" bandwidth_khz="10">
            <channel number="1" mhz="26.965"/>
            <channel mhz="27.0"/>
            <channel number="2"/>
          </band>
          <band/>
        </bands></radio>"#;
        let defs = RadioDefs::parse(xml, &warn).expect("parse");
        assert_eq!(defs.bands["cb"].channels.len(), 1);
        assert!(!warnings.lock().unwrap().is_empty());
    }
}
