//! Surfaces (`surfaces`).
//!
//! What the tyres find under the wheels. `data/surfaces.xml` states the
//! grip and rolling resistance of every surface; the map's road kinds
//! (sealed / gravel / dirt) map onto those surfaces by name, and
//! anything off the road uses the file's `default` surface.
//!
//! The map is baked into a coarse grid ([`SurfaceMap`]) so "what am I
//! driving on?" is a hash hit instead of a spline search — the driving
//! model asks that every frame, for every player.
//!
//! The surface the tyres stand on feeds the Advanced driving model
//! (see [`crate::drive`]): loose surfaces hold less grip (the truck
//! slides further and brakes later) and scrub off speed faster.

use crate::map_data::RoadKind;
use crate::roads::{sample_spline, RoadSpline};
use bevy::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;

// The data file that lists the surfaces.
pub const SURFACES_FILE: &str = "surfaces.xml";

// Grid cell size for the baked surface map, world px. Small enough that
// a road covers several cells (so the surface under the tyres is right
// even in the middle of a bend), big enough to stay cheap.
pub const SURFACE_CELL: f32 = 120.0;

// One surface row from `data/surfaces.xml`.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceDef {
    pub id: String,
    pub name: String,
    /// Tyre grip multiplier (1.0 = a sealed road).
    pub grip: f32,
    /// Rolling-resistance multiplier (1.0 = a sealed road).
    pub rolling: f32,
}

// The resolved surface the driving model needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub grip: f32,
    pub rolling: f32,
}

impl Default for Surface {
    // A sealed road: no grip or drag penalty. Missing data must never
    // make the game harder to drive.
    fn default() -> Self {
        Surface {
            grip: 1.0,
            rolling: 1.0,
        }
    }
}

// Every surface in the game, loaded from `data/surfaces.xml`.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct SurfaceDefs {
    defs: Vec<SurfaceDef>,
    // Index of the surface used where no road is.
    default_index: usize,
}

impl SurfaceDefs {
    // Load the real file; a missing/broken file falls back to a sealed
    // road everywhere (the game must still drive).
    pub fn load_default() -> Self {
        let Some(path) = discover_surfaces_file() else {
            bevy::log::warn!("surfaces: data/{SURFACES_FILE} not found, using sealed road");
            return SurfaceDefs::fallback();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match SurfaceDefs::from_xml_str(&text) {
                Ok(defs) if !defs.defs.is_empty() => defs,
                Ok(_) => {
                    bevy::log::warn!(
                        "surfaces: {} held no <surface> rows, using sealed road",
                        path.display()
                    );
                    SurfaceDefs::fallback()
                }
                Err(error) => {
                    bevy::log::warn!("surfaces: {}: {error}, using sealed road", path.display());
                    SurfaceDefs::fallback()
                }
            },
            Err(error) => {
                bevy::log::warn!("surfaces: cannot read {}: {error}", path.display());
                SurfaceDefs::fallback()
            }
        }
    }

    // A single sealed road: the "nothing goes wrong" fallback.
    pub fn fallback() -> Self {
        SurfaceDefs {
            defs: vec![SurfaceDef {
                id: "sealed".to_string(),
                name: "Sealed road".to_string(),
                grip: 1.0,
                rolling: 1.0,
            }],
            default_index: 0,
        }
    }

    // Parse the surface catalog. Lenient: a row with a bad number keeps
    // the default, a row without an id is skipped, and an unknown
    // `default` id falls back to the first row.
    pub fn from_xml_str(xml: &str) -> Result<Self, String> {
        let document = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
        let root = document.root_element();
        if root.tag_name().name() != "surfaces" {
            return Err(format!(
                "expected <surfaces>, found <{}>",
                root.tag_name().name()
            ));
        }
        let mut defs: Vec<SurfaceDef> = Vec::new();
        for node in root.children().filter(|n| n.has_tag_name("surface")) {
            let Some(id) = node.attribute("id").map(|raw| raw.trim().to_string()) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let name = node
                .attribute("name")
                .map(|raw| raw.trim().to_string())
                .unwrap_or_else(|| id.clone());
            let grip = node
                .attribute("grip")
                .and_then(|raw| raw.trim().parse::<f32>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0);
            let rolling = node
                .attribute("rolling")
                .and_then(|raw| raw.trim().parse::<f32>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0);
            defs.push(SurfaceDef {
                id,
                name,
                grip,
                rolling,
            });
        }
        let default_id = root
            .attribute("default")
            .map(|raw| raw.trim().to_string())
            .unwrap_or_default();
        let default_index = defs
            .iter()
            .position(|def| def.id == default_id)
            .unwrap_or(0);
        Ok(SurfaceDefs {
            defs,
            default_index,
        })
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn defs(&self) -> &[SurfaceDef] {
        &self.defs
    }

    // The surface used where no road is (off-road).
    pub fn default_index(&self) -> usize {
        self.default_index.min(self.defs.len().saturating_sub(1))
    }

    // Index of a surface id (case-insensitive).
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.defs
            .iter()
            .position(|def| def.id.eq_ignore_ascii_case(id.trim()))
    }

