//! Terrain system: configurable, editable, expandable heightmap land.
//!
//! Three pieces, split so each can grow on its own:
//! - [`height_source`] — *what shape is the land?* ([`HeightSource`] trait
//!   + noise/flat impls; the future density approach plugs in here).
//! - [`mesh`] — *how is it drawn?* ([`build_terrain_mesh`]: grid + smooth
//!   normals + height paint; a marching-cubes mesher will sit beside it).
//! - This file — [`TerrainConfig`] (tune the land), [`Terrain`] (the live
//!   entity), [`TerrainPlugin`] (spawn + `T` to regrow with a fresh seed).
//!
//! Editing hooks for the future in-game editor: mutate the [`TerrainConfig`]
//! resource (or any [`Terrain`] component) and rebuild that entity's mesh
//! with [`build_terrain_mesh`] — `regenerate_on_key` below is the tiny
//! built-in demo of exactly that flow.

use bevy::prelude::*;

pub mod height_source;
pub mod mesh;

pub use height_source::{FlatHeightSource, HeightSource, NoiseHeightSource};
pub use mesh::{build_terrain_mesh, sample_normal};

// Grid resolution guards: 1 quad at minimum, 256 (66k verts) at maximum
// so a typo'd config can't eat all the RAM.
pub const MIN_RESOLUTION: u32 = 1;
pub const MAX_RESOLUTION: u32 = 256;

/// Every knob that shapes the land. Edit the resource live (or per-entity
/// via [`Terrain`]) then rebuild the mesh — nothing is baked or hardcoded.
#[derive(Resource, Clone, Debug)]
pub struct TerrainConfig {
    /// World-space footprint of the land (x by z).
    pub size: Vec2,
    /// Grid quads per side (verts = (resolution+1)^2).
    pub resolution: u32,
    /// Height amplitude: noise land spans roughly `0..=height_scale`.
    pub height_scale: f32,
    /// Landscape seed — bump it for a whole new world.
    pub seed: u32,
    /// Noise detail layers (1..=8, more = bumpier).
    pub octaves: u32,
}

impl Default for TerrainConfig {
    fn default() -> Self {
        Self {
            size: Vec2::new(40.0, 40.0),
            resolution: 96,
            height_scale: 3.0,
            seed: 1337,
            octaves: 4,
        }
    }
}

/// Marker + live copy of the config on the terrain entity. Systems that
/// want to reshape the land (editor brushes, erosion, ...) edit this and
/// rebuild the entity's mesh with [`build_terrain_mesh`].
#[derive(Component, Clone, Debug)]
pub struct Terrain {
    pub config: TerrainConfig,
}

/// Build the [`NoiseHeightSource`] a config describes. One place maps
/// config -> source so spawn and regenerate can never disagree. Public so
/// other systems (player ground-clamp, future physics, ...) sample the
/// exact same hills the mesher drew.
pub fn source_for(config: &TerrainConfig) -> NoiseHeightSource {
    NoiseHeightSource {
        height_scale: config.height_scale,
        seed: config.seed,
        octaves: config.octaves,
    }
}

/// Bevy glue: spawn the land once at startup, regrow it on `T`.
pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainConfig>()
            .add_systems(Startup, spawn_terrain)
            .add_systems(Update, regenerate_on_key);
    }
}

// One-shot: sample the configured source into a mesh entity. Base colour
// stays white so the mesher's per-vertex landscape paint shows through
// un-tinted; full roughness keeps the sun soft, not plasticky.
fn spawn_terrain(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    config: Res<TerrainConfig>,
) {
    let source = source_for(&config);
    let mesh = build_terrain_mesh(&config, &source);
    commands.spawn((
        Terrain { config: config.clone() },
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            ..default()
        })),
    ));
}

// Demo editing flow: `T` grows a whole new landscape (seed + 1) by
// rebuilding the live mesh in place — same call path the future editor
// brushes will use, just with a different config change.
fn regenerate_on_key(
    keys: Res<ButtonInput<KeyCode>>,
    mut config: ResMut<TerrainConfig>,
    mut terrain: Query<(&mut Terrain, &Mesh3d)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if !keys.just_pressed(KeyCode::KeyT) {
        return;
    }
    config.seed = config.seed.wrapping_add(1);
    let source = source_for(&config);
    for (mut marker, handle) in terrain.iter_mut() {
        marker.config = config.clone();
        if let Some(mut mesh) = meshes.get_mut(&handle.0) {
            *mesh = build_terrain_mesh(&config, &source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Defaults are sane (positive size, mid-range resolution, real seed).
    #[test]
    fn defaults_are_sane() {
        let config = TerrainConfig::default();
        assert!(config.size.x > 0.0 && config.size.y > 0.0);
        assert!((MIN_RESOLUTION..=MAX_RESOLUTION).contains(&config.resolution));
        assert!(config.height_scale > 0.0);
    }

    // Config maps 1:1 onto its noise source (spawn/regen agree by design).
    #[test]
    fn config_maps_to_source() {
        let config = TerrainConfig {
            seed: 99,
            height_scale: 7.0,
            octaves: 2,
            ..TerrainConfig::default()
        };
        let source = source_for(&config);
        assert_eq!(source.seed, 99);
        assert_eq!(source.height_scale, 7.0);
        assert_eq!(source.octaves, 2);
    }
}
