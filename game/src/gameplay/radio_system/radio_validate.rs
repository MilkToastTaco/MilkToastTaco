//! Radio data validator (`radio_validate.rs`).
//!
//! Authoring-time checks over `data/radio.xml` (mirrors
//! `vehicle_validate.py` in spirit): bands referenced by devices must
//! exist, channels must sit inside their band, physics knobs must be sane.
//! Used by tests to enforce zero issues on the shipped data file —
//! gameplay itself stays lenient (warn + skip, never hard-fail).

use super::radio_defs::RadioDefs;
use super::radio_system::RadioSystem;

/// One authoring issue (`path` points at the offending XML row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioIssue {
    /// e.g. `band 'cb' channel 19` or `defaults`.
    pub path: String,
    /// Human-readable problem.
    pub message: String,
}

impl RadioIssue {
    fn new(path: &str, message: &str) -> Self {
        Self {
            path: path.to_string(),
            message: message.to_string(),
        }
    }
}

/// Validate parsed defs; empty vec = clean.
pub fn validate_defs(defs: &RadioDefs) -> Vec<RadioIssue> {
    let mut issues = Vec::new();
    let d = &defs.defaults;
    if !(d.words_per_second > 0.0 && d.words_per_second.is_finite()) {
        issues.push(RadioIssue::new("defaults", "words_per_second must be > 0"));
    }
    if !(0.0..=1.0).contains(&d.dropout_quality) {
        issues.push(RadioIssue::new("defaults", "dropout_quality must be 0-1"));
    }
    if !(0.0..=1.0).contains(&d.min_quality) {
        issues.push(RadioIssue::new("defaults", "min_quality must be 0-1"));
    }
    if d.min_quality > d.dropout_quality + 1e-9 {
        issues.push(RadioIssue::new(
            "defaults",
            "min_quality above dropout_quality mutes everything a dropout would keep",
        ));
    }
    if defs.bands.is_empty() {
        issues.push(RadioIssue::new("bands", "no bands defined"));
    }
    for band in defs.bands.values() {
        let base = format!("band '{}'", band.id);
        if band.min_mhz <= 0.0 || band.max_mhz <= band.min_mhz {
            issues.push(RadioIssue::new(
                &base,
                "min/max MHz must be positive with max > min",
            ));
        }
        if band.reference_watts <= 0.0 {
            issues.push(RadioIssue::new(&base, "reference_watts must be > 0"));
        }
        if band.max_watts < band.reference_watts {
            issues.push(RadioIssue::new(&base, "max_watts below reference_watts"));
        }
        if band.base_range <= 0.0 {
            issues.push(RadioIssue::new(&base, "base_range must be > 0"));
        }
        if band.bandwidth_khz <= 0.0 {
            issues.push(RadioIssue::new(&base, "bandwidth_khz must be > 0"));
        }
        if band.channels.is_empty() {
            issues.push(RadioIssue::new(&base, "band has no channels"));
        }
        let mut seen = std::collections::HashSet::new();
        for ch in &band.channels {
            let row = format!("{} channel {}", base, ch.number);
            if !seen.insert(ch.number) {
                issues.push(RadioIssue::new(&row, "duplicate channel number"));
            }
            if ch.mhz < band.min_mhz - 1e-6 || ch.mhz > band.max_mhz + 1e-6 {
                issues.push(RadioIssue::new(
                    &row,
                    &format!(
                        "{} MHz outside band {}-{}",
                        ch.mhz, band.min_mhz, band.max_mhz
                    ),
                ));
            }
        }
    }
    // Spot-check the famous channels so a bad XML edit fails loudly.
    if let Some(cb) = defs.bands.get("cb") {
        match cb.channel_by_number(19) {
            Some(ch) if (ch.mhz - 27.185).abs() < 1e-6 => {}
            _ => issues.push(RadioIssue::new(
                "band 'cb'",
                "channel 19 must be 27.185 MHz",
            )),
        }
    }
    if let Some(uhf) = defs.bands.get("uhf") {
        if uhf.channels.len() != 80 {
            issues.push(RadioIssue::new(
                "band 'uhf'",
                &format!("expected 80 channels, found {}", uhf.channels.len()),
            ));
        }
    }
    issues
}

/// Validate the live [`RadioSystem`]'s loaded defs.
pub fn validate_system(sys: &RadioSystem) -> Vec<RadioIssue> {
    validate_defs(sys.radio_defs())
}

#[cfg(test)]
mod tests {
    use super::super::radio_system::discover_radio_xml;
    use super::*;

    #[test]
    fn shipped_data_is_clean() {
        let Some(path) = discover_radio_xml() else {
            return;
        };
        let text = std::fs::read_to_string(&path).expect("read radio.xml");
        let warn: super::super::radio_defs::WarnSink = std::sync::Arc::new(|_| {});
        let defs = RadioDefs::parse(&text, &warn).expect("parse radio.xml");
        let issues = validate_defs(&defs);
        assert!(issues.is_empty(), "radio.xml issues: {issues:?}");
    }

    #[test]
    fn catches_bad_defs() {
        let warn: super::super::radio_defs::WarnSink = std::sync::Arc::new(|_| {});
        let defs = RadioDefs::parse(
            "<radio><bands><band id=\"cb\" min_mhz=\"27\" max_mhz=\"26\" \
             reference_watts=\"0\" max_watts=\"1\" base_range=\"0\" bandwidth_khz=\"0\"/>\
             </bands></radio>",
            &warn,
        )
        .expect("parse");
        assert!(!validate_defs(&defs).is_empty());
    }
}
