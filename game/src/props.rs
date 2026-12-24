//! Static map props (`props`).
//!
//! Decor + obstacle sprites placed with the Map Editor's Props tool and
//! saved on the map (`<prop kind="..." x="..." y="..." scale="..."
//! rotation="..." />`). The placeable registry lives in data-driven
//! `data/props.xml` — one `<prop>` row per kind with its art path, base
//! display size, collision shape, who it blocks, shadow + Z layer (see
//! `data/props.xml` header for the full attribute table). Adding a prop is
//! one PNG under `assets/` + one XML row, no code changes.
//!
//! Parsing is lenient (same rule as maps/vehicles): bad rows warn + skip,
//! a missing/unreadable file falls back to the built-in tree + bush so the
//! game never breaks. Unknown map `kind`s are kept in the file but skipped
//! at stamp time (a newer catalog revives them).
//!
//! Restamp discipline (same as roads/terrain): base [`PropTile`] entities
//! are stamped at startup / editor-close / hot reload from `default.xml`;
//! the editor's live [`PreviewPropTile`] layer replaces them while editing.
//! The two layers are never visible together. Only the base layer collides
//! (see `crate::collision` — previews never block).

use crate::map_data::MapProp;
use crate::scene::resolve_assets_dir;
use bevy::prelude::*;
use std::path::{Path, PathBuf};

// Fallback sprite Z when a catalog row states none. Roads sit ~0.25, the
// truck at 2.0, the walker at 3.0 — props float between roads and truck.
pub const PROP_Z: f32 = 1.5;
// Default registry id offered by the Props tool (also the fallback when a
// saved selection names something unknown).
pub const DEFAULT_PROP_KIND: &str = "tree_medium_1";
// Catalog file (under `data/`). Single file on purpose: props are tiny rows,
// and one alphabetized file beats a directory of 7-line XMLs.
pub const PROPS_FILE: &str = "props.xml";

// Collider shape in prop-local unscaled px (the map placement `scale`
// multiplies radius/extents/offsets; `rotation` spins the offset + rect).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PropCollision {
    /// Pure decor: never blocks (the safe default).
    #[default]
    None,
    /// Solid disc: `radius` px, centered on `offset` from the sprite center.
    Circle { radius: f32, offset: Vec2 },
    /// Solid box: `size` is the FULL width/height in px, centered on
    /// `offset`. Follows the placement rotation (garden beds stay solid
    /// when spun).
    Rect { size: Vec2, offset: Vec2 },
}

impl PropCollision {
    /// True when this shape can ever block movement.
    pub fn is_solid_shape(&self) -> bool {
        !matches!(self, PropCollision::None)
    }
}

// One catalog row: placeable id, art path (under the root `assets/` dir),
// base display size in px (the map's `scale` multiplies it), collider,
// who it stops, night shadow + sprite layer.
#[derive(Debug, Clone, PartialEq)]
pub struct PropDef {
    pub id: String,
    pub label: String,
    pub asset: String,
    pub size: Vec2,
    pub collision: PropCollision,
    /// Master switch: false stamps art only (decals like road arrows).
    pub solid: bool,
    /// Stop the driven vehicle (car/truck aliases accepted in XML).
    pub blocks_vehicle: bool,
    /// Stop the on-foot walker (player/foot aliases accepted in XML).
    pub blocks_walk: bool,
    /// Night-lighting shadow circle radius in px (0 = no shadow).
    pub occluder_radius: f32,
    /// Sprite Z layer.
    pub z: f32,
}

impl PropDef {
    /// True when this prop places a real collider in the world.
    pub fn blocks_anything(&self) -> bool {
        self.solid && self.collision.is_solid_shape() && (self.blocks_vehicle || self.blocks_walk)
    }
}

// Full placeable catalog, sorted by id for a stable editor picker order.
#[derive(Resource, Debug, Clone, Default)]
pub struct PropCatalog {
    pub entries: Vec<PropDef>,
}

