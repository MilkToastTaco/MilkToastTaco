//! Painted terrain layer (`terrain`).
//!
//! The world has three stacked layers: the flat ground base color (the
//! window [`ClearColor`](bevy::prelude::ClearColor)), painted terrain dabs
//! (coloured discs stamped from the map's palette), and the road tiles on
//! top ([`crate::roads::ROAD_Z`]). Each palette entry carries its own `layer`
//! (sprite Z): below the roads it tints the ground, above the roads it
//! paints over them (dirt across the asphalt, for example).
//!
//! Rendering is deliberately boring: one shared unit-circle mesh, one
//! [`ColorMaterial`](bevy::sprite::ColorMaterial) per palette color (cached),
//! one entity per dab scaled to its radius. Dabs reference palette entries
//! by name, so recolouring an entry updates every dab at the next restamp.
//!
//! Restamp discipline (same as roads): base [`TerrainTile`] entities are
//! stamped at startup / editor-close / hot reload from `default.xml`; the
//! editor's live [`PreviewTerrainTile`] layer replaces them while editing.
//! The two layers are never visible together.

use crate::map_data::{active_ground_color, MapData};
use bevy::mesh::Mesh2d;
use bevy::prelude::*;
use bevy::sprite_render::{ColorMaterial, MeshMaterial2d};
use std::collections::HashMap;

// Marker on every driving-world terrain dab, so restamps can despawn exactly
// the terrain layer (roads, dots, truck untouched).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TerrainTile;

// Marker on every editor-preview terrain dab (distinct from the base layer,
// same split as [`crate::map_editor::PreviewRoadTile`]).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewTerrainTile;

// Shared render assets for the terrain layer: one unit-circle mesh plus one
// material per palette color actually stamped. Both layers draw from the
// same cache (same color = same material handle, base or preview).
#[derive(Resource, Debug, Default)]
pub struct TerrainRenderCache {
    circle: Option<Handle<Mesh>>,
    materials: HashMap<[u8; 3], Handle<ColorMaterial>>,
}

// Which layer a stamp call targets (base world vs. editor preview).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainLayer {
    Base,
    Preview,
}

// Bevy plugin: stamps the startup terrain, keeps the ground base color in
// sync while editing, and owns the [`TerrainRenderCache`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainRenderCache>()
            .add_systems(Startup, stamp_startup_terrain)
            .add_systems(Update, sync_ground_color_while_editing);
    }
}

// Startup: ground base color + terrain dabs from `default.xml` (or the
// defaults when the file is missing — a missing map is never an error).
fn stamp_startup_terrain(
    mut commands: Commands,
    mut cache: ResMut<TerrainRenderCache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut clear: ResMut<ClearColor>,
) {
    let ground = active_ground_color();
    *clear = ClearColor(Color::srgb_u8(ground[0], ground[1], ground[2]));
    let map = active_terrain_map();
    let n = stamp_dabs(
        &mut commands,
        &mut cache,
        &mut meshes,
        &mut materials,
        &map,
        TerrainLayer::Base,
    );
    bevy::log::info!("terrain: stamped {n} dabs");
}

// While the editor is open the ground base color tracks the working map
// live (the color picker updates the world the same frame). On close the
// editor transition restores the on-disk color — see `map_editor`.
fn sync_ground_color_while_editing(
    mode: Option<Res<crate::map_editor::EditorMode>>,
    state: Option<Res<crate::map_editor::EditorState>>,
    mut clear: ResMut<ClearColor>,
) {
    if !mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if let Some(state) = state.as_ref() {
        let g = state.map.ground_color;
        *clear = ClearColor(Color::srgb_u8(g[0], g[1], g[2]));
    }
}

// The paintable map: `default.xml` when it loads, else a fresh map (whose
// starter palette + green ground are the sensible defaults).
fn active_terrain_map() -> MapData {
    if let Some(path) = crate::map_data::default_map_path() {
        if path.is_file() {
            match MapData::load_from_file(&path) {
                Ok(map) => return map,
                Err(e) => bevy::log::warn!("terrain: {e}, using fresh map"),
            }
        }
    }
    MapData::new("default")
}

