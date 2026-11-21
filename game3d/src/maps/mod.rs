//! Map system: authored 3D maps under `data/maps3d/<id>/`.
//!
//! A map is a folder, never soup:
//! - `map.xml` — the record: id, name, author, version, description, map
//!   size in chunks (`<chunks x="4" y="9" />` = 36 tiles), chunk size,
//!   resolution, height scale, noise seed/octaves (procedural base),
//!   optional `<heightmap file="..." />`, optional canonical
//!   `<density file="..." />`, optional `<objects file="..." />`.
//! - heights CSV — the authored land (one big grid, row-major from min-z,
//!   matching mesher order). Missing or corrupt = seeded-noise fallback
//!   with a warning, never a crash. No fully-procedural maps: noise is the
//!   fallback and the future editor's starting clay, not the destination.
//! - objects XML — static props with x/y/z (y optional: those ground-clamp
//!   onto the terrain). Rendered as colour-coded marker cubes until real
//!   assets land; `kind` is the future asset hook.
//!
//! Loading is total: [`load_map`] never fails — a missing folder or a bad
//! file warns in the game log and falls back to the built-in default hills,
//! so the game always boots. The active map id comes from `--map=<id>`
//! (else the default map). [`MapsPlugin`] loads in `build()` and inserts
//! [`MapDef`] + [`TerrainConfig`] + [`TerrainHeights`] before any other
//! plugin's startup system runs, so terrain/player never race the map.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use avian3d::prelude::{Collider, RigidBody};

use crate::terrain::{
    DensityVolume, HeightSource, NoiseHeightSource, TerrainConfig,
};

pub mod heightmap;
pub mod objects;

pub use heightmap::{BrushOp, GridHeightSource, HeightGrid, bake_grid, parse_heights_csv};
pub use objects::{MapObject, kind_color, parse_objects_xml, serialize_objects};

/// Active map when nothing (or nothing valid) is requested.
pub const DEFAULT_MAP_ID: &str = "default_hills";

// Only these characters survive into a map id (mirrors the 2D game's asset
// stem sanitiser, so `--map=` and the editor's save field can never escape
// `data/maps3d/`).
pub fn sanitise_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// Which map to load, from the process args (`--map=<id>` or `--map <id>`).
/// Anything missing/empty/unsanitisables falls back to [`DEFAULT_MAP_ID`].
/// Takes args as a slice so tests don't touch the real command line.
pub fn active_map_id(args: &[String]) -> String {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if let Some(id) = arg.strip_prefix("--map=") {
            let clean = sanitise_id(id);
            if !clean.is_empty() {
                return clean;
            }
        } else if arg == "--map" {
            if let Some(id) = iter.next() {
                let clean = sanitise_id(id);
                if !clean.is_empty() {
                    return clean;
                }
            }
        }
    }
    DEFAULT_MAP_ID.to_string()
}

/// Locate `data/maps3d/` (walk up from the CWD, else the compile-time
/// manifest fallback — same trick as the asset resolver, minus the exe
/// search: maps only ever load at startup from a dev/launch CWD).
pub fn find_maps_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur = cwd;
        loop {
            let candidate = cur.join("data").join("maps3d");
            if candidate.is_dir() {
                return candidate;
            }
            if !cur.pop() {
                break;
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("data").join("maps3d"))
        .unwrap_or_else(|| PathBuf::from("data/maps3d"))
}

/// The loaded map record: everything `map.xml` says, plus what actually
/// resolved (objects rows, whether a height grid is live).
#[derive(Resource, Clone, Debug)]
pub struct MapDef {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: u32,
    pub description: String,
    /// Map size in chunk tiles (x by z): 4x9 = 36 chunks.
    pub chunks: UVec2,
    /// World units per chunk side.
    pub chunk_size: f32,
    /// Grid quads per chunk side.
    pub resolution: u32,
    /// Height amplitude for noise land + paint normalisation.
    pub height_scale: f32,
    /// Procedural base (fallback + future editor clay).
    pub seed: u32,
    pub octaves: u32,
    /// Heightmap file referenced by the map (even when it failed to load).
    pub heightmap_file: Option<String>,
    /// Optional canonical volumetric terrain file (heightmaps remain a fallback).
    pub density_file: Option<String>,
    /// Objects file referenced by the map.
    pub objects_file: Option<String>,
    /// True when an authored grid is actually driving the land.
    pub grid_active: bool,
    pub objects: Vec<MapObject>,
}

