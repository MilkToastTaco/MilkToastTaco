//! Map file format (`map_data`).
//!
//! Pure data + XML for the in-game Map Editor: a named map holding road
//! splines as plain control points. No Bevy here so the format stays
//! unit-testable without opening a window.
//!
//! File layout (`data/maps/<name>.xml`):
//! ```xml
//! <map name="demo" version="1">
//!   <road name="ring" closed="true">
//!     <point x="1500.0" y="0.0" />
//!   </road>
//! </map>
//! ```
//!
//! Conventions (match the rest of `data/`):
//! - World units are pixels, Y-up (same space as [`crate::roads`]).
//! - `closed="true"` loops the spline; anything else (or missing) is open.
//! - Parsing is lenient: bad `<point>` rows are skipped, unknown elements
//!   are ignored, missing names fall back to defaults. Only a broken root
//!   (`<map>`) or unparseable XML is an error.
//! - Only roads with 2+ points can be stamped by [`crate::roads`]; shorter
//!   ones are kept so the editor can show a work-in-progress road.

use bevy::prelude::*;
use std::path::{Path, PathBuf};

// Map format version written into every save. Bumped if the schema ever
// changes shape; the loader tolerates any version (unknown attrs/elements
// are ignored) so old maps keep loading.
pub const MAP_FORMAT_VERSION: u32 = 1;
// File the game stamps at startup when present (`data/maps/default.xml`).
pub const DEFAULT_MAP_FILE: &str = "default.xml";

// One editable road: control points + loop flag. `closed` roads wrap the
// Catmull-Rom spline through the last point back to the first.
#[derive(Debug, Clone, PartialEq)]
pub struct MapRoad {
    pub name: String,
    pub closed: bool,
    pub points: Vec<Vec2>,
}

impl MapRoad {
    pub fn new(name: impl Into<String>) -> Self {
        MapRoad {
            name: name.into(),
            closed: false,
            points: Vec::new(),
        }
    }
}

// One saved map: a name plus its roads in draw order.
#[derive(Debug, Clone, PartialEq)]
pub struct MapData {
    pub name: String,
    pub roads: Vec<MapRoad>,
}

impl MapData {
    pub fn new(name: impl Into<String>) -> Self {
        MapData {
            name: name.into(),
            roads: Vec::new(),
        }
    }

    // Total control points across all roads (status-bar bookkeeping).
    pub fn point_count(&self) -> usize {
        self.roads.iter().map(|r| r.points.len()).sum()
    }

    // Serialize to the `<map>` XML string (always includes the header).
    pub fn to_xml_string(&self) -> String {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<map name=\"{}\" version=\"{}\">\n",
            escape_attr(&self.name),
            MAP_FORMAT_VERSION
        ));
        for road in &self.roads {
            out.push_str(&format!(
                "  <road name=\"{}\" closed=\"{}\">\n",
                escape_attr(&road.name),
                if road.closed { "true" } else { "false" }
            ));
            for p in &road.points {
                out.push_str(&format!("    <point x=\"{}\" y=\"{}\" />\n", p.x, p.y));
            }
            out.push_str("  </road>\n");
        }
        out.push_str("</map>\n");
        out
    }

    // Parse a `<map>` document. `Err` only on unparseable XML or a wrong
    // root element; everything inside is best-effort (bad points skipped).
    pub fn from_xml_str(xml: &str) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|e| format!("bad map XML: {e}"))?;
        let root = doc.root_element();
        if root.tag_name().name() != "map" {
            return Err(format!(
                "bad map XML: root is <{}>, want <map>",
                root.tag_name().name()
            ));
        }
        let name = root
            .attribute("name")
            .unwrap_or("untitled")
            .to_string();
        let mut map = MapData::new(name);
        for road_el in root
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "road")
        {
            let road_name = road_el
                // Stable fallback so unnamed roads still list/select OK
                // (renamed below when empty).
                .attribute("name")
                .unwrap_or("road")
                .to_string();
            let closed = road_el
                .attribute("closed")
                .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
                .unwrap_or(false);
            let mut road = MapRoad {
                name: if road_name.is_empty() {
                    format!("road_{}", map.roads.len() + 1)
                } else {
                    road_name
                },
                closed,
                points: Vec::new(),
            };
            for pt in road_el
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "point")
            {
                match (pt.attribute("x"), pt.attribute("y")) {
                    (Some(xs), Some(ys)) => match (xs.parse::<f32>(), ys.parse::<f32>()) {
                        (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => {
                            road.points.push(Vec2::new(x, y));
                        }
                        // Non-numeric / infinite coords: skip the row, keep
                        // the rest of the road (one corrupt point must not
                        // eat a whole hand-drawn loop).
                        _ => continue,
                    },
                    // Missing coords: same skip policy as bad numbers.
                    _ => continue,
                }
            }
            map.roads.push(road);
        }
        Ok(map)
    }

    // Write to `path` (creates parent dirs; atomic-ish via tmp + rename so
    // a crash mid-save never leaves a half-written map behind).
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
        }
        let tmp = path.with_extension("xml.tmp");
        std::fs::write(&tmp, self.to_xml_string())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot save {}: {e}", path.display()))?;
        Ok(())
    }

    // Read + parse a map file.
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::from_xml_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Default for MapData {
    fn default() -> Self {
        MapData::new("untitled")
    }
}

