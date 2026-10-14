//! XML value codec for the MTT save system
//! (`game/systems/engine/engine_save_codec.rs`).
//!
//! Rust port of the Python save codec
//! (`archive/game_old/core/systems/xml_codec.py`): save providers hand back
//! plain JSON-like data (`serde_json::Value` — dicts, lists, strings,
//! numbers, bools, null) and this module serializes those into XML elements
//! and back, so save files stay honest XML like everything else in `data/`.
//!
//! Format (identical to the Python side):
//!
//! ```xml
//! <system key="players" type="dict">
//!   <entry key="coins" type="int">35</entry>
//! </system>
//! <system key="vehicles" type="list">
//!   <item type="str">sim_sedan</item>
//! </system>
//! <tag type="int|float|str|bool|null">text</tag>
//! ```
//!
//! The `type` attribute is what makes this lossless — plain XML cannot tell
//! `"35"` (int) apart from `"35"` (string), so it is stated explicitly.
//! `u64` values that overflow `i64` are stored as `float` to stay
//! round-trippable; providers should prefer `i64`-range integers.

use serde_json::Value;

// ---------------------------------------------------------------------------
// Escaping
// ---------------------------------------------------------------------------

/// Escape text/attribute content for XML output.
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Unescape XML content back to plain text.
///
/// Inverse of [`xml_escape`]. Handles the five predefined entities;
/// anything else is left untouched so hand-edited saves degrade gracefully.
pub fn xml_unescape(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Parse a `key="value"` (double or single quotes) attribute from a small
/// XML tag slice. Used for the `<save ...>` header line, mirroring the
/// launcher's hand-rolled parser (`launcher/src/main.rs`).
pub fn parse_attr_str(tag: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{key}={quote}");
        if let Some(start) = tag.find(&needle) {
            let rest = &tag[start + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(xml_unescape(&rest[..end]));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Value -> XML (serialization)
// ---------------------------------------------------------------------------

/// Classify a JSON value into the codec's `type` attribute name.
fn type_name(value: &Value) -> &'static str {
    if value.is_null() {
        "null"
    } else if value.as_bool().is_some() {
        "bool"
    } else if value.as_i64().is_some() {
        "int"
    } else if value.as_u64().is_some() {
        // u64 that fits in i64 is still an int; larger ones fall to float.
        if value.as_u64().is_some_and(|n| n <= i64::MAX as u64) {
            "int"
        } else {
            "float"
        }
    } else if value.as_f64().is_some() {
        "float"
    } else if value.is_string() {
        "str"
    } else if value.is_array() {
        "list"
    } else {
        "dict"
    }
}

/// Serialize one value into an XML element string.
///
/// `tag` is the element name (`"system"`, `"entry"`, or `"item"`).
/// `key` sets the `key="..."` attribute for `<system>` / `<entry>` rows
/// (`None` for list `<item>` rows).
///
/// # Example
///
/// ```rust,ignore
/// // ignore: doctests linking `mtt_game` can't build here — Bevy ships
/// // staticlibs that rustdoc can't link (pre-existing workspace quirk).
/// use mtt_game::engine::engine_save_codec::value_to_xml;
/// use serde_json::json;
///
/// let xml = value_to_xml("system", Some("coins"), &json!({"n": 35}));
/// assert!(xml.contains("key=\"coins\""));
/// assert!(xml.contains("type=\"dict\""));
/// ```
pub fn value_to_xml(tag: &str, key: Option<&str>, value: &Value) -> String {
    let mut out = String::new();
    append_value_xml(&mut out, tag, key, value, 0);
    out
}

/// Recursive writer shared by [`value_to_xml`]. `depth` controls indentation
/// (two spaces per level, matching the Python `ET.indent` pretty-printing).
fn append_value_xml(
    out: &mut String,
    tag: &str,
    key: Option<&str>,
    value: &Value,
    depth: usize,
) {
    let pad: String = "  ".repeat(depth);
    let key_attr = match key {
        Some(k) => format!(" key=\"{}\"", xml_escape(k)),
        None => String::new(),
    };
    match value {
        Value::Null => {
            out.push_str(&format!("{pad}<{tag}{key_attr} type=\"null\" />"));
        }
        Value::Bool(b) => {
            out.push_str(&format!(
                "{pad}<{tag}{key_attr} type=\"bool\">{}</{tag}>",
                if *b { "true" } else { "false" }
            ));
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"int\">{i}</{tag}>"));
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    out.push_str(&format!("{pad}<{tag}{key_attr} type=\"int\">{u}</{tag}>"));
                } else {
                    // Beyond i64: store as float so the value stays numeric
                    // and round-trips instead of failing the load.
                    out.push_str(&format!("{pad}<{tag}{key_attr} type=\"float\">{u}</{tag}>"));
                }
            } else if let Some(f) = n.as_f64() {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"float\">{f:?}</{tag}>"));
            }
        }
        Value::String(s) => {
            out.push_str(&format!(
                "{pad}<{tag}{key_attr} type=\"str\">{}</{tag}>",
                xml_escape(s)
            ));
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"list\" />"));
            } else {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"list\">\n"));
                for item in items {
                    append_value_xml(out, "item", None, item, depth + 1);
                    out.push('\n');
                }
                out.push_str(&format!("{pad}</{tag}>"));
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"dict\" />"));
            } else {
                out.push_str(&format!("{pad}<{tag}{key_attr} type=\"dict\">\n"));
                // Sort keys for deterministic save files (nicer diffs).
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for k in keys {
                    append_value_xml(out, "entry", Some(k), &map[k], depth + 1);
                    out.push('\n');
                }
                out.push_str(&format!("{pad}</{tag}>"));
            }
        }
    }
    // Silence the helper's type classifier warning when unused elsewhere.
    let _ = type_name(value);
}

