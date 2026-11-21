//! Terrain system: sampled-density land meshed with Surface Nets.
//!
//! Height sources and authored height grids are compatibility inputs. They
//! convert to [`DensityVolume`] at load time, and Surface Nets builds the
//! live map and persistent-world terrain from that shared representation.
//! The World Editor updates affected density samples and rebuilds only
//! overlapping meshes. Legacy heightfield mesh helpers remain available for
//! compatibility and tests.

use bevy::{
    image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor},
    pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

use crate::maps::{HeightsKind, TerrainHeights};
use crate::world_terrain::WorldTerrainSettings;
use std::time::Instant;

pub mod density;
pub mod height_source;
pub mod mesh;

pub use density::{build_density_chunk_mesh, build_surface_nets_mesh, DensityVolume};
pub use height_source::{FlatHeightSource, HeightSource, NoiseHeightSource};
pub use mesh::{
    build_chunk_mesh, build_terrain_mesh, chunk_count, chunk_origin, chunk_size, sample_normal,
};

pub(crate) type TerrainPbrMaterial = ExtendedMaterial<StandardMaterial, TerrainMaterialExtension>;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(crate) struct TerrainMaterialExtension {
    #[texture(100)]
    #[sampler(101)]
    sand: Handle<Image>,
    #[texture(102)]
    #[sampler(103)]
    dirt: Handle<Image>,
    #[texture(104)]
    #[sampler(105)]
    grass: Handle<Image>,
    #[texture(106)]
    #[sampler(107)]
    rock: Handle<Image>,
}

impl MaterialExtension for TerrainMaterialExtension {
    fn fragment_shader() -> ShaderRef {
        "shaders/game3d_terrain.wgsl".into()
    }
}

// Rebuild one live chunk tile's mesh from `source`, in place. Sculpt dabs
// (a few touched tiles) and full regrows (every tile) share this — touched
// tiles are the only ones that ever pay.
pub fn rebuild_chunk_mesh(
    meshes: &mut Assets<Mesh>,
    config: &TerrainConfig,
    source: &dyn HeightSource,
    coord: IVec2,
    handle: &Mesh3d,
) {
    if let Some(mut mesh) = meshes.get_mut(&handle.0) {
        *mesh = build_chunk_mesh(config, source, coord);
    }
}

/// Rebuild one live map tile from the shared density field.
pub fn rebuild_density_chunk_mesh(
    meshes: &mut Assets<Mesh>,
    config: &TerrainConfig,
    volume: &DensityVolume,
    coord: IVec2,
    handle: &Mesh3d,
) -> Result<(), String> {
    let Some(mut mesh) = meshes.get_mut(&handle.0) else {
        return Err("terrain mesh asset is no longer available".to_string());
    };
    *mesh = build_density_chunk_mesh(config, volume, coord)?;
    Ok(())
}

// Shared by map terrain and persistent world chunks so both blend the same
// repeating surface textures with a consistent material.
pub(crate) fn terrain_material(
    asset_server: &AssetServer,
    materials: &mut Assets<TerrainPbrMaterial>,
) -> Handle<TerrainPbrMaterial> {
    let repeating_texture = |path| {
        asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::Repeat,
                    address_mode_v: ImageAddressMode::Repeat,
                    ..ImageSamplerDescriptor::linear()
                });
            })
            .load(path)
    };
    materials.add(TerrainPbrMaterial {
        base: StandardMaterial {
            perceptual_roughness: 1.0,
            ..default()
        },
        extension: TerrainMaterialExtension {
            sand: repeating_texture("3D/textures/Dirt/Dirt_18-512x512.png"),
            dirt: repeating_texture("3D/textures/Dirt/Dirt_01-512x512.png"),
            grass: repeating_texture("3D/textures/Grass/Grass_10-512x512.png"),
            rock: repeating_texture("3D/textures/Stone/Stone_01-512x512.png"),
        },
    })
}

// Grid resolution guards: 1 quad at minimum, 256 (66k verts) at maximum
// so a typo'd config can't eat all the RAM.
pub const MIN_RESOLUTION: u32 = 1;
pub const MAX_RESOLUTION: u32 = 256;

/// Every knob that shapes the land. Edit the resource live (or per-entity
/// via [`Terrain`]) then rebuild the mesh — nothing is baked or hardcoded.
///
/// `size` is the TOTAL footprint; it is tiled into `chunks` (x by z) chunk
/// meshes, each `resolution` quads per side. `chunks` 1x1 is exactly the old
/// single-mesh behaviour.
#[derive(Resource, Clone, Debug)]
pub struct TerrainConfig {
    /// Total world-space footprint of the land (x by z).
    pub size: Vec2,
    /// Chunk tiling (x by z). 5x5 = 25 chunk meshes over `size`.
    pub chunks: UVec2,
    /// Grid quads per chunk side (verts per chunk = (resolution+1)^2).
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
            size: Vec2::new(100.0, 100.0),
            chunks: UVec2::new(5, 5),
            resolution: 64,
            height_scale: 3.0,
            seed: 1337,
            octaves: 4,
        }
    }
}

/// Marker + live copy of the config on each terrain chunk entity. Systems
/// that want to reshape the land (editor brushes, erosion, ...) edit this
/// and rebuild the entity's mesh with [`build_chunk_mesh`].
#[derive(Component, Clone, Debug)]
pub struct Terrain {
    pub config: TerrainConfig,
}

