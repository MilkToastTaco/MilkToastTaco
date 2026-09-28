//! Shared spec-block primitives (`vehicle_spec.rs`).
//!
//! Rust port of the `_parse_spec_block` / `_f` helpers repeated across the
//! Python vehicle modules (`game/core/systems/vehicles/*.py`).
//!
//! Every XML attribute block (`<physics mass_kg="1320" .../>`) becomes a
//! [`SpecMap`]: attribute names mapped to [`SpecValue`] (integer, float, or
//! kept-as-string, exactly like the Python loader). `<key>value</key>`
//! children are accepted too (same shape, future-proof).

use std::collections::HashMap;

/// One parsed spec value: integer, float, or opaque string.
#[derive(Debug, Clone, PartialEq)]
pub enum SpecValue {
    Int(i64),
    Float(f64),
    Text(String),
}

impl SpecValue {
    /// Coerce to `f64` (mirrors Python's `_f`: garbage yields `default`).
    pub fn as_f64(&self, default: f64) -> f64 {
        match self {
            SpecValue::Int(i) => *i as f64,
            SpecValue::Float(f) => *f,
            SpecValue::Text(s) => s.trim().parse::<f64>().unwrap_or(default),
        }
    }

    /// Raw string view (numbers render plainly, text as-is).
    pub fn as_str(&self) -> String {
        match self {
            SpecValue::Int(i) => i.to_string(),
            SpecValue::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() {
                    format!("{:.1}", f)
                } else {
                    f.to_string()
                }
            }
            SpecValue::Text(s) => s.clone(),
        }
    }

    /// True when the value parses as a non-zero number / non-empty text.
    pub fn as_bool(&self) -> bool {
        match self {
            SpecValue::Int(i) => *i != 0,
            SpecValue::Float(f) => *f != 0.0,
            SpecValue::Text(s) => {
                let t = s.trim().to_lowercase();
                !matches!(t.as_str(), "" | "false" | "0" | "no" | "off")
            }
        }
    }
}

/// Parse one raw attribute string the way the Python loader does:
/// integer when there is no `.`, float when it parses, else kept string.
pub fn parse_scalar(raw: &str) -> SpecValue {
    let txt = raw.trim();
    if txt.is_empty() {
        return SpecValue::Text(String::new());
    }
    if !txt.contains('.') {
        if let Ok(i) = txt.parse::<i64>() {
            return SpecValue::Int(i);
        }
    }
    if let Ok(f) = txt.parse::<f64>() {
        return SpecValue::Float(f);
    }
    SpecValue::Text(txt.to_string())
}

/// Attribute block of one subsystem (`<engine .../>`, `<physics .../>`, ...).
pub type SpecMap = HashMap<String, SpecValue>;

/// Parse an XML element's attributes + `<key>value</key>` children into a
/// [`SpecMap`]. `skip` holds child tag names to ignore (e.g. `description`).
pub fn parse_spec_element(el: roxmltree::Node, skip: &[&str]) -> SpecMap {
    let mut out = SpecMap::new();
    for attr in el.attributes() {
        out.insert(attr.name().to_string(), parse_scalar(attr.value()));
    }
    for child in el.children().filter(|n| n.is_element()) {
        let tag = child.tag_name().name().to_string();
        if tag.is_empty() || skip.iter().any(|s| *s == tag) {
            continue;
        }
        let txt = child.text().unwrap_or("").trim();
        if txt.is_empty() {
            continue;
        }
        out.insert(tag, parse_scalar(txt));
    }
    out
}

/// Float lookup with fallback (Python `_f(block.get(key, default), default)`).
pub fn get_f(map: &SpecMap, key: &str, default: f64) -> f64 {
    map.get(key).map(|v| v.as_f64(default)).unwrap_or(default)
}

/// String lookup with fallback (empty string when missing).
pub fn get_s(map: &SpecMap, key: &str, default: &str) -> String {
    map.get(key)
        .map(|v| v.as_str())
        .unwrap_or_else(|| default.to_string())
}

/// String lookup returning `None` when the key is absent.
pub fn get_opt_s(map: &SpecMap, key: &str) -> Option<String> {
    map.get(key).map(|v| v.as_str())
}

/// Clamp a float into a range (mirrors the Python clamp helpers).
pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_shapes_match_python() {
        assert_eq!(parse_scalar("12"), SpecValue::Int(12));
        assert_eq!(parse_scalar("12.5"), SpecValue::Float(12.5));
        assert_eq!(
            parse_scalar("road"),
            SpecValue::Text("road".to_string())
        );
        assert_eq!(get_f(&SpecMap::new(), "x", 3.0), 3.0);
    }
}