// ---------------------------------------------------------------------------
// XML -> Value (deserialization)
// ---------------------------------------------------------------------------

/// Decode one codec element (`<system>` / `<entry>` / `<item>`) back into a
/// plain value. Mirrors Python's `element_to_value`, including the
/// `ValueError` on unknown `type=` attributes (surfaced here as `Err` so the
/// caller can warn + skip that system without failing the whole load).
pub fn element_to_value(node: roxmltree::Node) -> Result<Value, String> {
    let vtype = node.attribute("type").unwrap_or("str");
    match vtype {
        "bool" => Ok(Value::Bool(
            node.text().unwrap_or("").trim().eq_ignore_ascii_case("true"),
        )),
        "int" => node
            .text()
            .unwrap_or("0")
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| {
                format!(
                    "bad int value {:?} on <{}> — save file may be corrupt",
                    node.text().unwrap_or(""),
                    node.tag_name().name()
                )
            }),
        "float" => node
            .text()
            .unwrap_or("0")
            .trim()
            .parse::<f64>()
            .map(|f| serde_json::json!(f))
            .map_err(|_| {
                format!(
                    "bad float value {:?} on <{}> — save file may be corrupt",
                    node.text().unwrap_or(""),
                    node.tag_name().name()
                )
            }),
        "null" => Ok(Value::Null),
        "str" => Ok(Value::String(xml_unescape(node.text().unwrap_or("")))),
        "dict" => {
            let mut map = serde_json::Map::new();
            for entry in node
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "entry")
            {
                let key = entry.attribute("key").unwrap_or("").to_string();
                // Unescape keys the same way values are (they were escaped
                // on write by `append_value_xml`).
                let key = xml_unescape(&key);
                map.insert(key, element_to_value(entry)?);
            }
            Ok(Value::Object(map))
        }
        "list" => {
            let mut items = Vec::new();
            for item in node
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "item")
            {
                items.push(element_to_value(item)?);
            }
            Ok(Value::Array(items))
        }
        other => Err(format!(
            "unknown type attribute '{other}' on <{}> — save file may be corrupt or from a newer version",
            node.tag_name().name()
        )),
    }
}