// Escape the five XML attribute characters (road/map names are free text).
fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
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

// Locate the `data/maps/` dir: walk up from the CWD first (covers cargo +
// launcher spawns), then the compile-time manifest sibling
// (`game/../data/maps`, covers hand-run binaries from anywhere).
pub fn discover_maps_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        let mut d = cwd;
        for _ in 0..8 {
            candidates.push(d.join("data").join("maps"));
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
            .join("maps"),
    );
    candidates.into_iter().find(|p| p.is_dir())
}

// Path of the startup map (`data/maps/default.xml`) when the dir exists.
// The game stamps this when present and falls back to the demo oval when
// not — so a missing file is never an error, just the placeholder roads.
pub fn default_map_path() -> Option<PathBuf> {
    discover_maps_dir().map(|d| d.join(DEFAULT_MAP_FILE))
}

// Saved maps sorted by file name (for the editor load menu). Missing dir
// = empty list, never an error.
pub fn list_map_files() -> Vec<PathBuf> {
    let Some(dir) = discover_maps_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .map(|x| x.eq_ignore_ascii_case("xml"))
                .unwrap_or(false)
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod map_data_tests {
    use super::*;

    fn sample_map() -> MapData {
        MapData {
            name: "test & \"town\"".to_string(),
            roads: vec![
                MapRoad {
                    name: "main".to_string(),
                    closed: false,
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 50.5)],
                },
                MapRoad {
                    name: "ring".to_string(),
                    closed: true,
                    points: vec![
                        Vec2::new(0.0, 0.0),
                        Vec2::new(1000.0, 0.0),
                        Vec2::new(1000.0, 1000.0),
                    ],
                },
            ],
        }
    }

    #[test]
    fn roundtrip_preserves_roads_points_and_flags() {
        let map = sample_map();
        let back = MapData::from_xml_str(&map.to_xml_string()).expect("parses");
        assert_eq!(back, map);
    }

    #[test]
    fn names_survive_xml_escaping() {
        let xml = sample_map().to_xml_string();
        assert!(xml.contains("&amp;"), "ampersand escaped: {xml}");
        assert!(xml.contains("&quot;"), "quotes escaped: {xml}");
        assert_eq!(
            MapData::from_xml_str(&xml).expect("parses").name,
            "test & \"town\""
        );
    }

    #[test]
    fn closed_parses_truthy_variants() {
        for (raw, want) in [("true", true), ("True", true), ("1", true), ("false", false), ("yes", false)] {
            let xml = format!("<map><road name=\"r\" closed=\"{raw}\"><point x=\"1\" y=\"2\"/></road></map>");
        let map = MapData::from_xml_str(&xml).expect("parses");
            assert_eq!(map.roads[0].closed, want, "closed={raw}");
        }
    }

    #[test]
    fn corrupt_points_are_skipped_not_fatal() {
        let xml = "<map name=\"m\"><road name=\"r\">\
            <point x=\"1\" y=\"2\"/>\
            <point x=\"oops\" y=\"2\"/>\
            <point x=\"3\"/>\
            <point x=\"inf\" y=\"0\"/>\
            <point x=\"4\" y=\"5\"/>\
            </road></map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        assert_eq!(
            map.roads[0].points,
            vec![Vec2::new(1.0, 2.0), Vec2::new(4.0, 5.0)]
        );
    }

    #[test]
    fn wrong_root_is_an_error() {
        assert!(MapData::from_xml_str("<roads></roads>").is_err());
        assert!(MapData::from_xml_str("not xml at all <").is_err());
    }

    #[test]
    fn empty_map_roundtrips() {
        let map = MapData::new("blank");
        let back = MapData::from_xml_str(&map.to_xml_string()).expect("parses");
        assert_eq!(back, map);
        assert_eq!(back.point_count(), 0);
    }

    #[test]
    fn save_and_load_file_roundtrip() {
        let dir = std::env::temp_dir().join("mtt_map_data_test");
        let path = dir.join("roundtrip.xml");
        let _ = std::fs::remove_dir_all(&dir);
        sample_map().save_to_file(&path).expect("saves");
        // No stray tmp file left behind by the atomic save.
        assert!(!path.with_extension("xml.tmp").exists());
        let back = MapData::load_from_file(&path).expect("loads");
        assert_eq!(back, sample_map());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_repo_maps_dir() {
        // Dev checkouts always have game/../data/maps next to the manifest,
        // so this holds no matter the test CWD.
        let found = discover_maps_dir().expect("maps dir found");
        assert!(found.is_dir(), "not a dir: {}", found.display());
        assert!(found.ends_with(Path::new("data").join("maps")));
    }
}