impl PropCatalog {
    pub fn get(&self, id: &str) -> Option<&PropDef> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn ids(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.id.clone()).collect()
    }

    /// Lenient parse of a `<props>` document. `Err` only on unparseable XML
    /// or a wrong root; bad rows warn + skip (one corrupt prop must never
    /// eat the whole catalog). Duplicates: first wins, later ones warn.
    pub fn from_xml_str(xml: &str) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|e| format!("bad props XML: {e}"))?;
        let root = doc.root_element();
        if root.tag_name().name() != "props" {
            return Err(format!(
                "bad props XML: root is <{}>, want <props>",
                root.tag_name().name()
            ));
        }
        let mut out = PropCatalog::default();
        for el in root.children().filter(|n| n.is_element()) {
            if el.tag_name().name() != "prop" {
                continue;
            }
            match parse_prop_element(el) {
                Some(def) => {
                    if out.get(&def.id).is_some() {
                        bevy::log::warn!("props: duplicate id '{}' ignored", def.id);
                        continue;
                    }
                    out.entries.push(def);
                }
                None => continue,
            }
        }
        out.entries.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }
}

// Parse one `<prop>` element. Returns None (after a warn) for rows missing
// the required `id`/`asset` or carrying garbage — the catalog loads the
// rest regardless.
fn parse_prop_element(el: roxmltree::Node) -> Option<PropDef> {
    let raw_id = el.attribute("id").unwrap_or("").trim();
    if raw_id.is_empty() {
        bevy::log::warn!("props: <prop> without id= skipped");
        return None;
    }
    let raw_asset = el.attribute("asset").unwrap_or("").trim();
    if raw_asset.is_empty() {
        bevy::log::warn!("props: '{}' without asset= skipped", raw_id);
        return None;
    }
    let id = raw_id.to_string();
    let label = el
        .attribute("label")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.clone());
    let asset = raw_asset.to_string();
    let size = Vec2::new(
        el.attribute("width")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(100.0),
        el.attribute("height")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(100.0),
    );
    // Collision shape: unknown words read as none (a typo makes decor, not
    // a phantom wall — fail-safe toward driving).
    let collision = match el
        .attribute("collision")
        .unwrap_or("none")
        .trim()
        .to_lowercase()
        .as_str()
    {
        "circle" => {
            let radius = el
                .attribute("radius")
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(20.0);
            PropCollision::Circle {
                radius,
                offset: Vec2::new(
                    el.attribute("offset_x")
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0),
                    el.attribute("offset_y")
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0),
                ),
            }
        }
        "rect" | "box" => PropCollision::Rect {
            size: Vec2::new(
                el.attribute("rect_w")
                    .or_else(|| el.attribute("width"))
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(40.0),
                el.attribute("rect_h")
                    .or_else(|| el.attribute("height"))
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(40.0),
            ),
            offset: Vec2::new(
                el.attribute("offset_x")
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0),
                el.attribute("offset_y")
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0),
            ),
        },
        _ => PropCollision::None,
    };
    // `solid` defaults to "has a shape" so `collision="circle"` alone just
    // works; explicit solid="false" mutes any shape (decals).
    let solid = el
        .attribute("solid")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or_else(|| collision.is_solid_shape());
    // `blocks` defaults to everybody when solid, nobody when decor.
    let (blocks_vehicle, blocks_walk) =
        parse_blocks(el.attribute("blocks"), solid && collision.is_solid_shape());
    let occluder_radius = el
        .attribute("occluder_radius")
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let z = el
        .attribute("z")
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(PROP_Z);
    Some(PropDef {
        id,
        label,
        asset,
        size,
        collision,
        solid,
        blocks_vehicle,
        blocks_walk,
        occluder_radius,
        z,
    })
}

