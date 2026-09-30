//! Static map props (`props`).
//!
//! Decor sprites placed with the Map Editor's Props tool and saved on the
//! map (`<prop kind="..." x="..." y="..." scale="..." rotation="..." />`):
//! trees, bushes, and whatever lands in `assets/2D/world/objects/` next.
//! Props are pure decor (no collision): they stamp above the roads and
//! below the truck so the vehicle is never hidden under a canopy.
//!
//! The registry below is the single kind → art mapping: [`PROP_KINDS`]
//! pairs each placeable id with its asset path + base display size. The map
//! format keeps unknown kinds (future assets revive them); the stamper
//! skips anything unregistered or missing on disk — decor must never break
//! the game.
//!
//! Restamp discipline (same as roads/terrain): base [`PropTile`] entities
//! are stamped at startup / editor-close / hot reload from `default.xml`;
//! the editor's live [`PreviewPropTile`] layer replaces them while editing.
//! The two layers are never visible together.

use crate::map_data::MapProp;
use crate::scene::resolve_assets_dir;
use bevy::prelude::*;
use std::path::PathBuf;

// Prop sprites sit above the roads (z 0.25) and below the truck (z 2.0).
pub const PROP_Z: f32 = 1.5;
// Default registry id offered by the Props tool.
pub const DEFAULT_PROP_KIND: &str = "tree_medium_1";

// One registry row: placeable id, asset path (under the root `assets/`
// dir), and base display size in px (the map's `scale` multiplies it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropDef {
    pub kind: &'static str,
    pub label: &'static str,
    pub asset: &'static str,
    pub size: Vec2,
}

// The placeable catalog. Sizes eyeball the art against the 180 px truck:
// a medium tree reads clearly without dwarfing the vehicle.
pub const PROP_KINDS: &[PropDef] = &[
    PropDef {
        kind: "tree_medium_1",
        label: "Tree (medium)",
        asset: "2D/world/objects/nature/tree_medium_1.png",
        size: Vec2::new(150.0, 150.0),
    },
    PropDef {
        kind: "bush_medium_1",
        label: "Bush (medium)",
        asset: "2D/world/objects/nature/bush_medium_1.png",
        size: Vec2::new(100.0, 93.0),
    },
];

// Registry lookup by id (exact match — ids are written by the editor, not
// typed freehand, so no fuzzy matching).
pub fn prop_def(kind: &str) -> Option<&'static PropDef> {
    PROP_KINDS.iter().find(|d| d.kind == kind)
}

// Asset path for a prop id, when it is registered.
pub fn prop_asset_path(kind: &str) -> Option<&'static str> {
    prop_def(kind).map(|d| d.asset)
}

// Marker on every driving-world prop sprite, so restamps can despawn
// exactly the prop layer (roads, dots, truck untouched).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PropTile;

// Marker on every editor-preview prop sprite (distinct from the base
// layer, same split as roads/terrain).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPropTile;

// Which layer a stamp call targets (base world vs. editor preview).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropLayer {
    Base,
    Preview,
}

// Loaded image per registered kind. Kinds missing on disk simply have no
// entry (their props are skipped at stamp time, never an error).
#[derive(Resource, Debug, Clone, Default)]
pub struct PropTextures {
    pub handles: std::collections::HashMap<String, Handle<Image>>,
}

impl PropTextures {
    pub fn handle_for(&self, kind: &str) -> Option<Handle<Image>> {
        self.handles.get(kind).cloned()
    }
}

// Bevy plugin: loads registered art once, stamps the startup props.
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
    let assets_dir = active_assets_dir();
    let mut textures = PropTextures::default();
    for def in PROP_KINDS {
        let probe = assets_dir.join(def.asset.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !probe.is_file() {
            bevy::log::warn!("props: art missing at {}, skipping '{}' props", probe.display(), def.kind);
            continue;
        }
        textures
            .handles
            .insert(def.kind.to_string(), asset_server.load(def.asset));
    }
    if textures.handles.is_empty() {
        bevy::log::warn!("props: no prop art found, skipping props");
        return;
    }
    commands.insert_resource(textures.clone());
    let props = active_props();
    let n = stamp_props(&mut commands, &textures, &props, PropLayer::Base);
    bevy::log::info!("props: stamped {n} props");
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
    textures: &PropTextures,
    props: &[MapProp],
    layer: PropLayer,
) -> usize {
    let mut count = 0;
    for prop in props {
        let (Some(def), Some(handle)) = (prop_def(&prop.kind), textures.handle_for(&prop.kind))
        else {
            continue;
        };
        if !prop.scale.is_finite() || prop.scale <= 0.0 || !prop.rotation.is_finite() {
            continue;
        }
        let size = def.size * prop.scale;
        let transform = Transform::from_xyz(prop.pos.x, prop.pos.y, PROP_Z)
            .with_rotation(Quat::from_rotation_z(prop.rotation));
        let sprite = Sprite {
            image: handle.clone(),
            color: Color::WHITE,
            custom_size: Some(size),
            ..default()
        };
        match layer {
            PropLayer::Base => {
                commands.spawn((PropTile, sprite, transform));
            }
            PropLayer::Preview => {
                commands.spawn((PreviewPropTile, sprite, transform));
            }
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod props_tests {
    use super::*;
    use crate::map_data::MapProp;

    fn textures_with(kinds: &[&str]) -> PropTextures {
        let mut t = PropTextures::default();
        for k in kinds {
            t.handles
                .insert(k.to_string(), Handle::<Image>::default());
        }
        t
    }

    #[test]
    fn registry_resolves_shipped_art() {
        assert_eq!(
            prop_asset_path("tree_medium_1"),
            Some("2D/world/objects/nature/tree_medium_1.png")
        );
        assert_eq!(
            prop_asset_path("bush_medium_1"),
            Some("2D/world/objects/nature/bush_medium_1.png")
        );
        assert_eq!(prop_asset_path("mega_tree_9000"), None);
        assert_eq!(prop_asset_path(""), None);
        // Every registered asset is actually on disk (otherwise the sprite
        // is silently invisible — same rule as the truck art test).
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        for def in PROP_KINDS {
            let path = root.join("assets").join(def.asset);
            assert!(path.is_file(), "missing prop art: {}", path.display());
        }
    }

    #[test]
    fn stamp_spawns_registered_props_only() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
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
            // Registered kind, unloaded art: skipped too.
            MapProp {
                kind: "bush_medium_1".to_string(),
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
            let n = stamp_props(&mut commands, &textures, &props, PropLayer::Base);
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
    fn stamp_scales_and_rotates() {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        let textures = textures_with(&["tree_medium_1"]);
        let props = vec![MapProp {
            kind: "tree_medium_1".to_string(),
            pos: Vec2::new(5.0, 6.0),
            scale: 2.0,
            rotation: 1.0,
        }];
        app.add_systems(Startup, move |mut commands: Commands| {
            stamp_props(&mut commands, &textures, &props, PropLayer::Preview);
        });
        app.update();
        let mut query = app
            .world_mut()
            .query_filtered::<(&Transform, &Sprite), With<PreviewPropTile>>();
        let items: Vec<((Transform, Sprite))> = query
            .iter(app.world())
            .map(|(t, s)| (*t, s.clone()))
            .collect();
        assert_eq!(items.len(), 1);
        let (t, s) = &items[0];
        assert!((t.translation.x - 5.0).abs() < 1e-4);
        assert!((t.translation.y - 6.0).abs() < 1e-4);
        let want = prop_def("tree_medium_1").expect("registered").size * 2.0;
        assert!((s.custom_size.expect("sized") - want).length() < 1e-3);
    }
}