/// Decode a whole `<system key="...">` element, returning its key plus value.
/// Missing `key=` yields an error so the caller can warn + skip the row.
pub fn system_element_to_pair(node: roxmltree::Node) -> Result<(String, Value), String> {
    let key = node
        .attribute("key")
        .map(xml_unescape)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| {
            format!(
                "<{}> is missing key=, skipping",
                node.tag_name().name()
            )
        })?;
    Ok((key, element_to_value(node)?))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Round-trip helper: serialize then parse back through roxmltree.
    fn roundtrip(value: &Value) -> Value {
        let xml = value_to_xml("system", Some("k"), value);
        let doc = roxmltree::Document::parse(&xml).expect("codec emits valid XML");
        element_to_value(doc.root_element()).expect("codec output decodes")
    }

    #[test]
    fn roundtrips_scalars() {
        assert_eq!(roundtrip(&json!(35)), json!(35));
        assert_eq!(roundtrip(&json!(-7)), json!(-7));
        assert_eq!(roundtrip(&json!(1.5)), json!(1.5));
        assert_eq!(roundtrip(&json!(true)), json!(true));
        assert_eq!(roundtrip(&json!(false)), json!(false));
        assert_eq!(roundtrip(&json!(null)), Value::Null);
        assert_eq!(roundtrip(&json!("hi")), json!("hi"));
    }

    #[test]
    fn roundtrips_nested_structures() {
        let v = json!({
            "coins": 35,
            "name": "driver",
            "tags": ["a", 1, true, null, {"x": 1.5}],
            "nested": {"list": [1, 2], "empty_dict": {}, "empty_list": []},
        });
        assert_eq!(roundtrip(&v), v);
    }

    #[test]
    fn escapes_xml_specials_in_strings_and_keys() {
        let v = json!({"a&b": "<x> \"q\" 's'"});
        let xml = value_to_xml("system", Some("k"), &v);
        assert!(xml.contains("&amp;"), "ampersand must be escaped: {xml}");
        assert!(xml.contains("&lt;x&gt;"), "angle brackets escaped: {xml}");
        assert_eq!(roundtrip(&v), v);
    }

    #[test]
    fn unknown_type_is_an_error_not_a_panic() {
        let doc = roxmltree::Document::parse(r#"<system key="k" type="fancy">x</system>"#)
            .unwrap();
        assert!(element_to_value(doc.root_element()).is_err());
    }

    #[test]
    fn corrupt_numbers_are_errors_for_graceful_skip() {
        let doc =
            roxmltree::Document::parse(r#"<system key="k" type="int">abc</system>"#).unwrap();
        assert!(element_to_value(doc.root_element()).is_err());
        let doc =
            roxmltree::Document::parse(r#"<system key="k" type="float">abc</system>"#).unwrap();
        assert!(element_to_value(doc.root_element()).is_err());
    }

    #[test]
    fn missing_key_is_an_error() {
        let doc = roxmltree::Document::parse(r#"<system type="int">1</system>"#).unwrap();
        assert!(system_element_to_pair(doc.root_element()).is_err());
    }

    #[test]
    fn attr_parser_handles_both_quote_styles() {
        assert_eq!(
            parse_attr_str(r#"<save name="hi" />"#, "name").as_deref(),
            Some("hi")
        );
        assert_eq!(
            parse_attr_str(r#"<save name='hi' />"#, "name").as_deref(),
            Some("hi")
        );
        assert_eq!(
            parse_attr_str(r#"<save name="a &amp; b" />"#, "name").as_deref(),
            Some("a & b")
        );
        assert_eq!(parse_attr_str(r#"<save />"#, "name"), None);
    }
}