// Parse the `blocks="..."` list. `default_all` is what an absent attribute
// means (everybody when the row is a solid obstacle, nobody when decor).
// Unknown words are ignored (never a wall by typo); "none" clears.
fn parse_blocks(raw: Option<&str>, default_all: bool) -> (bool, bool) {
    let Some(raw) = raw else {
        return (default_all, default_all);
    };
    let mut vehicle = false;
    let mut walk = false;
    for word in raw
        .split([',', ' ', '|', '+'])
        .map(|w| w.trim().to_lowercase())
    {
        match word.as_str() {
            "" | "none" => {}
            "all" | "both" | "everyone" => {
                vehicle = true;
                walk = true;
            }
            "vehicle" | "car" | "truck" | "drive" => vehicle = true,
            "walk" | "walker" | "player" | "foot" | "pedestrian" => walk = true,
            _ => {
                bevy::log::warn!("props: unknown blocks word '{word}' ignored");
            }
        }
    }
    (vehicle, walk)
}

// Built-in fallback when `data/props.xml` is missing/unreadable: the two
// historic decor props (tree solid, bush soft) so the game still stamps.
// Mirrors the shipped XML rows — keep them in sync by hand.
fn fallback_catalog() -> PropCatalog {
    PropCatalog {
        entries: vec![
            PropDef {
                id: "tree_medium_1".to_string(),
                label: "Tree (medium)".to_string(),
                asset: "2D/world/objects/nature/tree_medium_1.png".to_string(),
                size: Vec2::new(150.0, 150.0),
                collision: PropCollision::Circle {
                    radius: 38.0,
                    offset: Vec2::new(0.0, -20.0),
                },
                solid: true,
                blocks_vehicle: true,
                blocks_walk: true,
                occluder_radius: 42.0,
                z: PROP_Z,
            },
            PropDef {
                id: "bush_medium_1".to_string(),
                label: "Bush (medium)".to_string(),
                asset: "2D/world/objects/nature/bush_medium_1.png".to_string(),
                size: Vec2::new(100.0, 93.0),
                collision: PropCollision::None,
                solid: false,
                blocks_vehicle: false,
                blocks_walk: false,
                occluder_radius: 0.0,
                z: PROP_Z,
            },
        ],
    }
}

// Locate `data/props.xml`: walk up from the CWD first (covers cargo +
// launcher spawns), then the compile-time manifest sibling
// (`game/../data/props.xml`, covers hand-run binaries from anywhere).
pub fn discover_props_file() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        let mut d = cwd;
        for _ in 0..8 {
            let cand = d.join("data").join(PROPS_FILE);
            if cand.is_file() {
                return Some(cand);
            }
            match d.parent() {
                Some(p) => d = p.to_path_buf(),
                None => break,
            }
        }
    }
    let cand = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join(PROPS_FILE);
    if cand.is_file() {
        return Some(cand);
    }
    // Last resort for tests: manifest-adjacent source-tree path even when
    // the CWD walk found nothing (keeps error messages naming a real file).
    if Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join(PROPS_FILE)
        .is_file()
    {
        return Some(cand);
    }
    None
}

// Load the real catalog, falling back to the built-ins (never empty, never
// an error — decor must not break the game).
pub fn load_props_catalog() -> PropCatalog {
    let Some(path) = discover_props_file() else {
        bevy::log::warn!("props: data/props.xml not found, using built-in tree+bush");
        return fallback_catalog();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match PropCatalog::from_xml_str(&text) {
            Ok(cat) if !cat.is_empty() => cat,
            Ok(_) => {
                bevy::log::warn!(
                    "props: {} held no <prop> rows, using built-in tree+bush",
                    path.display()
                );
                fallback_catalog()
            }
            Err(e) => {
                bevy::log::warn!("props: {}: {e}, using built-ins", path.display());
                fallback_catalog()
            }
        },
        Err(e) => {
            bevy::log::warn!(
                "props: cannot read {}: {e}, using built-ins",
                path.display()
            );
            fallback_catalog()
        }
    }
}

// Marker on every driving-world prop sprite, so restamps can despawn
// exactly the prop layer (roads, dots, truck untouched).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PropTile;