impl MapDef {
    /// Built-in fallback hills (mirrors the pre-map procedural defaults):
    /// the game always has land, no matter how broken `data/maps3d/` is.
    pub fn builtin(id: &str) -> Self {
        Self {
            id: id.to_string(),
            name: id.to_string(),
            author: "unknown".to_string(),
            version: 1,
            description: "Built-in fallback hills.".to_string(),
            chunks: UVec2::new(5, 5),
            chunk_size: 20.0,
            resolution: 64,
            height_scale: 3.0,
            seed: 1337,
            octaves: 4,
            heightmap_file: None,
            density_file: None,
            objects_file: None,
            grid_active: false,
            objects: Vec::new(),
        }
    }

    /// Total footprint (world units): tiles * chunk size, per axis.
    pub fn total_size(&self) -> Vec2 {
        Vec2::new(
            self.chunks.x.max(1) as f32 * self.chunk_size,
            self.chunks.y.max(1) as f32 * self.chunk_size,
        )
    }

    /// The [`TerrainConfig`] this map describes (terrain tiles itself from
    /// this; the mesher never reads the map directly).
    pub fn terrain_config(&self) -> TerrainConfig {
        TerrainConfig {
            size: self.total_size(),
            chunks: self.chunks,
            resolution: self.resolution,
            height_scale: self.height_scale,
            seed: self.seed,
            octaves: self.octaves,
        }
    }

    /// True when the land is procedural (no authored grid): only then does
    /// `T` regrow anything.
    pub fn procedural(&self) -> bool {
        !self.grid_active
    }
}

/// The ONE active height function for the whole game: terrain meshes it,
/// the player ground-clamps to it, the editor sculpts it, future physics
/// will too. Either live noise or a sculptable grid — the map loader picks
/// at startup, the editor bakes noise into a grid on open. Rebuilt on map
/// load (and on `T` for noise land), never per-frame.
#[derive(Resource)]
pub struct TerrainHeights {
    pub kind: HeightsKind,
}

/// The two shapes land takes. `Noise` is the procedural base (and the
/// future editor's starting clay); `Grid` is authored/sculpted land the
/// editor can push around cell by cell.
pub enum HeightsKind {
    Noise(NoiseHeightSource),
    Grid(HeightGrid),
}

impl HeightSource for TerrainHeights {
    fn height(&self, x: f32, z: f32) -> f32 {
        match &self.kind {
            HeightsKind::Noise(source) => source.height(x, z),
            HeightsKind::Grid(grid) => grid.sample(x, z),
        }
    }
}

impl TerrainHeights {
    /// Borrow the active land as a plain [`HeightSource`] (mesher, ground
    /// clamps, picking all take `&dyn HeightSource`).
    pub fn as_source(&self) -> &dyn HeightSource {
        self
    }

    /// True while the land is still live noise (only then does `T` regrow
    /// anything and only then does the editor need to bake a grid first).
    pub fn is_noise(&self) -> bool {
        matches!(self.kind, HeightsKind::Noise(_))
    }
}

// --- map.xml parsing (lenient: per-key fallbacks, never a hard fail) ---

// First child element called `tag` and its trimmed text, if any.
fn child_text<'a>(root: &roxmltree::Node<'a, '_>, tag: &str) -> Option<String> {
    root.children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)?
        .text()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

// Numeric child element (`<seed>1337</seed>`), else `default`.
fn child_num<T: std::str::FromStr>(root: &roxmltree::Node, tag: &str, default: T) -> T {
    child_text(root, tag)
        .and_then(|v| v.parse::<T>().ok())
        .unwrap_or(default)
}

// Numeric attribute (`<chunks x="4" />`), else `default`.
fn attr_num<T: std::str::FromStr>(node: &roxmltree::Node, key: &str, default: T) -> T {
    node.attribute(key)
        .and_then(|v| v.trim().parse::<T>().ok())
        .unwrap_or(default)
}