    // The resolved surface for an index (never panics).
    pub fn surface(&self, index: usize) -> Surface {
        match self.defs.get(index) {
            Some(def) => Surface {
                grip: def.grip,
                rolling: def.rolling,
            },
            None => Surface::default(),
        }
    }

    // The display name of a surface (never panics).
    pub fn name_of(&self, index: usize) -> &str {
        self.defs
            .get(index)
            .map(|def| def.name.as_str())
            .unwrap_or("Road")
    }
}

// Which surface a road kind stands for. The ids match the road kinds in
// the map files, so `sealed` / `gravel` / `dirt` find their rows.
pub fn surface_id_for_kind(kind: RoadKind) -> &'static str {
    kind.as_str()
}

// The baked surface grid: which surface sits under which part of the
// world. Off-road cells are not stored (the default surface answers
// them), so the map stays small however big the world is.
#[derive(Resource, Debug, Clone, Default)]
pub struct SurfaceMap {
    // Grid cell size, world px.
    cell: f32,
    // Surface index per occupied cell.
    cells: HashMap<(i32, i32), usize>,
    // Surface index used where no road is.
    default_index: usize,
    // The world revision (map generation) this map was baked from.
    pub revision: u64,
    // Whether it was baked from the editor's working map (true) or from
    // the saved map on disk (false).
    pub built_for_editor: bool,
    // Bumped on every rebuild (systems can watch it).
    pub generation: u64,
}

impl SurfaceMap {
    // Bake the map from the road splines. Roads are sampled the same way
    // they are drawn, so the surface under the tyres matches the road the
    // player can see.
    pub fn build(splines: &[RoadSpline], defs: &SurfaceDefs, cell: f32) -> Self {
        let cell = if cell.is_finite() && cell > 1.0 {
            cell
        } else {
            SURFACE_CELL
        };
        let mut cells: HashMap<(i32, i32), usize> = HashMap::new();
        let default_index = defs.default_index();
        for road in splines {
            let Some(index) = defs.index_of(surface_id_for_kind(road.kind)) else {
                continue;
            };
            let line = sample_spline(road);
            for point in line {
                // Mark the cell the point sits in plus its neighbours, so
                // the surface is right across the whole width of the road
                // (and not just on its centre line).
                let (cx, cy) = cell_of(point, cell);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        cells.insert((cx + dx, cy + dy), index);
                    }
                }
            }
        }
        SurfaceMap {
            cell,
            cells,
            default_index,
            revision: 0,
            built_for_editor: false,
            generation: 0,
        }
    }

    // The surface index at a world position (the default where no road
    // is).
    pub fn index_at(&self, pos: Vec2) -> usize {
        let (cx, cy) = cell_of(pos, self.cell.max(1.0));
        self.cells
            .get(&(cx, cy))
            .copied()
            .unwrap_or(self.default_index)
    }

    // The resolved surface at a world position.
    pub fn surface_at(&self, pos: Vec2, defs: &SurfaceDefs) -> Surface {
        defs.surface(self.index_at(pos))
    }

    // How many cells carry a road (diagnostics + tests).
    pub fn road_cells(&self) -> usize {
        self.cells.len()
    }
}

// Grid cell coordinates for a world position.
fn cell_of(pos: Vec2, cell: f32) -> (i32, i32) {
    ((pos.x / cell).floor() as i32, (pos.y / cell).floor() as i32)
}

// Bevy plugin: owns the surface catalog + the baked map, and keeps the
// map in step with the world (the Map Editor edits the same roads).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SurfacePlugin;

impl Plugin for SurfacePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SurfaceMap>()
            .add_systems(Startup, setup_surfaces)
            .add_systems(Update, sync_surface_map);
    }
}

// Startup: load `data/surfaces.xml` and bake the map from the roads the
// game is about to stamp.
fn setup_surfaces(mut commands: Commands) {
    let defs = SurfaceDefs::load_default();
    let mut map = SurfaceMap::build(&crate::roads::active_roads(), &defs, SURFACE_CELL);
    map.generation = map.generation.wrapping_add(1);
    commands.insert_resource(defs);
    commands.insert_resource(map);
}