// Which prop kind a world/ preview sprite was stamped from. Lets lighting
// (shadow radius) and future systems read the catalog per entity instead of
// hardcoding one shape for every prop.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct PropKind(pub String);

// Marker on every editor-preview prop sprite (distinct from the base
// layer, same split as roads/terrain).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPropTile;

// Which prop of the map a preview sprite belongs to (the index into the
// map's prop list). The editor uses it to move ONE prop's sprite while it
// is dragged, instead of re-stamping the whole preview layer every frame.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPropIndex(pub usize);

// Which layer a stamp call targets (base world vs. editor preview).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropLayer {
    Base,
    Preview,
}

// Loaded image per cataloged kind. Kinds missing on disk simply have no
// entry (their props are skipped at stamp time, never an error).
#[derive(Resource, Debug, Clone, Default)]
pub struct PropTextures {
    pub handles: std::collections::HashMap<String, Handle<Image>>,
}

impl PropTextures {
    pub fn handle_for(&self, kind: &str) -> Option<Handle<Image>> {
        self.handles.get(kind).cloned()
    }

    /// Load one handle per catalog row whose art exists on disk (probe via
    /// `assets_dir` first so missing files warn with a real path instead of
    /// a silent Bevy asset error).
    pub fn from_catalog(
        catalog: &PropCatalog,
        asset_server: &AssetServer,
        assets_dir: &Path,
    ) -> Self {
        let mut out = PropTextures::default();
        for def in &catalog.entries {
            let probe = assets_dir.join(def.asset.replace('/', std::path::MAIN_SEPARATOR_STR));
            if !probe.is_file() {
                bevy::log::warn!(
                    "props: art missing at {}, skipping '{}' props",
                    probe.display(),
                    def.id
                );
                continue;
            }
            out.handles
                .insert(def.id.clone(), asset_server.load(def.asset.clone()));
        }
        out
    }
}

// Bevy plugin: builds the catalog resource, loads registered art once,
// stamps the startup props.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PropsPlugin;

impl Plugin for PropsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_props);
    }
}

fn active_assets_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    resolve_assets_dir(
        &cwd,
        &exe_dir,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
}

fn spawn_props(mut commands: Commands, asset_server: Res<AssetServer>) {
    let catalog = load_props_catalog();
    let assets_dir = active_assets_dir();
    let textures = PropTextures::from_catalog(&catalog, &asset_server, &assets_dir);
    if textures.handles.is_empty() {
        bevy::log::warn!("props: no prop art found, skipping props");
        commands.insert_resource(catalog);
        commands.insert_resource(textures);
        commands.insert_resource(crate::collision::CollisionWorld::default());
        return;
    }
    commands.insert_resource(textures.clone());
    commands.insert_resource(catalog.clone());
    let props = active_props();
    let n = stamp_props(&mut commands, &catalog, &textures, &props, PropLayer::Base);
    // The driven collision world matches the stamped base layer exactly
    // (editor previews never collide — see `crate::collision`).
    commands.insert_resource(crate::collision::rebuild_world(&catalog, &props));
    bevy::log::info!("props: stamped {n} props from {} kinds", catalog.len());
}

// The props the game actually stamps: `data/maps/default.xml` when it
// loads, else none (props are opt-in decor — no placeholder).
pub fn active_props() -> Vec<MapProp> {
    if let Some(path) = crate::map_data::default_map_path() {
        if path.is_file() {
            match crate::map_data::MapData::load_from_file(&path) {
                Ok(map) => return map.props,
                Err(e) => bevy::log::warn!("props: {e}, stamping none"),
            }
        }
    }
    Vec::new()
}