// Stamp every resolvable dab of `map` as a disc entity on the requested
// layer. Returns the entity count for logging / tests. Dabs whose palette
// entry is missing are skipped (orphans revive when the entry returns).
// Same-Z overlap shimmer is avoided with a sub-layer epsilon cycling every
// 16 dabs (way below the visible layer gaps).
pub fn stamp_dabs(
    commands: &mut Commands,
    cache: &mut TerrainRenderCache,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<ColorMaterial>,
    map: &MapData,
    layer: TerrainLayer,
) -> usize {
    let circle = cache
        .circle
        .get_or_insert_with(|| meshes.add(Mesh::from(Circle::new(1.0))))
        .clone();
    let mut count = 0;
    for (i, dab) in map.dabs.iter().enumerate() {
        let Some(entry) = map.terrain_by_name(&dab.terrain) else {
            continue;
        };
        if dab.radius <= 0.0 || !dab.radius.is_finite() {
            continue;
        }
        let material = cache
            .materials
            .entry(entry.color)
            .or_insert_with(|| {
                materials.add(ColorMaterial::from_color(Color::srgb_u8(
                    entry.color[0],
                    entry.color[1],
                    entry.color[2],
                )))
            })
            .clone();
        // Epsilon keeps coplanar dabs from z-fighting; the cycle caps the
        // drift far below the gaps between user layers.
        let z = entry.layer + (i % 16) as f32 * 0.0002;
        let transform =
            Transform::from_xyz(dab.pos.x, dab.pos.y, z).with_scale(Vec3::splat(dab.radius));
        match layer {
            TerrainLayer::Base => {
                commands.spawn((
                    TerrainTile,
                    Mesh2d(circle.clone()),
                    MeshMaterial2d(material),
                    transform,
                ));
            }
            TerrainLayer::Preview => {
                commands.spawn((
                    PreviewTerrainTile,
                    Mesh2d(circle.clone()),
                    MeshMaterial2d(material),
                    transform,
                ));
            }
        }
        count += 1;
    }
    count
}

// Despawn every base-layer terrain entity (the editor open-transition and
// hot reload call this before restamping).
pub fn despawn_base_terrain(commands: &mut Commands, tiles: impl IntoIterator<Item = Entity>) {
    for entity in tiles {
        commands.entity(entity).despawn();
    }
}

// Despawn every preview-layer terrain entity (the editor close-transition
// calls this alongside the road preview cleanup).
pub fn despawn_preview_terrain(commands: &mut Commands, tiles: impl IntoIterator<Item = Entity>) {
    for entity in tiles {
        commands.entity(entity).despawn();
    }
}

#[cfg(test)]
mod terrain_tests {
    use super::*;
    use crate::map_data::{TerrainDab, TerrainDef};

    fn painted_map() -> MapData {
        let mut map = MapData::new("m");
        map.dabs = vec![
            TerrainDab {
                terrain: "dirt".to_string(),
                pos: Vec2::new(10.0, 20.0),
                radius: 80.0,
            },
            TerrainDab {
                terrain: "ghost".to_string(),
                pos: Vec2::new(0.0, 0.0),
                radius: 40.0,
            },
        ];
        map
    }

    #[test]
    fn stamp_spawns_only_resolvable_dabs() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_plugins(bevy::asset::AssetPlugin::default());
        app.init_asset::<Mesh>();
        app.init_asset::<ColorMaterial>();
        app.init_resource::<TerrainRenderCache>();
        let map = painted_map();
        app.add_systems(
            Startup,
            move |mut commands: Commands,
                  mut cache: ResMut<TerrainRenderCache>,
                  mut meshes: ResMut<Assets<Mesh>>,
                  mut materials: ResMut<Assets<ColorMaterial>>| {
                stamp_dabs(
                    &mut commands,
                    &mut cache,
                    &mut meshes,
                    &mut materials,
                    &map,
                    TerrainLayer::Base,
                );
            },
        );
        app.update();
        let got = app
            .world_mut()
            .query_filtered::<Entity, With<TerrainTile>>()
            .iter(app.world())
            .count();
        // The "ghost" dab has no palette entry: skipped, revives later.
        assert_eq!(got, 1);
    }

    #[test]
    fn materials_are_shared_per_color() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_plugins(bevy::asset::AssetPlugin::default());
        app.init_asset::<Mesh>();
        app.init_asset::<ColorMaterial>();
        app.init_resource::<TerrainRenderCache>();
        let mut map = MapData::new("m");
        map.terrains = vec![
            TerrainDef::new("a", [10, 20, 30], 0.1),
            TerrainDef::new("b", [10, 20, 30], 0.5),
        ];
        map.dabs = vec![
            TerrainDab {
                terrain: "a".to_string(),
                pos: Vec2::ZERO,
                radius: 10.0,
            },
            TerrainDab {
                terrain: "b".to_string(),
                pos: Vec2::new(5.0, 5.0),
                radius: 10.0,
            },
        ];
        app.add_systems(
            Startup,
            move |mut commands: Commands,
                  mut cache: ResMut<TerrainRenderCache>,
                  mut meshes: ResMut<Assets<Mesh>>,
                  mut materials: ResMut<Assets<ColorMaterial>>| {
                let n = stamp_dabs(
                    &mut commands,
                    &mut cache,
                    &mut meshes,
                    &mut materials,
                    &map,
                    TerrainLayer::Preview,
                );
                assert_eq!(n, 2);
                // Same color twice → one shared material; one circle mesh.
                assert_eq!(cache.materials.len(), 1);
                assert!(cache.circle.is_some());
            },
        );
        app.update();
    }
}