/// Parse `map.xml` text for map `id`. Unknown tags/values fall back
/// per-key (defaults mirror [`MapDef::builtin`]); only broken XML itself
/// is an `Err` (callers fall back to builtin on that too).
pub fn parse_map_xml(text: &str, id: &str) -> Result<MapDef, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("bad XML: {}", e))?;
    let root = doc.root_element();
    if root.tag_name().name() != "map" {
        return Err(format!(
            "root is <{}>, expected <map>",
            root.tag_name().name()
        ));
    }
    let attr = |key: &str| {
        root.attribute(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    // <chunks x="4" y="9" /> — 36 tiles. Zero clamps to 1 downstream.
    let chunks_node = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "chunks");
    let chunks = match chunks_node {
        Some(node) => UVec2::new(
            attr_num(&node, "x", 5),
            attr_num(&node, "y", 5),
        ),
        None => UVec2::new(5, 5),
    };
    // Optional file references (<heightmap file="..." />, <objects ...>).
    let file_ref = |tag: &str| {
        root.children()
            .find(|n| n.is_element() && n.tag_name().name() == tag)
            .and_then(|n| n.attribute("file"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    Ok(MapDef {
        id: attr("id").unwrap_or_else(|| id.to_string()),
        name: attr("name").unwrap_or_else(|| id.to_string()),
        author: attr("author").unwrap_or_else(|| "unknown".to_string()),
        version: root
            .attribute("version")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1),
        description: child_text(&root, "description").unwrap_or_default(),
        chunks,
        chunk_size: child_num(&root, "chunk_size", 20.0),
        resolution: child_num(&root, "resolution", 64),
        height_scale: child_num(&root, "height_scale", 3.0),
        seed: child_num(&root, "seed", 1337),
        octaves: child_num(&root, "octaves", 4),
        heightmap_file: file_ref("heightmap"),
        density_file: file_ref("density"),
        objects_file: file_ref("objects"),
        grid_active: false, // resolved by the loader below, not the XML
        objects: Vec::new(), // loaded from the objects file below
    })
}

/// Load map `id` from `maps_dir` — total function, never fails. Missing
/// folders/files and bad data warn in the game log and fall back (per
/// piece: bad heightmap -> noise, bad objects -> none, bad map.xml ->
/// full builtin), so the game always boots onto land.
pub fn load_map(maps_dir: &Path, id: &str) -> (MapDef, TerrainHeights) {
    let (def, heights, _) = load_map_with_density(maps_dir, id);
    (def, heights)
}

/// Load a map and its optional canonical density field. Invalid or missing
/// density data warns and leaves the legacy height/noise path available.
pub fn load_map_with_density(
    maps_dir: &Path,
    id: &str,
) -> (MapDef, TerrainHeights, Option<DensityVolume>) {
    let map_file = maps_dir.join(id).join("map.xml");
    let text = match std::fs::read_to_string(&map_file) {
        Ok(text) => text,
        Err(_) => {
            crate::logging::warning(
                "maps",
                &format!("{} missing — using builtin fallback hills", map_file.display()),
            );
            let (def, heights) = builtin_heights(MapDef::builtin(id));
            return (def, heights, None);
        }
    };
    let mut def = match parse_map_xml(&text, id) {
        Ok(def) => def,
        Err(e) => {
            crate::logging::warning(
                "maps",
                &format!(
                    "{}: {} — using builtin fallback hills",
                    map_file.display(),
                    e
                ),
            );
            let (def, heights) = builtin_heights(MapDef::builtin(id));
            return (def, heights, None);
        }
    };
    // Authored heights (optional): one grid over the whole footprint.
    let heights = match load_height_grid(maps_dir, id, &def) {
        Some(grid) => {
            def.grid_active = true;
            TerrainHeights {
                kind: HeightsKind::Grid(grid),
            }
        }
        None => TerrainHeights {
            kind: HeightsKind::Noise(noise_for(&def)),
        },
    };
    load_objects(maps_dir, id, &mut def);
    let density = load_density_volume(maps_dir, id, &def);
    (def, heights, density)
}

fn load_density_volume(maps_dir: &Path, id: &str, def: &MapDef) -> Option<DensityVolume> {
    let file = def.density_file.as_ref()?;
    let path = maps_dir.join(id).join(file);
    let result = (|| {
        let metadata = std::fs::metadata(&path)
            .map_err(|error| format!("could not inspect {}: {error}", path.display()))?;
        if metadata.len() > (44 + crate::terrain::density::MAX_DENSITY_SAMPLES * 4) as u64 {
            return Err(format!(
                "{} is too large to be a valid density file",
                path.display()
            ));
        }
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        let volume = DensityVolume::from_bytes(&bytes)?;
        let config = def.terrain_config();
        let cells_x = config.chunks.x.max(1) as usize * config.resolution.clamp(1, 256) as usize;
        let cells_z = config.chunks.y.max(1) as usize * config.resolution.clamp(1, 256) as usize;
        let spacing_x = config.size.x / cells_x as f32;
        let spacing_z = config.size.y / cells_z as f32;
        if volume.dimensions[0] != cells_x + 3 || volume.dimensions[2] != cells_z + 3 {
            return Err(format!(
                "{} does not match the map footprint",
                path.display()
            ));
        }
        if (volume.spacing.x - spacing_x).abs() > 1e-4
            || (volume.spacing.z - spacing_z).abs() > 1e-4
            || (volume.origin.x + config.size.x * 0.5 + spacing_x).abs() > 1e-3
            || (volume.origin.z + config.size.y * 0.5 + spacing_z).abs() > 1e-3
        {
            return Err(format!(
                "{} has incompatible map coordinates",
                path.display()
            ));
        }
        Ok(volume)
    })();
    match result {
        Ok(volume) => Some(volume),
        Err(error) => {
            crate::logging::warning(
                "maps",
                &format!("{error} — using the compatible heightmap/noise terrain"),
            );
            None
        }
    }
}

// Noise source a def describes (fallback + future editor clay).
fn noise_for(def: &MapDef) -> NoiseHeightSource {
    NoiseHeightSource {
        height_scale: def.height_scale,
        seed: def.seed,
        octaves: def.octaves,
    }
}

fn builtin_heights(def: MapDef) -> (MapDef, TerrainHeights) {
    let noise = noise_for(&def);
    (
        def,
        TerrainHeights {
            kind: HeightsKind::Noise(noise),
        },
    )
}

// Optional height grid: referenced CSV must parse to exactly the chunk
// grid ((chunks.x*res+1) x (chunks.y*res+1)); anything else warns and the
// map falls back to noise (author typo-proofing).
fn load_height_grid(maps_dir: &Path, id: &str, def: &MapDef) -> Option<HeightGrid> {
    let file = def.heightmap_file.as_ref()?;
    let path = maps_dir.join(id).join(file);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            crate::logging::warning(
                "maps",
                &format!("{} missing — using noise fallback for '{}'", path.display(), def.id),
            );
            return None;
        }
    };
    let rows = match parse_heights_csv(&text) {
        Ok(rows) => rows,
        Err(e) => {
            crate::logging::warning(
                "maps",
                &format!("{}: {} — using noise fallback", path.display(), e),
            );
            return None;
        }
    };
    let count_x = def.chunks.x.max(1) as usize;
    let count_y = def.chunks.y.max(1) as usize;
    let expect_x = count_x * def.resolution.max(1) as usize + 1;
    let expect_y = count_y * def.resolution.max(1) as usize + 1;
    if rows.len() != expect_y || rows.iter().any(|r| r.len() != expect_x) {
        crate::logging::warning(
            "maps",
            &format!(
                "{} is {}x{} but '{}' needs {}x{} — using noise fallback",
                path.display(),
                rows.first().map(|r| r.len()).unwrap_or(0),
                rows.len(),
                def.id,
                expect_x,
                expect_y
            ),
        );
        return None;
    }
    let total = def.total_size();
    Some(HeightGrid {
        origin: Vec2::new(-total.x * 0.5, -total.y * 0.5),
        cell: total.x / (expect_x - 1) as f32,
        heights: rows.into_iter().flatten().collect(),
        nx: expect_x,
        ny: expect_y,
    })
}