// Stamp prop sprites for `props` on the requested layer. Unregistered
// kinds and unloaded art are skipped (a half-loaded pack still shows the
// props it has). Returns the entity count for logging / tests.
pub fn stamp_props(
    commands: &mut Commands,
    catalog: &PropCatalog,
    textures: &PropTextures,
    props: &[MapProp],
    layer: PropLayer,
) -> usize {
    let mut count = 0;
    for (index, prop) in props.iter().enumerate() {
        let (Some(def), Some(handle)) = (catalog.get(&prop.kind), textures.handle_for(&prop.kind))
        else {
            continue;
        };
        if !prop.scale.is_finite() || prop.scale <= 0.0 || !prop.rotation.is_finite() {
            continue;
        }
        let size = def.size * prop.scale;
        let transform = Transform::from_xyz(prop.pos.x, prop.pos.y, def.z)
            .with_rotation(Quat::from_rotation_z(prop.rotation));
        let sprite = Sprite {
            image: handle.clone(),
            color: Color::WHITE,
            custom_size: Some(size),
            ..default()
        };
        let kind = PropKind(prop.kind.clone());
        match layer {
            PropLayer::Base => {
                commands.spawn((PropTile, kind, sprite, transform));
            }
            PropLayer::Preview => {
                // The preview carries the prop's index in the map, so the
                // editor can move ONE prop's sprite while it is dragged
                // (instead of re-stamping the whole layer every frame).
                commands.spawn((
                    PreviewPropTile,
                    PreviewPropIndex(index),
                    kind,
                    sprite,
                    transform,
                ));
            }
        }
        count += 1;
    }
    count
}

// Resolve the Props-tool registry id against the live catalog: the active
// selection when it names a cataloged kind, else the default tree (the
// stamp never lands dead — unknown ids fall back instead of vanishing).
pub fn active_prop_id<'a>(catalog: &PropCatalog, active: &'a str) -> &'a str {
    if catalog.get(active).is_some() {
        active
    } else {
        DEFAULT_PROP_KIND
    }
}

#[cfg(test)]
mod props_tests {
    use super::*;
    use crate::map_data::MapProp;

    const SAMPLE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<props>
  <prop id="tree_medium_1" label="Tree (medium)"
        asset="2D/world/objects/nature/tree_medium_1.png"
        width="150" height="150"
        collision="circle" radius="38" offset_x="0" offset_y="-20"
        blocks="vehicle,walk" solid="true"
        occluder_radius="42" z="1.5" />
  <prop id="bush_medium_1" label="Bush (medium)"
        asset="2D/world/objects/nature/bush_medium_1.png"
        width="100" height="93"
        collision="none" blocks="none" solid="false" />
  <prop id="traffic_cone_small1" label="Traffic cone (small)"
        asset="2D/world/objects/misc/traffic_cone_small1.png"
        width="30" height="44"
        collision="circle" radius="12"
        blocks="all" solid="true" occluder_radius="0" />
</props>"#;

    fn textures_with(kinds: &[&str]) -> PropTextures {
        let mut t = PropTextures::default();
        for k in kinds {
            t.handles.insert(k.to_string(), Handle::<Image>::default());
        }
        t
    }

    fn sample_catalog() -> PropCatalog {
        PropCatalog::from_xml_str(SAMPLE_XML).expect("sample parses")
    }

    #[test]
    fn catalog_parses_shapes_and_masks() {
        let cat = sample_catalog();
        assert_eq!(cat.len(), 3);
        let tree = cat.get("tree_medium_1").expect("tree");
        assert_eq!(tree.asset, "2D/world/objects/nature/tree_medium_1.png");
        assert_eq!(tree.size, Vec2::new(150.0, 150.0));
        match tree.collision {
            PropCollision::Circle { radius, offset } => {
                assert!((radius - 38.0).abs() < 1e-4);
                assert!((offset - Vec2::new(0.0, -20.0)).length() < 1e-4);
            }
            _ => panic!("tree should be a circle: {:?}", tree.collision),
        }
        assert!(tree.solid && tree.blocks_vehicle && tree.blocks_walk);
        assert!((tree.occluder_radius - 42.0).abs() < 1e-4);
        assert!(tree.blocks_anything());
        let bush = cat.get("bush_medium_1").expect("bush");
        assert!(!bush.blocks_anything());
        let cone = cat.get("traffic_cone_small1").expect("cone");
        assert!(cone.blocks_vehicle && cone.blocks_walk);
    }

