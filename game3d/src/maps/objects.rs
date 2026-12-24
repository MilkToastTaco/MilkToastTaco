//! Map objects: the static props a map places in its world.
//!
//! Parsed leniently from the map's objects XML (repo style: warn-and-skip
//! bad rows, never fail the whole map). Each object keeps its author-given
//! `y`, or `None` to sit on the terrain wherever it lands. `kind` is the
//! future asset hook (tree/rock/house meshes). Placements are retained in
//! map data but are not currently rendered or collidable.

use bevy::prelude::*;

/// One static thing in the world. `y` is `None` when the author left it out
/// (save code can ground-clamp those onto the terrain).
#[derive(Component, Clone, Debug)]
pub struct MapObject {
    pub id: String,
    pub kind: String,
    pub x: f32,
    pub y: Option<f32>,
    pub z: f32,
    pub yaw: f32,
    pub scale: f32,
}

/// Marker colour per object kind (placeholder until real assets land).
/// Unknown kinds get safety orange.
pub fn kind_color(kind: &str) -> Color {
    match kind.trim().to_lowercase().as_str() {
        "tree" | "pine" => Color::srgb(0.15, 0.45, 0.15),
        "rock" | "boulder" => Color::srgb(0.5, 0.5, 0.52),
        "house" | "hut" | "cabin" => Color::srgb(0.55, 0.35, 0.2),
        _ => Color::srgb(1.0, 0.55, 0.15),
    }
}

// XML-escape the tiny strings authors can type (ids/kinds).
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Serialize objects back to an objects XML document (the editor's save
/// path). Every row carries an explicit `y` (callers bake ground-clamped
/// rows first), three decimals, one row per line. Round-trips through
/// [`parse_objects_xml`].
pub fn serialize_objects(objects: &[MapObject]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<objects>\n");
    for obj in objects {
        out.push_str(&format!(
            "    <object id=\"{}\" kind=\"{}\" x=\"{:.3}\" y=\"{:.3}\" z=\"{:.3}\" yaw=\"{:.3}\" scale=\"{:.3}\" />\n",
            xml_escape(&obj.id),
            xml_escape(&obj.kind),
            obj.x,
            obj.y.unwrap_or(0.0),
            obj.z,
            obj.yaw,
            obj.scale,
        ));
    }
    out.push_str("</objects>\n");
    out
}

// Parse one f32 attribute, warning-flavoured: `None` when missing/bad.
fn num(node: &roxmltree::Node, key: &str) -> Option<f32> {
    node.attribute(key)?
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

/// Parse an objects XML document. Returns the good rows plus one warning
/// string per skipped row / structural gripe (callers log those, the game
/// keeps running on whatever parsed).
pub fn parse_objects_xml(text: &str) -> (Vec<MapObject>, Vec<String>) {
    let mut objects = Vec::new();
    let mut warnings = Vec::new();
    let doc = match roxmltree::Document::parse(text) {
        Ok(doc) => doc,
        Err(e) => {
            return (
                Vec::new(),
                vec![format!("objects.xml: bad XML ({}), no objects placed", e)],
            );
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "objects" {
        warnings.push(format!(
            "objects.xml: root is <{}>, expected <objects> (reading <object> rows anyway)",
            root.tag_name().name()
        ));
    }
    // Accept <object> rows anywhere under the root (flat file or grouped).
    let rows: Vec<roxmltree::Node> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "object")
        .collect();
    for (i, node) in rows.iter().enumerate() {
        let id = node
            .attribute("id")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| format!("object_{}", i + 1));
        let kind = node
            .attribute("kind")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "prop".to_string());
        let (Some(x), Some(z)) = (num(node, "x"), num(node, "z")) else {
            warnings.push(format!(
                "objects.xml: <object id=\"{}\"> skipped (needs numeric x + z)",
                id
            ));
            continue;
        };
        let scale = num(node, "scale").unwrap_or(1.0);
        let scale = if scale > 0.0 {
            scale
        } else {
            warnings.push(format!(
                "objects.xml: <object id=\"{}\"> bad scale (using 1.0)",
                id
            ));
            1.0
        };
        objects.push(MapObject {
            id,
            kind,
            x,
            y: num(node, "y"),
            z,
            yaw: num(node, "yaw").unwrap_or(0.0),
            scale,
        });
    }
    (objects, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Full rows parse; missing y stays missing (ground-clamp me later).
    #[test]
    fn parses_full_rows() {
        let (objects, warnings) = parse_objects_xml(
            "<objects><object id=\"rock-1\" kind=\"rock\" x=\"6\" z=\"9\" yaw=\"0.5\" scale=\"1.5\" /></objects>",
        );
        assert!(warnings.is_empty());
        assert_eq!(objects.len(), 1);
        let obj = &objects[0];
        assert_eq!(obj.id, "rock-1");
        assert_eq!(obj.kind, "rock");
        assert_eq!((obj.x, obj.z), (6.0, 9.0));
        assert_eq!(obj.y, None);
        assert_eq!((obj.yaw, obj.scale), (0.5, 1.5));
    }

    // y survives when given; bad rows are skipped with a warning each.
    #[test]
    fn keeps_y_and_skips_bad_rows() {
        let (objects, warnings) = parse_objects_xml(
            "<objects><object id=\"a\" x=\"1\" y=\"2.5\" z=\"3\" /><object id=\"b\" x=\"oops\" z=\"3\" /></objects>",
        );
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].y, Some(2.5));
        assert_eq!(warnings.len(), 1);
    }

    // Garbage XML means no objects, but still a report (never a panic).
    #[test]
    fn garbage_xml_reports() {
        let (objects, warnings) = parse_objects_xml("this is not xml <<<");
        assert!(objects.is_empty());
        assert_eq!(warnings.len(), 1);
    }

    // Kinds map to sensible markers; unknowns get orange.
    #[test]
    fn kind_colours() {
        assert_eq!(kind_color("tree"), Color::srgb(0.15, 0.45, 0.15));
        assert_eq!(kind_color("ROCK"), Color::srgb(0.5, 0.5, 0.52));
        assert_eq!(kind_color("mystery"), Color::srgb(1.0, 0.55, 0.15));
    }

    // Serialize-then-parse round-trips every field.
    #[test]
    fn serialize_roundtrips() {
        let objects = vec![
            MapObject {
                id: "a&b".to_string(),
                kind: "rock".to_string(),
                x: 1.5,
                y: Some(2.25),
                z: -3.0,
                yaw: 0.5,
                scale: 1.5,
            },
            MapObject {
                id: "floater".to_string(),
                kind: "tree".to_string(),
                x: 0.0,
                y: None,
                z: 0.0,
                yaw: 0.0,
                scale: 1.0,
            },
        ];
        let (back, warnings) = parse_objects_xml(&serialize_objects(&objects));
        assert!(warnings.is_empty());
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].id, "a&b");
        assert!((back[0].y.unwrap() - 2.25).abs() < 1e-3);
        // y-less rows bake to 0.0 on the way out (callers ground-clamp first).
        assert_eq!(back[1].y, Some(0.0));
    }
}