// Optional objects file: warns per skipped row, keeps the good ones.
fn load_objects(maps_dir: &Path, id: &str, def: &mut MapDef) {
    let Some(file) = def.objects_file.clone() else {
        return;
    };
    let path = maps_dir.join(id).join(&file);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (objects, warnings) = parse_objects_xml(&text);
            for warn in warnings {
                crate::logging::warning("maps", &format!("{}: {}", path.display(), warn));
            }
            def.objects = objects;
        }
        Err(_) => {
            crate::logging::warning(
                "maps",
                &format!("{} missing — '{}' gets no objects", path.display(), def.id),
            );
        }
    }
}

/// Bevy glue: loads the active map in `build()` (pure file IO, no ECS
/// needed) and inserts [`MapDef`] + [`TerrainConfig`] + [`TerrainHeights`]
/// up front, so terrain/player startup systems never race the map. Object
/// markers spawn in `Startup` from the same resources.
pub struct MapsPlugin;

impl Plugin for MapsPlugin {
    fn build(&self, app: &mut App) {
        let args: Vec<String> = std::env::args().collect();
        let id = active_map_id(&args);
        let started = std::time::Instant::now();
        let (def, heights, density) = load_map_with_density(&find_maps_dir(), &id);
        crate::logging::note("benchmark", &format!(
            "Map data load: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0
        ));
        crate::logging::note(
            "maps",
            &format!(
                "Active map '{}' by {} ({}x{} chunks{}, {})",
                def.name,
                def.author,
                def.chunks.x.max(1),
                def.chunks.y.max(1),
                if def.grid_active {
                    ", authored heights"
                } else {
                    ", noise land"
                },
                if density.is_some() {
                    "saved density field"
                } else {
                    "height compatibility data"
                }
            ),
        );
        app.insert_resource(def.terrain_config());
        app.insert_resource(heights);
        if let Some(density) = density {
            app.insert_resource(density);
        }
        app.insert_resource(def);
        app.add_systems(Startup, spawn_object_markers);
    }
}

