//! Map file format (`map_data`).
//!
//! Pure data + XML for the in-game Map Editor: a named map holding road
//! splines as plain control points, a ground base color, a terrain-paint
//! palette (solid colors for now, real textures later), and the painted
//! dabs referencing that palette, and named pickup/dropoff locations.
//! The format stays unit-testable without opening a window.
//!
//! File layout (`data/maps/<name>.xml`):
//! ```xml
//! <map name="demo" version="1">
//!   <ground color="#4B983B" />
//!   <terrain name="dirt" color="#7A5C3E" layer="0.1" />
//!   <road name="ring" closed="true" type="sealed">
//!     <point x="1500.0" y="0.0" />
//!   </road>
//!   <dab terrain="dirt" x="10.0" y="20.0" radius="80.0" />
//!   <prop kind="tree_medium_1" x="120.0" y="-40.0" scale="1.0" rotation="0.0" />
//!   <delivery_location id="yard" name="Farm Yard" type="pickup" x="250.0" y="300.0" />
//! </map>
//! ```
//!
//! Conventions (match the rest of `data/`):
//! - World units are pixels, Y-up (same space as [`crate::roads`]).
//! - `closed="true"` loops the spline; anything else (or missing) is open.
//! - `type` is the road surface (`sealed` / `gravel`); missing or unknown
//!   reads as sealed so old maps render unchanged.
//! - `rotation` on a prop is radians counter-clockwise.
//! - Props referencing an unknown `kind` are kept in the file but skipped
//!   at stamp time (a newer asset revives them).
//!
//! Conventions (match the rest of `data/`):
//! - World units are pixels, Y-up (same space as [`crate::roads`]).
//! - `closed="true"` loops the spline; anything else (or missing) is open.
//! - Colors are `#RRGGBB` hex (a missing `#` is tolerated); unparseable
//!   colors fall back to the palette/ground defaults, never an error.
//! - `layer` is the sprite Z of the painted dab: below the road Z it tints
//!   the ground under the roads, above it it paints over them (dirt on the
//!   asphalt, for example).
//! - Parsing is lenient: bad `<point>`/`<dab>`/`<terrain>` rows are
//!   skipped, unknown elements are ignored, missing names fall back to
//!   defaults. Only a broken root (`<map>`) or unparseable XML is an error.
//! - Only roads with 2+ points can be stamped by [`crate::roads`]; shorter
//!   ones are kept so the editor can show a work-in-progress road.
//! - Dabs reference palette entries by name, so recolouring (or re-layering)
//!   a terrain updates every dab painted with it, and deleting a palette
//!   entry merely hides its dabs until an entry with that name returns.

use crate::delivery_system::{DeliveryLocation, DeliveryLocationKind};
use bevy::prelude::*;
use std::path::{Path, PathBuf};

// Map format version written into every save. Bumped if the schema ever
// changes shape; the loader tolerates any version (unknown attrs/elements
// are ignored) so old maps keep loading.
pub const MAP_FORMAT_VERSION: u32 = 1;
// File the game stamps at startup when present (`data/maps/default.xml`).
pub const DEFAULT_MAP_FILE: &str = "default.xml";
// Default ground base color: fresh grass green (`#4B983B`).
pub const DEFAULT_GROUND_COLOR: [u8; 3] = [0x4B, 0x98, 0x3B];
// Default Z for a fresh terrain palette entry: above the ground dots, below
// the road tiles (see `crate::roads::ROAD_Z`), so paint tints the ground
// without covering the roads unless the user raises it.
pub const DEFAULT_TERRAIN_LAYER: f32 = 0.1;
// Hard cap for painted dabs per map (keeps saves + restamps bounded; the
// editor warns instead of growing past it).
pub const MAX_DABS: usize = 8000;

// One editable road: control points + loop flag. `closed` roads wrap the
// Catmull-Rom spline through the last point back to the first. `links`
// records endpoint connections (see [`RoadLink`]) so future AI traffic
// knows which roads actually form junctions with each other.
#[derive(Debug, Clone, PartialEq)]
pub struct MapRoad {
    pub name: String,
    pub closed: bool,
    pub kind: RoadKind,
    pub points: Vec<Vec2>,
    pub links: Vec<RoadLink>,
}

// One road connection: THIS road's control point `point` (always an end —
// 0 or the last point) is welded onto road `other` (an index into the
// map's road list). Made by dragging an endpoint onto another road in the
// Map Editor; the junction position is wherever the endpoint was left, so
// downstream graph building just honours endpoint positions
// (see `crate::road_network`).
//
// `other` is a list INDEX (not a name) on purpose: names are freely
// editable in the UI, and deleting a road remaps the indexes
// ([`shift_links_after_road_removed`]) — indexes survive renames and the
// loader drops anything that no longer resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadLink {
    pub point: usize,
    pub other: usize,
}