/// Which tile of the [`TerrainConfig`] grid this chunk entity draws
/// (`(0, 0)` is the min-x/min-z corner chunk).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainChunk {
    pub coord: IVec2,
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
        app.add_plugins(MaterialPlugin::<TerrainPbrMaterial>::default())
            .init_resource::<TerrainConfig>()
            .add_systems(Startup, spawn_terrain)
            .add_systems(Update, regenerate_on_key);
    }
}

// One-shot: tile the ACTIVE map's footprint into one mesh entity per
// chunk, sampling the shared [`TerrainHeights`] source (noise or authored
// grid — the mesher can't tell the difference, which is the point).
#[allow(clippy::too_many_arguments)]
fn spawn_terrain(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainPbrMaterial>>,
    asset_server: Res<AssetServer>,
    config: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    saved_density: Option<Res<DensityVolume>>,
    world_settings: Option<Res<WorldTerrainSettings>>,
) {
    let density_start = Instant::now();
    let volume = match saved_density.as_deref() {
        Some(volume) => volume.clone(),
        None => match DensityVolume::from_height_source(&config, heights.as_source()) {
            Ok(volume) => volume,
            Err(error) => {
                crate::logging::error(
                    "terrain",
                    &format!("Could not build density volume: {error}"),
                );
                commands.insert_resource(DensityVolume::default());
                return;
            }
        },
    };
    if saved_density.is_none() {
        commands.insert_resource(volume.clone());
    }
    if world_settings.is_some_and(|settings| settings.enabled) {
        return;
    }
    crate::logging::note(
        "benchmark",
        &format!(
            "Map density {}: {:.2} ms, {} samples, {} bytes (shared across tiles)",
            if saved_density.is_some() {
                "copy"
            } else {
                "generation"
            },
            density_start.elapsed().as_secs_f64() * 1000.0,
            volume.dimensions.iter().product::<usize>(),
            volume.dimensions.iter().product::<usize>() * std::mem::size_of::<f32>(),
        ),
    );
    let count = chunk_count(&config);
    crate::logging::note(
        "terrain",
        &format!(
            "Building {} terrain chunks at resolution {} (seed {})",
            count.x * count.y,
            config.resolution,
            config.seed
        ),
    );
    let material = terrain_material(&asset_server, &mut materials);
    let mut benchmark = crate::benchmark::TerrainBenchmark::default();
    for cx in 0..count.x as i32 {
        for cz in 0..count.y as i32 {
            let coord = IVec2::new(cx, cz);
            let started = Instant::now();
            let mesh = match build_density_chunk_mesh(&config, &volume, coord) {
                Ok(mesh) => mesh,
                Err(error) => {
                    crate::logging::error(
                        "terrain",
                        &format!("Could not mesh terrain chunk ({}, {}): {error}", coord.x, coord.y),
                    );
                    continue;
                }
            };
            benchmark.add_mesh(&format!("Map chunk ({cx}, {cz})"), &mesh, started.elapsed());
            let started = Instant::now();
            let mesh = Mesh3d(meshes.add(mesh));
            benchmark.add_asset_time(started);
            commands.spawn((
                Terrain {
                    config: config.clone(),
                },
                TerrainChunk { coord },
                mesh,
                MeshMaterial3d(material.clone()),
            ));
        }
        benchmark.report("Map terrain");
    }
}

// Demo editing flow: `T` grows a whole new landscape (seed + 1) by
// rebuilding the noise source plus every live chunk mesh in place — same
// call path the future editor brushes will use, just with a different
// config change. Grid land (authored or mid-sculpt) ignores `T`.
#[allow(clippy::too_many_arguments)]
fn regenerate_on_key(
    keys: Res<ButtonInput<KeyCode>>,
    mut config: ResMut<TerrainConfig>,
    mut heights: ResMut<TerrainHeights>,
    mut volume: ResMut<DensityVolume>,
    mut terrain: Query<(&mut Terrain, &TerrainChunk, &Mesh3d)>,
    mut meshes: ResMut<Assets<Mesh>>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    deformation: Option<ResMut<crate::terrain_deformation::DeformationState>>,
) {
    if world_settings.is_some_and(|settings| settings.enabled) {
        return;
    }
    if !keys.just_pressed(KeyCode::KeyT) {
        return;
    }
    if !heights.is_noise() {
        return;
    }
    config.seed = config.seed.wrapping_add(1);
    crate::logging::note(
        "terrain",
        &format!("Regenerating procedural terrain with seed {}", config.seed),
    );
    heights.kind = HeightsKind::Noise(source_for(&config));
    *volume = match DensityVolume::from_height_source(&config, heights.as_source()) {
        Ok(volume) => volume,
        Err(error) => {
            crate::logging::error(
                "terrain",
                &format!("Could not rebuild density volume: {error}"),
            );
            return;
        }
    };
    if let Some(mut deformation) = deformation {
        deformation.reset(config.seed);
    }
    for (mut marker, chunk, handle) in terrain.iter_mut() {
        marker.config = config.clone();
        if let Err(error) =
            rebuild_density_chunk_mesh(&mut meshes, &config, &volume, chunk.coord, handle)
        {
            crate::logging::error("terrain", &error);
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
        // The demo world tiles 5x5 chunks over the footprint.
        assert_eq!(chunk_count(&config), UVec2::new(5, 5));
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