    #[test]
    fn corrupt_rows_skip_not_fatal_and_first_duplicate_wins() {
        let xml = r#"<props>
          <prop id="ok" asset="a/b.png" width="50" height="50" collision="circle" radius="10" />
          <prop id="" asset="a/b.png" />
          <prop id="no-asset" />
          <prop id="ok" asset="c/d.png" />
          <prop id="weird-shape" asset="e/f.png" collision="forcefield" />
          <prop id="bad-nums" asset="g/h.png" width="oops" height="-5" radius="banana" />
        </props>"#;
        let cat = PropCatalog::from_xml_str(xml).expect("parses");
        // ok + weird-shape (as decor) + bad-nums (fallback sizes): 3 rows.
        assert_eq!(cat.len(), 3);
        let ok = cat.get("ok").expect("ok");
        assert_eq!(ok.asset, "a/b.png");
        // Missing blocks on a solid circle defaults to everybody.
        assert!(ok.blocks_vehicle && ok.blocks_walk);
        let weird = cat.get("weird-shape").expect("weird");
        assert_eq!(weird.collision, PropCollision::None);
        assert!(!weird.blocks_anything());
        let bad = cat.get("bad-nums").expect("bad");
        assert_eq!(bad.size, Vec2::new(100.0, 100.0));
    }

    #[test]
    fn blocks_aliases_and_none() {
        // car/truck => vehicle, player/foot => walk, none => nobody.
        let xml = r#"<props>
          <prop id="a" asset="a.png" collision="circle" blocks="car, player" />
          <prop id="b" asset="b.png" collision="circle" blocks="truck+foot" />
          <prop id="c" asset="c.png" collision="circle" blocks="none" />
          <prop id="d" asset="d.png" collision="circle" blocks="all" />
          <prop id="e" asset="e.png" collision="circle" blocks="bogus-word" />
        </props>"#;
        let cat = PropCatalog::from_xml_str(xml).expect("parses");
        let a = cat.get("a").expect("a");
        assert!(a.blocks_vehicle && a.blocks_walk);
        let b = cat.get("b").expect("b");
        assert!(b.blocks_vehicle && b.blocks_walk);
        assert!(!cat.get("c").expect("c").blocks_anything());
        assert!(cat.get("d").expect("d").blocks_anything());
        // Unknown words alone block nobody (fail-safe toward driving).
        assert!(!cat.get("e").expect("e").blocks_anything());
    }

    #[test]
    fn wrong_root_is_an_error() {
        assert!(PropCatalog::from_xml_str("<props2></props2>").is_err());
        assert!(PropCatalog::from_xml_str("not xml at all <").is_err());
    }