// Keep the baked map in step with the world: the Map Editor's working
// map while editing, the saved map while driving. Mirrors the delivery
// system's approach, so both react to the same edits.
fn sync_surface_map(
    state: Res<crate::map_editor::EditorState>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    defs: Res<SurfaceDefs>,
    mut map: ResMut<SurfaceMap>,
) {
    let editing = editor.as_ref().is_some_and(|mode| mode.active);
    // The surfaces ARE the roads, so only the roads layer matters: moving
    // a prop or painting must not re-bake the whole surface grid (that
    // was editor lag).
    let revision = state.roads_revision;
    if map.revision == revision && map.built_for_editor == editing {
        return;
    }
    let splines = if editing {
        crate::roads::splines_from_map(&state.map)
    } else {
        crate::roads::active_roads()
    };
    let mut rebuilt = SurfaceMap::build(&splines, &defs, SURFACE_CELL);
    rebuilt.revision = revision;
    rebuilt.built_for_editor = editing;
    rebuilt.generation = map.generation.wrapping_add(1);
    *map = rebuilt;
}

// Find `data/surfaces.xml` by walking up from the working directory,
// then from the crate folder (covers hand-run binaries from anywhere).
pub fn discover_surfaces_file() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir = cwd;
        for _ in 0..8 {
            let candidate = dir.join("data").join(SURFACES_FILE);
            if candidate.is_file() {
                return Some(candidate);
            }
            match dir.parent() {
                Some(parent) => dir = parent.to_path_buf(),
                None => break,
            }
        }
    }
    let candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join(SURFACES_FILE);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    use crate::map_data::RoadKind;

    fn defs() -> SurfaceDefs {
        let xml = r#"<surfaces version="1" default="grass">
            <surface id="sealed" name="Sealed road" grip="1.0" rolling="1.0" />
            <surface id="gravel" name="Gravel road" grip="0.8" rolling="1.5" />
            <surface id="grass" name="Off-road" grip="0.5" rolling="2.5" />
        </surfaces>"#;
        SurfaceDefs::from_xml_str(xml).expect("surfaces parse")
    }

    #[test]
    fn the_real_surfaces_file_loads() {
        let defs = SurfaceDefs::load_default();
        assert!(
            defs.len() >= 3,
            "need the real data file, got {}",
            defs.len()
        );
        // The road kinds must all find a surface.
        for kind in [RoadKind::Sealed, RoadKind::Gravel, RoadKind::Dirt] {
            assert!(
                defs.index_of(surface_id_for_kind(kind)).is_some(),
                "no surface for {:?}",
                kind
            );
        }
    }

    #[test]
    fn grip_and_rolling_are_read_per_surface() {
        let defs = defs();
        let gravel = defs.index_of("gravel").expect("gravel");
        assert!((defs.surface(gravel).grip - 0.8).abs() < 1e-6);
        assert!((defs.surface(gravel).rolling - 1.5).abs() < 1e-6);
        // Off-road is the default surface.
        let default = defs.default_index();
        assert_eq!(defs.defs()[default].id, "grass");
    }

    #[test]
    fn broken_rows_fall_back_to_defaults() {
        let xml = r#"<surfaces version="1" default="nope">
            <surface id="sealed" grip="banana" rolling="-3" />
            <surface name="no id at all" />
            <surface id="dirt" grip="0.7" />
        </surfaces>"#;
        let defs = SurfaceDefs::from_xml_str(xml).expect("surfaces parse");
        // The id-less row is skipped, the broken numbers fall back.
        assert_eq!(defs.len(), 2);
        let sealed = defs.index_of("sealed").expect("sealed");
        assert!((defs.surface(sealed).grip - 1.0).abs() < 1e-6);
        assert!((defs.surface(sealed).rolling - 1.0).abs() < 1e-6);
        // An unknown default id falls back to the first row.
        assert_eq!(defs.default_index(), 0);
    }

    #[test]
    fn a_wrong_root_tag_is_an_error() {
        assert!(SurfaceDefs::from_xml_str("<map name=\"x\"></map>").is_err());
    }

    #[test]
    fn the_map_answers_road_and_offroad_positions() {
        let defs = defs();
        let road = RoadSpline {
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(1000.0, 0.0)],
            closed: false,
            kind: RoadKind::Gravel,
        };
        let map = SurfaceMap::build(&[road], &defs, SURFACE_CELL);
        let gravel = defs.index_of("gravel").expect("gravel");
        // On the road: gravel.
        assert_eq!(map.index_at(Vec2::new(500.0, 0.0)), gravel);
        // Far off the road: the default surface.
        assert_eq!(
            map.index_at(Vec2::new(5000.0, 5000.0)),
            defs.default_index()
        );
        // The resolved surface carries the multipliers.
        let surface = map.surface_at(Vec2::new(500.0, 0.0), &defs);
        assert!((surface.grip - 0.8).abs() < 1e-6);
    }

    #[test]
    fn an_empty_map_answers_the_default_surface() {
        let defs = defs();
        let map = SurfaceMap::build(&[], &defs, SURFACE_CELL);
        assert_eq!(map.index_at(Vec2::ZERO), defs.default_index());
        assert_eq!(map.road_cells(), 0);
    }
}