// Marker cubes for every map object (kind-coloured, yawed, scaled; y-less
// rows sit on the terrain). Placeholders until real assets land — but they
// prove the objects pipeline end to end, and carry their MapObject along
// for the future editor to pick.
fn spawn_object_markers(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    def: Res<MapDef>,
    heights: Res<TerrainHeights>,
    density: Option<Res<DensityVolume>>,
) {
    if !def.objects.is_empty() {
        crate::logging::note(
            "maps",
            &format!("Spawning {} object marker(s)", def.objects.len()),
        );
    }
    for obj in def.objects.iter() {
        let ground = density
            .as_ref()
            .and_then(|volume| volume.surface_height(obj.x, obj.z))
            .unwrap_or_else(|| heights.height(obj.x, obj.z));
        let size = 0.8 * obj.scale;
        commands.spawn((
            obj.clone(),
            Mesh3d(meshes.add(Cuboid::new(size, size, size))),
            RigidBody::Static,
            Collider::cuboid(size, size, size),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: kind_color(&obj.kind),
                ..default()
            })),
            Transform::from_xyz(obj.x, obj.y.unwrap_or(ground) + size * 0.5, obj.z)
                .with_rotation(Quat::from_rotation_y(obj.yaw)),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --map= parsing: both forms, garbage falls back to default.
    #[test]
    fn active_map_id_parses_flags() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(active_map_id(&args(&["game", "--map=green_vale"])), "green_vale");
        assert_eq!(active_map_id(&args(&["game", "--map", "green_vale"])), "green_vale");
        assert_eq!(active_map_id(&args(&["game"])), DEFAULT_MAP_ID);
        assert_eq!(active_map_id(&args(&["game", "--map=../../../evil"])), "evil");
        assert_eq!(active_map_id(&args(&["game", "--map="])), DEFAULT_MAP_ID);
    }

    // Full map.xml: every knob lands where it should.
    #[test]
    fn parses_full_map_xml() {
        let def = parse_map_xml(
            "<map id=\"vale\" name=\"Green Vale\" author=\"Tom\" version=\"2\">\
            <description>A test valley.</description>\
            <chunks x=\"4\" y=\"9\" />\
            <chunk_size>20.0</chunk_size>\
            <resolution>32</resolution>\
            <height_scale>6.0</height_scale>\
            <seed>99</seed>\
            <octaves>2</octaves>\
            <heightmap file=\"heights.csv\" />\
            <density file=\"density.bin\" />\
            <objects file=\"objects.xml\" />\
            </map>",
            "vale",
        )
        .unwrap();
        assert_eq!(def.id, "vale");
        assert_eq!((def.name.as_str(), def.author.as_str()), ("Green Vale", "Tom"));
        assert_eq!(def.version, 2);
        assert_eq!(def.chunks, UVec2::new(4, 9));
        // 4x9 tiles = 36 chunks of land.
        assert_eq!(def.chunks.x * def.chunks.y, 36);
        assert_eq!(def.total_size(), Vec2::new(80.0, 180.0));
        assert_eq!(def.heightmap_file.as_deref(), Some("heights.csv"));
        assert_eq!(def.density_file.as_deref(), Some("density.bin"));
        assert!(!def.grid_active);
        let config = def.terrain_config();
        assert_eq!(config.size, Vec2::new(80.0, 180.0));
        assert_eq!(config.resolution, 32);
    }

    // Sparse map.xml: every missing knob falls back, never errors.
    #[test]
    fn sparse_map_xml_falls_back() {
        let def = parse_map_xml("<map />", "mystery").unwrap();
        assert_eq!(def.id, "mystery");
        assert_eq!(def.name, "mystery");
        assert_eq!(def.author, "unknown");
        assert_eq!(def.chunks, UVec2::new(5, 5));
        assert_eq!(def.heightmap_file, None);
    }

    // Broken XML is an Err (the loader turns that into builtin hills).
    #[test]
    fn broken_xml_is_err() {
        assert!(parse_map_xml("nope <<<", "x").is_err());
        assert!(parse_map_xml("<objects />", "x").is_err());
    }

    // Missing folders always boot: builtin hills, procedural, no objects.
    #[test]
    fn missing_folder_boots_builtin() {
        let (def, heights) = load_map(Path::new("/no/such/dir"), "ghost");
        assert_eq!(def.id, "ghost");
        assert!(def.procedural());
        assert!(def.objects.is_empty());
        assert!(heights.height(1.0, 2.0) >= 0.0);
    }

    // The shipped map loads for real (manifest-relative, so CWD-proof):
    // right name, 5x5 tiles, three demo objects, noise land.
    #[test]
    fn shipped_default_hills_loads() {
        let maps_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("data")
            .join("maps3d");
        let (def, heights) = load_map(&maps_dir, DEFAULT_MAP_ID);
        assert_eq!(def.name, "Default Hills");
        assert_eq!(def.chunks, UVec2::new(5, 5));
        assert!(def.procedural());
        assert_eq!(def.objects.len(), 3);
        assert_eq!(def.terrain_config().size, Vec2::new(100.0, 100.0));
        assert!(heights.height(0.0, 6.0) >= 0.0);
    }

    #[test]
    fn saved_density_field_loads_as_map_terrain() {
        let root = std::env::temp_dir().join(format!(
            "mtt-map-density-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let map_dir = root.join("field");
        std::fs::create_dir_all(&map_dir).unwrap();
        std::fs::write(
            map_dir.join("map.xml"),
            "<map id=\"field\"><chunks x=\"1\" y=\"1\" /><chunk_size>20</chunk_size>\
             <resolution>2</resolution><density file=\"density.bin\" /></map>",
        )
        .unwrap();
        let volume = DensityVolume::new(
            Vec3::new(-20.0, -2.0, -20.0),
            Vec3::new(10.0, 1.0, 10.0),
            [5, 5, 5],
            vec![1.0; 125],
        )
        .unwrap();
        std::fs::write(map_dir.join("density.bin"), volume.to_bytes()).unwrap();

        let (def, _, loaded) = load_map_with_density(&root, "field");
        assert_eq!(def.density_file.as_deref(), Some("density.bin"));
        assert_eq!(loaded, Some(volume));
        std::fs::remove_dir_all(root).unwrap();
    }
}