// Delivery offers are generated from pickup/dropoff pairs rather than saved
// as static jobs.
pub type MapDeliveryLocation = DeliveryLocation;

impl MapRoad {
    pub fn new(name: impl Into<String>) -> Self {
        MapRoad {
            name: name.into(),
            closed: false,
            kind: RoadKind::default(),
            points: Vec::new(),
            links: Vec::new(),
        }
    }

    // Drop the connection(s) attached to control point `point`. Returns
    // true when anything was removed.
    pub fn detach(&mut self, point: usize) -> bool {
        let before = self.links.len();
        self.links.retain(|link| link.point != point);
        before != self.links.len()
    }

    // True when a control point is a connectable road end (0 or last).
    // Point counts under 2 never link (a one-point road drives nowhere).
    pub fn is_endpoint(&self, point: usize) -> bool {
        self.points.len() >= 2 && (point == 0 || point + 1 == self.points.len())
    }
}

// Renumber a road's links after its control point `removed` was deleted:
// links ON the removed point drop, links AFTER it shift down. Returns how
// many links were dropped. Pure — unit-tested.
pub fn shift_point_links(road: &mut MapRoad, removed: usize) -> usize {
    let dropped = road
        .links
        .iter()
        .filter(|link| link.point == removed)
        .count();
    road.links.retain(|link| link.point != removed);
    for link in &mut road.links {
        if link.point > removed {
            link.point -= 1;
        }
    }
    dropped
}

// Drop / renumber every road's links after road index `removed` left the
// list: links pointing at it die, links pointing at later roads shift
// down. Pure — unit-tested.
pub fn shift_links_after_road_removed(roads: &mut [MapRoad], removed: usize) {
    for road in roads {
        road.links.retain(|link| link.other != removed);
        for link in &mut road.links {
            if link.other > removed {
                link.other -= 1;
            }
        }
    }
}

// Road surface type: picks the stamped texture in [`crate::roads`].
// Stored as `type="..."` on `<road>` (missing/unknown reads as sealed, so
// every old map keeps rendering exactly as before).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoadKind {
    #[default]
    Sealed,
    Gravel,
    Dirt,
}

impl RoadKind {
    // Canonical file ids (`type="gravel"`, `type="dirt"`).
    pub fn as_str(self) -> &'static str {
        match self {
            RoadKind::Sealed => "sealed",
            RoadKind::Gravel => "gravel",
            RoadKind::Dirt => "dirt",
        }
    }

    // Lenient parse: unknown/missing kinds fall back to sealed (never an
    // error — a typo must not eat a road).
    pub fn from_id(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "gravel" => RoadKind::Gravel,
            "dirt" | "dirty" => RoadKind::Dirt,
            _ => RoadKind::Sealed,
        }
    }
}

// One terrain-paint palette entry: a solid color (real textures later) plus
// the sprite Z its dabs stamp at. Dabs reference entries by `name`.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainDef {
    pub name: String,
    pub color: [u8; 3],
    pub layer: f32,
}

impl TerrainDef {
    pub fn new(name: impl Into<String>, color: [u8; 3], layer: f32) -> Self {
        TerrainDef {
            name: name.into(),
            color,
            layer,
        }
    }
}

// One painted brush dab: a disc of `radius` at `pos`, coloured/layered via
// its palette entry. Stored per-dab (not per-stroke) so strokes stay simple
// to append, undo and render.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainDab {
    pub terrain: String,
    pub pos: Vec2,
    pub radius: f32,
}

// One placed static prop: a decor sprite (tree, bush, ...) stamped from
// the registry in [`crate::props`]. `kind` is the registry id (unknown ids
// are KEPT in the file but skipped at stamp time, so future assets never
// break old maps); `scale` multiplies the registry base size; `rotation`
// is radians counter-clockwise.
#[derive(Debug, Clone, PartialEq)]
pub struct MapProp {
    pub kind: String,
    pub pos: Vec2,
    pub scale: f32,
    pub rotation: f32,
}

impl MapProp {
    pub fn new(kind: impl Into<String>, pos: Vec2) -> Self {
        MapProp {
            kind: kind.into(),
            pos,
            scale: 1.0,
            rotation: 0.0,
        }
    }
}

// Hard cap for placed props per map (keeps saves + restamps bounded; the
// editor warns instead of growing past it).
pub const MAX_PROPS: usize = 2000;
pub const MAX_DELIVERY_LOCATIONS: usize = 500;

// One saved map: a name, its ground color, its paint palette, its roads in
// draw order, its painted dabs in paint order, and its placed props.
#[derive(Debug, Clone, PartialEq)]
pub struct MapData {
    pub name: String,
    pub ground_color: [u8; 3],
    pub terrains: Vec<TerrainDef>,
    pub roads: Vec<MapRoad>,
    pub dabs: Vec<TerrainDab>,
    pub props: Vec<MapProp>,
    pub delivery_locations: Vec<MapDeliveryLocation>,
}