    #[test]
    fn shipped_catalog_loads_and_art_exists() {
        // The real data/props.xml must parse AND every row's art must be on
        // disk (otherwise the sprite is silently invisible — same rule as
        // the truck art test).
        let cat = load_props_catalog();
        assert!(cat.len() >= 14, "expected shipped rows, got {}", cat.len());
        assert!(cat.get("tree_medium_1").is_some());
        assert!(cat.get("bush_medium_1").is_some());
        assert!(cat.get("traffic_cone_small1").is_some());
        let bollard = cat.get("traffic_bollard_small1").expect("traffic bollard");
        assert_eq!(
            bollard.collision,
            PropCollision::Circle {
                radius: 12.0,
                offset: Vec2::new(0.0, -8.0),
            }
        );
        assert!(cat.get("road_arrow_white_1").is_some());
        for id in [
            "traffic_cone_police_small1",
            "traffic_management_police_road_barrier1",
            "traffic_management_police_road_barrier1_with_stop_text",
            "traffic_management_sign_road_works_generic1",
            "traffic_management_sign_road_works_ahead1",
            "traffic_management_sign_end_of_road_works_generic1",
        ] {
            let prop = cat
                .get(id)
                .unwrap_or_else(|| panic!("missing traffic prop: {id}"));
            assert!(prop.blocks_anything(), "traffic prop should collide: {id}");
        }
        assert_eq!(
            cat.get("traffic_management_police_road_barrier1")
                .expect("police barrier")
                .collision,
            PropCollision::Rect {
                size: Vec2::new(112.0, 44.0),
                offset: Vec2::new(0.0, -4.0),
            }
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        for def in &cat.entries {
            let path = root.join("assets").join(&def.asset);
            assert!(path.is_file(), "missing prop art: {}", path.display());
        }
    }

    #[test]
    fn stamp_spawns_registered_props_only() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        let catalog = sample_catalog();
        let textures = textures_with(&["tree_medium_1"]);
        let props = vec![
            MapProp {
                kind: "tree_medium_1".to_string(),
                pos: Vec2::new(10.0, 20.0),
                scale: 1.0,
                rotation: 0.0,
            },
            // Unknown kind: kept in the map, skipped by the stamper.
            MapProp {
                kind: "mega_tree_9000".to_string(),
                pos: Vec2::ZERO,
                scale: 1.0,
                rotation: 0.0,
            },
            // Cataloged kind, unloaded art: skipped too.
            MapProp {
                kind: "traffic_cone_small1".to_string(),
                pos: Vec2::ZERO,
                scale: 1.0,
                rotation: 0.0,
            },
            // Degenerate transform: skipped.
            MapProp {
                kind: "tree_medium_1".to_string(),
                pos: Vec2::ZERO,
                scale: -1.0,
                rotation: 0.0,
            },
        ];
        app.add_systems(Startup, move |mut commands: Commands| {
            let n = stamp_props(&mut commands, &catalog, &textures, &props, PropLayer::Base);
            assert_eq!(n, 1);
        });
        app.update();
        let got = app
            .world_mut()
            .query_filtered::<Entity, With<PropTile>>()
            .iter(app.world())
            .count();
        assert_eq!(got, 1);
    }

    #[test]
    fn stamp_uses_catalog_size_and_z() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        let catalog = sample_catalog();
        let textures = textures_with(&["tree_medium_1"]);
        let props = vec![MapProp {
            kind: "tree_medium_1".to_string(),
            pos: Vec2::new(5.0, 6.0),
            scale: 2.0,
            rotation: 1.0,
        }];
        app.add_systems(Startup, move |mut commands: Commands| {
            stamp_props(
                &mut commands,
                &catalog,
                &textures,
                &props,
                PropLayer::Preview,
            );
        });
        app.update();
        let mut query = app
            .world_mut()
            .query_filtered::<(&Transform, &Sprite), With<PreviewPropTile>>();
        let items: Vec<(Transform, Sprite)> = query
            .iter(app.world())
            .map(|(t, s)| (*t, s.clone()))
            .collect();
        assert_eq!(items.len(), 1);
        let (t, s) = &items[0];
        assert!((t.translation.x - 5.0).abs() < 1e-4);
        assert!((t.translation.y - 6.0).abs() < 1e-4);
        assert!((t.translation.z - 1.5).abs() < 1e-4);
        let want = sample_catalog()
            .get("tree_medium_1")
            .expect("registered")
            .size
            * 2.0;
        assert!((s.custom_size.expect("sized") - want).length() < 1e-3);
    }

    #[test]
    fn active_prop_id_prefers_catalog_hits() {
        let catalog = sample_catalog();
        assert_eq!(
            active_prop_id(&catalog, "traffic_cone_small1"),
            "traffic_cone_small1"
        );
        assert_eq!(
            active_prop_id(&catalog, "mega_tree_9000"),
            DEFAULT_PROP_KIND
        );
        assert_eq!(active_prop_id(&catalog, ""), DEFAULT_PROP_KIND);
    }
}