impl MapData {
    pub fn new(name: impl Into<String>) -> Self {
        // Fresh maps start with grass matching the ground plus a dirt for
        // roadsides — painting works with one click, no setup needed.
        MapData {
            name: name.into(),
            ground_color: DEFAULT_GROUND_COLOR,
            terrains: vec![
                TerrainDef::new("grass", DEFAULT_GROUND_COLOR, DEFAULT_TERRAIN_LAYER),
                TerrainDef::new("dirt", [0x7A, 0x5C, 0x3E], DEFAULT_TERRAIN_LAYER),
            ],
            roads: Vec::new(),
            dabs: Vec::new(),
            props: Vec::new(),
            delivery_locations: Vec::new(),
        }
    }

    // Total control points across all roads (status-bar bookkeeping).
    pub fn point_count(&self) -> usize {
        self.roads.iter().map(|r| r.points.len()).sum()
    }

    // Total painted dabs (status-bar bookkeeping).
    pub fn dab_count(&self) -> usize {
        self.dabs.len()
    }

    // Total placed props (status-bar bookkeeping).
    pub fn prop_count(&self) -> usize {
        self.props.len()
    }

    pub fn delivery_location_count(&self) -> usize {
        self.delivery_locations.len()
    }

    // Dabs painted with the named palette entry (palette UI bookkeeping).
    pub fn terrain_dab_count(&self, terrain: &str) -> usize {
        self.dabs.iter().filter(|d| d.terrain == terrain).count()
    }

    // Palette lookup by name (dabs reference entries by name).
    pub fn terrain_by_name(&self, terrain: &str) -> Option<&TerrainDef> {
        self.terrains.iter().find(|t| t.name == terrain)
    }

    // Serialize to the `<map>` XML string (always includes the header).
    pub fn to_xml_string(&self) -> String {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<map name=\"{}\" version=\"{}\">\n",
            escape_attr(&self.name),
            MAP_FORMAT_VERSION
        ));
        out.push_str(&format!(
            "  <ground color=\"{}\" />\n",
            hex_of(self.ground_color)
        ));
        for terrain in &self.terrains {
            out.push_str(&format!(
                "  <terrain name=\"{}\" color=\"{}\" layer=\"{}\" />\n",
                escape_attr(&terrain.name),
                hex_of(terrain.color),
                terrain.layer
            ));
        }
        for road in &self.roads {
            out.push_str(&format!(
                "  <road name=\"{}\" closed=\"{}\" type=\"{}\">\n",
                escape_attr(&road.name),
                if road.closed { "true" } else { "false" },
                road.kind.as_str(),
            ));
            for p in &road.points {
                out.push_str(&format!("    <point x=\"{}\" y=\"{}\" />\n", p.x, p.y));
            }
            // Endpoint connections (indexes into the road list). Written
            // AFTER the points so the file reads top-to-bottom like the
            // editor's road panel. Old builds ignore these silently —
            // unknown elements never fail the loader.
            for link in &road.links {
                out.push_str(&format!(
                    "    <link point=\"{}\" other=\"{}\" />\n",
                    link.point, link.other
                ));
            }
            out.push_str("  </road>\n");
        }
        for dab in &self.dabs {
            out.push_str(&format!(
                "  <dab terrain=\"{}\" x=\"{}\" y=\"{}\" radius=\"{}\" />\n",
                escape_attr(&dab.terrain),
                dab.pos.x,
                dab.pos.y,
                dab.radius
            ));
        }
        for prop in &self.props {
            out.push_str(&format!(
                "  <prop kind=\"{}\" x=\"{}\" y=\"{}\" scale=\"{}\" rotation=\"{}\" />\n",
                escape_attr(&prop.kind),
                prop.pos.x,
                prop.pos.y,
                prop.scale,
                prop.rotation
            ));
        }
        for location in &self.delivery_locations {
            out.push_str(&format!(
                "  <delivery_location id=\"{}\" name=\"{}\" type=\"{}\" x=\"{}\" y=\"{}\" />\n",
                escape_attr(&location.id),
                escape_attr(&location.name),
                location.kind.as_str(),
                location.pos.x,
                location.pos.y
            ));
        }
        out.push_str("</map>\n");
        out
    }

    // Parse a `<map>` document. `Err` only on unparseable XML or a wrong
    // root element; everything inside is best-effort (bad points / links /
    // dabs / palette rows skipped, unknown elements ignored).
    pub fn from_xml_str(xml: &str) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|e| format!("bad map XML: {e}"))?;
        let root = doc.root_element();
        if root.tag_name().name() != "map" {
            return Err(format!(
                "bad map XML: root is <{}>, want <map>",
                root.tag_name().name()
            ));
        }
        let name = root.attribute("name").unwrap_or("untitled").to_string();
        // Start blank (NOT `new`, which seeds a starter palette): a file
        // with no palette rows means "no palette", and the editor decides
        // what to offer — the format must round-trip exactly what is there.
        let mut map = MapData {
            name,
            ground_color: DEFAULT_GROUND_COLOR,
            terrains: Vec::new(),
            roads: Vec::new(),
            dabs: Vec::new(),
            props: Vec::new(),
            delivery_locations: Vec::new(),
        };
        for el in root.children().filter(|n| n.is_element()) {
            match el.tag_name().name() {
                "ground" => {
                    if let Some(c) = el.attribute("color").and_then(parse_hex_color) {
                        map.ground_color = c;
                    }
                }
                "terrain" => {
                    let raw = el.attribute("name").unwrap_or("terrain").to_string();
                    let tname = if raw.is_empty() {
                        format!("terrain_{}", map.terrains.len() + 1)
                    } else {
                        raw
                    };
                    let color = el
                        .attribute("color")
                        .and_then(parse_hex_color)
                        .unwrap_or(DEFAULT_GROUND_COLOR);
                    let layer = el
                        .attribute("layer")
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|v| v.is_finite())
                        .unwrap_or(DEFAULT_TERRAIN_LAYER);
                    map.terrains.push(TerrainDef::new(tname, color, layer));
                }
                "road" => {
                    let road_name = el
                        // Stable fallback so unnamed roads still list/select
                        // OK (renamed below when empty).
                        .attribute("name")
                        .unwrap_or("road")
                        .to_string();
                    let closed = el
                        .attribute("closed")
                        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
                        .unwrap_or(false);
                    // Missing/unknown types read as sealed: every pre-types
                    // map renders exactly as it used to.
                    let kind = el
                        .attribute("type")
                        .map(RoadKind::from_id)
                        .unwrap_or_default();
                    let mut road = MapRoad {
                        name: if road_name.is_empty() {
                            format!("road_{}", map.roads.len() + 1)
                        } else {
                            road_name
                        },
                        closed,
                        kind,
                        points: Vec::new(),
                        links: Vec::new(),
                    };
                    for pt in el
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "point")
                    {
                        match (pt.attribute("x"), pt.attribute("y")) {
                            (Some(xs), Some(ys)) => match (xs.parse::<f32>(), ys.parse::<f32>()) {
                                (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => {
                                    road.points.push(Vec2::new(x, y));
                                }
                                // Non-numeric / infinite coords: skip the row,
                                // keep the rest of the road (one corrupt point
                                // must not eat a whole hand-drawn loop).
                                _ => continue,
                            },
                            // Missing coords: same skip policy as bad numbers.
                            _ => continue,
                        }
                    }
                    // Connections (`<link point other>`) forward-reference
                    // roads LATER in the file, so they are stored raw and
                    // validated once the whole document is parsed (see
                    // `sanitize_links` right after the element loop).
                    for link in el
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "link")
                    {
                        let (Some(ps), Some(os)) =
                            (link.attribute("point"), link.attribute("other"))
                        else {
                            continue;
                        };
                        let (Ok(point), Ok(other)) =
                            (ps.trim().parse::<usize>(), os.trim().parse::<usize>())
                        else {
                            continue;
                        };
                        road.links.push(RoadLink { point, other });
                    }
                    map.roads.push(road);
                }
                "dab" => {
                    // Orphaned dabs (palette entry missing) are KEPT: re-adding
                    // an entry with that name revives them.
                    match (
                        el.attribute("terrain"),
                        el.attribute("x"),
                        el.attribute("y"),
                        el.attribute("radius"),
                    ) {
                        (Some(t), Some(xs), Some(ys), Some(rs)) => {
                            match (xs.parse::<f32>(), ys.parse::<f32>(), rs.parse::<f32>()) {
                                (Ok(x), Ok(y), Ok(r))
                                    if x.is_finite()
                                        && y.is_finite()
                                        && r.is_finite()
                                        && r > 0.0 =>
                                {
                                    map.dabs.push(TerrainDab {
                                        terrain: t.to_string(),
                                        pos: Vec2::new(x, y),
                                        radius: r,
                                    });
                                }
                                _ => continue,
                            }
                        }
                        _ => continue,
                    }
                }
                "prop" => {
                    // Unknown kinds are KEPT (a newer asset revives them);
                    // corrupt rows are skipped like bad points/dabs.
                    match (el.attribute("kind"), el.attribute("x"), el.attribute("y")) {
                        (Some(k), Some(xs), Some(ys)) => {
                            match (xs.parse::<f32>(), ys.parse::<f32>()) {
                                (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => {
                                    let scale = el
                                        .attribute("scale")
                                        .and_then(|v| v.parse::<f32>().ok())
                                        .filter(|v| v.is_finite() && *v > 0.0)
                                        .unwrap_or(1.0);
                                    let rotation = el
                                        .attribute("rotation")
                                        .and_then(|v| v.parse::<f32>().ok())
                                        .filter(|v| v.is_finite())
                                        .unwrap_or(0.0);
                                    map.props.push(MapProp {
                                        kind: if k.is_empty() {
                                            format!("prop_{}", map.props.len() + 1)
                                        } else {
                                            k.to_string()
                                        },
                                        pos: Vec2::new(x, y),
                                        scale,
                                        rotation,
                                    });
                                }
                                _ => continue,
                            }
                        }
                        _ => continue,
                    }
                }
                "delivery_location" => {
                    if map.delivery_locations.len() >= MAX_DELIVERY_LOCATIONS {
                        continue;
                    }
                    let (Some(xs), Some(ys)) = (el.attribute("x"), el.attribute("y")) else {
                        continue;
                    };
                    let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
                        continue;
                    };
                    if !x.is_finite() || !y.is_finite() {
                        continue;
                    }
                    let index = map.delivery_locations.len() + 1;
                    let requested_id = el
                        .attribute("id")
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("location_{index}"));
                    let id = if map
                        .delivery_locations
                        .iter()
                        .any(|location| location.id == requested_id)
                    {
                        let mut suffix = index;
                        let unique_id = loop {
                            let candidate = format!("location_{suffix}");
                            if !map
                                .delivery_locations
                                .iter()
                                .any(|location| location.id == candidate)
                                && candidate != requested_id
                            {
                                break candidate;
                            }
                            suffix += 1;
                        };
                        bevy::log::warn!(
                            "map: duplicate delivery location id '{requested_id}', using '{unique_id}'"
                        );
                        unique_id
                    } else {
                        requested_id
                    };
                    let name = el
                        .attribute("name")
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("Location {index}"));
                    let kind = el
                        .attribute("type")
                        .map(DeliveryLocationKind::from_id)
                        .unwrap_or_default();
                    map.delivery_locations.push(DeliveryLocation::new(
                        id,
                        name,
                        kind,
                        Vec2::new(x, y),
                    ));
                }
                _ => continue,
            }
        }
        // Connections forward-reference the road list, so they can only be
        // validated once ALL roads (and their point counts) are known.
        sanitize_links(&mut map);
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
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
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

// `#RRGGBB` (leading `#` optional, case-insensitive) → `[r, g, b]`.
// Anything else is `None` (callers fall back, never error).
fn parse_hex_color(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

// `[r, g, b]` → `#RRGGBB` for the `color="..."` attributes.
fn hex_of(color: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2])
}

// Loader hygiene for `<link>` rows, run once the full road list is known:
// drop links that can never form a junction — pointing at their own road,
// out of range (a hand-edited typo / a link to a deleted road), or attached
// to a non-endpoint point (only road ENDS connect). Lenient like every
// other row here: quietly skipped, never fatal.
fn sanitize_links(map: &mut MapData) {
    let road_count = map.roads.len();
    for (ri, road) in map.roads.iter_mut().enumerate() {
        // Hoisted (the retain closure below borrows `road.links` mutably).
        let point_count = road.points.len();
        road.links.retain(|link| {
            link.other < road_count
                && link.other != ri
                && point_count >= 2
                && (link.point == 0 || link.point + 1 == point_count)
        });
    }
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

// Ground base color the game actually shows: `default.xml` when it loads,
// else the default green. Missing/unreadable file = default, never an error.
pub fn active_ground_color() -> [u8; 3] {
    if let Some(path) = default_map_path() {
        if path.is_file() {
            match MapData::load_from_file(&path) {
                Ok(map) => return map.ground_color,
                Err(e) => {
                    bevy::log::warn!("ground: {e}, using default green");
                }
            }
        }
    }
    DEFAULT_GROUND_COLOR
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
            ground_color: [0x4B, 0x98, 0x3B],
            terrains: vec![
                TerrainDef::new("grass", [0x4B, 0x98, 0x3B], 0.1),
                TerrainDef::new("dirt & dust", [0x7A, 0x5C, 0x3E], 0.5),
            ],
            roads: vec![
                MapRoad {
                    name: "main".to_string(),
                    closed: false,
                    kind: RoadKind::Sealed,
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 50.5)],
                    links: Vec::new(),
                },
                MapRoad {
                    name: "ring".to_string(),
                    closed: true,
                    kind: RoadKind::Gravel,
                    points: vec![
                        Vec2::new(0.0, 0.0),
                        Vec2::new(1000.0, 0.0),
                        Vec2::new(1000.0, 1000.0),
                    ],
                    links: vec![RoadLink { point: 0, other: 0 }],
                },
            ],
            dabs: vec![
                TerrainDab {
                    terrain: "dirt & dust".to_string(),
                    pos: Vec2::new(10.0, 20.0),
                    radius: 80.0,
                },
                TerrainDab {
                    terrain: "ghost".to_string(),
                    pos: Vec2::new(-5.0, 0.0),
                    radius: 40.0,
                },
            ],
            props: vec![
                MapProp {
                    kind: "tree_medium_1".to_string(),
                    pos: Vec2::new(120.0, -40.0),
                    scale: 1.0,
                    rotation: 0.0,
                },
                MapProp {
                    kind: "future_prop".to_string(),
                    pos: Vec2::new(0.0, 0.0),
                    scale: 2.0,
                    rotation: 1.0,
                },
            ],
            delivery_locations: vec![
                DeliveryLocation::new(
                    "yard&1",
                    "Main \"yard\"",
                    DeliveryLocationKind::Pickup,
                    Vec2::new(30.0, -40.0),
                ),
                DeliveryLocation::new(
                    "shop",
                    "Shop",
                    DeliveryLocationKind::Dropoff,
                    Vec2::new(400.0, 100.0),
                ),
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
    fn legacy_maps_load_without_delivery_locations() {
        let map =
            MapData::from_xml_str("<map name=\"old\"><prop kind=\"tree\" x=\"0\" y=\"0\" /></map>")
                .expect("legacy map parses");
        assert!(map.delivery_locations.is_empty());
    }

    #[test]
    fn delivery_locations_roundtrip_and_skip_bad_coordinates() {
        let mut map = MapData::new("deliveries");
        map.delivery_locations.push(DeliveryLocation::new(
            "yard&1",
            "Main \"yard\"",
            DeliveryLocationKind::Pickup,
            Vec2::new(10.0, 20.0),
        ));
        let xml = map.to_xml_string();
        assert!(xml.contains("yard&amp;1"));
        assert!(xml.contains("Main &quot;yard&quot;"));
        assert_eq!(
            MapData::from_xml_str(&xml)
                .expect("roundtrip")
                .delivery_locations,
            map.delivery_locations
        );

        let bad =
            MapData::from_xml_str("<map><delivery_location id=\"bad\" x=\"NaN\" y=\"0\" /></map>")
                .expect("bad row is skipped");
        assert!(bad.delivery_locations.is_empty());
    }

    #[test]
    fn duplicate_delivery_ids_are_made_unique() {
        let map = MapData::from_xml_str(
            "<map><delivery_location id=\"same\" x=\"0\" y=\"0\" />\
             <delivery_location id=\"same\" x=\"1\" y=\"1\" /></map>",
        )
        .expect("map parses");
        assert_eq!(map.delivery_locations.len(), 2);
        assert_ne!(map.delivery_locations[0].id, map.delivery_locations[1].id);
    }

    #[test]
    fn closed_parses_truthy_variants() {
        for (raw, want) in [
            ("true", true),
            ("True", true),
            ("1", true),
            ("false", false),
            ("yes", false),
        ] {
            let xml = format!(
                "<map><road name=\"r\" closed=\"{raw}\"><point x=\"1\" y=\"2\"/></road></map>"
            );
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
    fn road_links_roundtrip_and_forward_reference() {
        // "bridge" is declared BEFORE the road it connects to: indexes are
        // order-independent, the loader resolves after the whole file.
        let xml = "<map name=\"m\">\
            <road name=\"bridge\" closed=\"false\" type=\"sealed\">\
              <point x=\"0\" y=\"0\"/>\
              <point x=\"100\" y=\"0\"/>\
              <link point=\"1\" other=\"1\" />\
            </road>\
            <road name=\"main\" closed=\"false\" type=\"gravel\">\
              <point x=\"50\" y=\"-50\"/>\
              <point x=\"50\" y=\"50\"/>\
              <link point=\"0\" other=\"0\" />\
            </road></map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        assert_eq!(map.roads[0].links, vec![RoadLink { point: 1, other: 1 }]);
        assert_eq!(map.roads[1].links, vec![RoadLink { point: 0, other: 0 }]);
        // And what loads round-trips back out unchanged.
        let back = MapData::from_xml_str(&map.to_xml_string()).expect("roundtrip");
        assert_eq!(back.roads, map.roads);
    }

    #[test]
    fn bogus_links_are_dropped_never_fatal() {
        let xml = "<map name=\"m\">\
            <road name=\"a\"><point x=\"0\" y=\"0\"/><point x=\"10\" y=\"0\"/>\
              <link point=\"5\" other=\"1\" />\
              <link point=\"oops\" other=\"1\" />\
              <link other=\"1\" />\
              <link point=\"0\" other=\"weird\" />\
              <link point=\"0\" other=\"-1\" />\
              <link point=\"0\" other=\"1\" />\
              <link point=\"0\" other=\"0\" />\
            </road>\
            <road name=\"b\"><point x=\"0\" y=\"9\"/><point x=\"10\" y=\"9\"/></road>\
            <road name=\"one\"><point x=\"4\" y=\"4\"/></road>\
            </map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        // Only the reachable, endpoint-based, non-self link survives.
        assert_eq!(map.roads[0].links, vec![RoadLink { point: 0, other: 1 }]);
        assert!(map.roads[1].links.is_empty());
    }

    #[test]
    fn shift_point_links_drops_and_renumbers() {
        let mut road = MapRoad::new("a");
        road.points = vec![Vec2::ZERO, Vec2::new(1.0, 0.0), Vec2::new(2.0, 0.0)];
        road.links = vec![
            RoadLink { point: 0, other: 1 },
            RoadLink { point: 1, other: 2 }, // interior point, will shift
            RoadLink { point: 2, other: 3 },
        ];
        // Deleting point 1 drops the link on it and renumbers point 2 → 1.
        let dropped = shift_point_links(&mut road, 1);
        assert_eq!(dropped, 1);
        assert_eq!(
            road.links,
            vec![
                RoadLink { point: 0, other: 1 },
                RoadLink { point: 1, other: 3 }
            ]
        );
        // Deleting the LAST point drops its link too (end-only links).
        shift_point_links(&mut road, 1);
        assert_eq!(road.links, vec![RoadLink { point: 0, other: 1 }]);
    }

    #[test]
    fn shift_links_after_road_removed_keeps_the_rest_ranged() {
        let mut roads = vec![
            MapRoad::new("lone"),   // index 0
            MapRoad::new("pair_a"), // index 1
            MapRoad::new("pair_b"), // index 2
        ];
        roads[0].points = vec![Vec2::ZERO, Vec2::new(1.0, 0.0)];
        roads[1].points = vec![Vec2::ZERO, Vec2::new(1.0, 0.0)];
        roads[2].points = vec![Vec2::ZERO, Vec2::new(1.0, 0.0)];
        roads[0].links = vec![RoadLink { point: 1, other: 2 }];
        roads[1].links = vec![RoadLink { point: 0, other: 0 }];
        // Deleting road 1 ("pair_a") — removal first, exactly how the
        // editor does it: lone's link shifts down (2→1, "pair_b" is index
        // 1 now), and pair_a's back-link disappears with its owner.
        roads.remove(1);
        shift_links_after_road_removed(&mut roads, 1);
        assert_eq!(roads.len(), 2);
        assert_eq!(roads[0].links, vec![RoadLink { point: 1, other: 1 }]);
        // Removing the road a link POINTS at drops that link too.
        roads.remove(1);
        shift_links_after_road_removed(&mut roads, 1);
        assert!(roads[0].links.is_empty());
    }

    #[test]
    fn wrong_root_is_an_error() {
        assert!(MapData::from_xml_str("<roads></roads>").is_err());
        assert!(MapData::from_xml_str("not xml at all <").is_err());
    }

    #[test]
    fn hex_colors_parse_leniently() {
        assert_eq!(parse_hex_color("#4B983B"), Some([0x4B, 0x98, 0x3B]));
        assert_eq!(parse_hex_color("4b983b"), Some([0x4B, 0x98, 0x3B]));
        assert_eq!(parse_hex_color("#4B983B"), parse_hex_color("4b983b"));
        assert_eq!(hex_of([0x4B, 0x98, 0x3B]), "#4B983B");
        assert_eq!(parse_hex_color("#FFF"), None);
        assert_eq!(parse_hex_color("not a color"), None);
        assert_eq!(parse_hex_color("#GGGGGG"), None);
        assert_eq!(parse_hex_color(""), None);
    }

    #[test]
    fn missing_ground_and_palette_fall_back() {
        // Old files (roads only) load with the default green + empty palette.
        let map = MapData::from_xml_str(
            "<map name=\"old\"><road name=\"r\"><point x=\"1\" y=\"2\"/></road></map>",
        )
        .expect("parses");
        assert_eq!(map.ground_color, DEFAULT_GROUND_COLOR);
        assert!(map.terrains.is_empty());
        assert!(map.dabs.is_empty());
        assert_eq!(map.roads.len(), 1);
    }

    #[test]
    fn corrupt_terrain_rows_are_skipped_not_fatal() {
        let xml = "<map name=\"m\">\
            <ground color=\"bogus\" />\
            <terrain name=\"ok\" color=\"#112233\" layer=\"0.3\" />\
            <terrain name=\"bad-color\" color=\"nope\" />\
            <terrain name=\"bad-layer\" color=\"#112233\" layer=\"inf\" />\
            <terrain name=\"\" color=\"#112233\" />\
            <dab terrain=\"ok\" x=\"1\" y=\"2\" radius=\"10\" />\
            <dab terrain=\"ok\" x=\"oops\" y=\"2\" radius=\"10\" />\
            <dab terrain=\"ok\" x=\"1\" y=\"2\" radius=\"-5\" />\
            <dab terrain=\"ok\" x=\"1\" y=\"2\" />\
            <dab x=\"1\" y=\"2\" radius=\"10\" />\
            </map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        // Bad ground color keeps the default green.
        assert_eq!(map.ground_color, DEFAULT_GROUND_COLOR);
        // bad-color falls back to green, bad-layer to the default layer,
        // empty name gets a stable fallback — none of them kill the load.
        assert_eq!(map.terrains.len(), 4);
        assert_eq!(
            map.terrains[0],
            TerrainDef::new("ok", [0x11, 0x22, 0x33], 0.3)
        );
        assert_eq!(map.terrains[1].color, DEFAULT_GROUND_COLOR);
        assert_eq!(map.terrains[2].layer, DEFAULT_TERRAIN_LAYER);
        assert_eq!(map.terrains[3].name, "terrain_4");
        // Exactly one good dab survives.
        assert_eq!(map.dabs.len(), 1);
        assert_eq!(map.dabs[0].pos, Vec2::new(1.0, 2.0));
    }

    #[test]
    fn new_maps_seed_a_starter_palette() {
        let map = MapData::new("blank");
        assert_eq!(map.ground_color, DEFAULT_GROUND_COLOR);
        assert!(map.terrain_by_name("grass").is_some());
        assert!(map.terrain_by_name("dirt").is_some());
        assert_eq!(map.dab_count(), 0);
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

    #[test]
    fn road_kinds_parse_leniently_and_default_to_sealed() {
        assert_eq!(RoadKind::from_id("gravel"), RoadKind::Gravel);
        assert_eq!(RoadKind::from_id("GRAVEL"), RoadKind::Gravel);
        assert_eq!(RoadKind::from_id("sealed"), RoadKind::Sealed);
        assert_eq!(RoadKind::from_id("dirt"), RoadKind::Dirt);
        assert_eq!(RoadKind::from_id("DIRTY"), RoadKind::Dirt);
        assert_eq!(RoadKind::from_id("cobble"), RoadKind::Sealed);
        assert_eq!(RoadKind::from_id(""), RoadKind::Sealed);
        assert_eq!(RoadKind::default(), RoadKind::Sealed);
        assert_eq!(RoadKind::Gravel.as_str(), "gravel");
        assert_eq!(RoadKind::Dirt.as_str(), "dirt");
        // Old files without `type` load as sealed.
        let map = MapData::from_xml_str(
            "<map name=\"old\"><road name=\"r\"><point x=\"1\" y=\"2\"/></road></map>",
        )
        .expect("parses");
        assert_eq!(map.roads[0].kind, RoadKind::Sealed);
        // Explicit gravel round-trips.
        let xml = "<map name=\"m\"><road name=\"g\" type=\"gravel\"><point x=\"1\" y=\"2\"/></road></map>";
        let back = MapData::from_xml_str(xml).expect("parses");
        assert_eq!(back.roads[0].kind, RoadKind::Gravel);
        assert!(back.to_xml_string().contains("type=\"gravel\""));
    }

    #[test]
    fn corrupt_props_are_skipped_not_fatal() {
        let xml = "<map name=\"m\">\
            <prop kind=\"tree_medium_1\" x=\"1\" y=\"2\" scale=\"1.5\" rotation=\"0.5\" />\
            <prop kind=\"bush_medium_1\" x=\"oops\" y=\"2\" />\
            <prop kind=\"tree_medium_1\" x=\"3\" />\
            <prop kind=\"tree_medium_1\" x=\"inf\" y=\"0\" />\
            <prop kind=\"tree_medium_1\" x=\"4\" y=\"5\" scale=\"-2\" />\
            <prop x=\"6\" y=\"7\" />\
            </map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        // Good row keeps its transform; bad scale falls back to 1.0.
        assert_eq!(map.props.len(), 2);
        assert_eq!(map.props[0].kind, "tree_medium_1");
        assert_eq!(map.props[0].pos, Vec2::new(1.0, 2.0));
        assert_eq!(map.props[0].scale, 1.5);
        assert_eq!(map.props[1].pos, Vec2::new(4.0, 5.0));
        assert_eq!(map.props[1].scale, 1.0);
    }

    #[test]
    fn unknown_prop_kinds_are_kept() {
        // A prop from a newer asset pack survives the round trip (the
        // renderer skips it until the asset exists).
        let xml = "<map name=\"m\"><prop kind=\"mega_tree_9000\" x=\"1\" y=\"2\" /></map>";
        let map = MapData::from_xml_str(xml).expect("parses");
        assert_eq!(map.props.len(), 1);
        let back = MapData::from_xml_str(&map.to_xml_string()).expect("parses");
        assert_eq!(back, map);
    }
}
