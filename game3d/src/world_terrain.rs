//! Runtime loading and rendering of saved 1 km world chunks.
//!
//! Enable with `--world-chunk=x,z` (or `--world-latlon=lat,lon`) to render a
//! square neighbourhood from `world/chunks/`. A nearby chunk is used as the
//! local render origin so projected Australia-scale coordinates never enter
//! Bevy's f32 transforms directly.

use std::path::PathBuf;
use std::time::Instant;

use bevy::prelude::*;

use crate::terrain::{
    density::{build_surface_nets_mesh, build_world_chunk_mesh, WorldDensityFields},
    terrain_material, TerrainPbrMaterial,
};
use crate::world_chunks::{
    ChunkCoord, WorldChunkNeighborhood, WorldChunkStore, CHUNK_SIZE_METRES, MAX_NEIGHBORHOOD_RADIUS,
};
use crate::world_coords::GeographicCoordinate;

/// CLI-selected persistent world area.
#[derive(Clone, Debug, Resource)]
pub struct WorldTerrainSettings {
    pub enabled: bool,
    pub world_dir: PathBuf,
    pub center: ChunkCoord,
    pub radius: u32,
}

impl Default for WorldTerrainSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            world_dir: PathBuf::from("world"),
            center: ChunkCoord::new(0, 0),
            radius: 1,
        }
    }
}

impl WorldTerrainSettings {
    /// Parse `--world-chunk=x,z`, `--world-latlon=lat,lon`,
    /// `--world-dir=PATH`, and `--world-radius=N`.
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        let mut settings = Self::default();
        let mut explicit_center = false;
        for arg in args.iter().skip(1) {
            if let Some(value) = arg.strip_prefix("--world-chunk=") {
                if explicit_center {
                    return Err("specify only one of --world-chunk and --world-latlon".to_string());
                }
                let (x, z) = value
                    .split_once(',')
                    .ok_or_else(|| "--world-chunk expects x,z".to_string())?;
                settings.center = ChunkCoord::new(
                    x.trim()
                        .parse()
                        .map_err(|_| "--world-chunk x must be an i32".to_string())?,
                    z.trim()
                        .parse()
                        .map_err(|_| "--world-chunk z must be an i32".to_string())?,
                );
                explicit_center = true;
                settings.enabled = true;
            } else if let Some(value) = arg.strip_prefix("--world-latlon=") {
                if explicit_center {
                    return Err("specify only one of --world-chunk and --world-latlon".to_string());
                }
                let (latitude, longitude) = value
                    .split_once(',')
                    .ok_or_else(|| "--world-latlon expects latitude,longitude".to_string())?;
                let geographic = GeographicCoordinate::new(
                    latitude
                        .trim()
                        .parse()
                        .map_err(|_| "--world-latlon latitude must be numeric".to_string())?,
                    longitude
                        .trim()
                        .parse()
                        .map_err(|_| "--world-latlon longitude must be numeric".to_string())?,
                )?;
                settings.center = geographic.to_world()?.chunk_coord()?;
                explicit_center = true;
                settings.enabled = true;
            } else if let Some(value) = arg.strip_prefix("--world-dir=") {
                if value.trim().is_empty() {
                    return Err("--world-dir cannot be empty".to_string());
                }
                settings.world_dir = PathBuf::from(value);
            } else if let Some(value) = arg.strip_prefix("--world-radius=") {
                settings.radius = value
                    .parse()
                    .map_err(|_| "--world-radius must be a whole number".to_string())?;
                if settings.radius > MAX_NEIGHBORHOOD_RADIUS {
                    return Err(format!(
                        "--world-radius must not exceed {}",
                        MAX_NEIGHBORHOOD_RADIUS
                    ));
                }
            }
        }
        Ok(settings)
    }
}

/// Identifies a terrain entity rendered from one persistent world chunk.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldTerrainChunk {
    pub coord: ChunkCoord,
}

/// Loads and renders the selected persisted chunk neighbourhood at startup.
pub struct WorldTerrainPlugin;

impl Plugin for WorldTerrainPlugin {
    fn build(&self, app: &mut App) {
        let settings = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .cloned()
            .unwrap_or_default();
        let neighborhood = if settings.enabled {
            let started = Instant::now();
            let result = WorldChunkStore::new(&settings.world_dir)
                .load_neighborhood(settings.center, settings.radius);
            crate::logging::note("benchmark", &format!(
                "World neighborhood load: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0
            ));
            match result {
                Ok(neighborhood) => neighborhood,
                Err(error) => {
                    crate::logging::error(
                        "world",
                        &format!("Could not load chunk neighborhood: {error}"),
                    );
                    empty_neighborhood(&settings)
                }
            }
        } else {
            empty_neighborhood(&settings)
        };
        for warning in &neighborhood.warnings {
            crate::logging::warning("world", warning);
        }
        if settings.enabled {
            crate::logging::note(
                "world",
                &format!(
                    "Loaded {} chunk(s) around ({}, {}) from {}",
                    neighborhood.chunks.len(),
                    neighborhood.center.x,
                    neighborhood.center.z,
                    settings.world_dir.display()
                ),
            );
        }
        app.insert_resource(neighborhood)
            .add_systems(Startup, spawn_world_terrain);
    }
}

fn empty_neighborhood(settings: &WorldTerrainSettings) -> WorldChunkNeighborhood {
    WorldChunkNeighborhood {
        center: settings.center,
        radius: settings.radius,
        chunks: Default::default(),
        warnings: Vec::new(),
    }
}

fn spawn_world_terrain(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainPbrMaterial>>,
    asset_server: Res<AssetServer>,
    neighborhood: Res<WorldChunkNeighborhood>,
) {
    if neighborhood.chunks.is_empty() {
        return;
    }
    let mut height_min = f32::INFINITY;
    let mut height_max = f32::NEG_INFINITY;
    for chunk in neighborhood.chunks.values() {
        for height in &chunk.heights {
            height_min = height_min.min(*height);
            height_max = height_max.max(*height);
        }
    }
    let material = terrain_material(&asset_server, &mut materials);

    let started = Instant::now();
    let fields = match WorldDensityFields::new(&neighborhood, (height_min, height_max)) {
        Ok(fields) => Some(fields),
        Err(error) => {
            crate::logging::warning(
                "world",
                &format!("Could not prepare shared density fields: {error}; rendering original fields with possible seams"),
            );
            None
        }
    };
    crate::logging::note(
        "benchmark",
        &format!("World density preparation: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0),
    );
    let mut benchmark = crate::benchmark::TerrainBenchmark::default();
    for (coord, chunk) in &neighborhood.chunks {
        let density_bytes = chunk.density.as_ref().map_or(0, |density| {
            density.dimensions.iter().product::<usize>() * std::mem::size_of::<f32>()
        });
        crate::logging::debug(
            "benchmark",
            &format!(
                "World chunk ({}, {}): height payload {} bytes, stored density payload {} bytes",
                coord.x, coord.z, chunk.heights.len() * std::mem::size_of::<f32>(), density_bytes
            ),
        );
        let started = Instant::now();
        let resolution = chunk.resolution.min(128) as usize;
        let result = if let Some(fields) = &fields {
            fields.chunk(*coord).and_then(|volume| {
                build_surface_nets_mesh(
                    &volume, 1..resolution + 1, 1..resolution + 1, (height_min, height_max),
                )
            })
        } else {
            build_world_chunk_mesh(chunk, &neighborhood, (height_min, height_max))
        };
        let mesh = match result {
            Ok(mesh) => mesh,
            Err(error) => {
                crate::logging::error(
                    "world",
                    &format!("Could not mesh chunk ({}, {}): {}", coord.x, coord.z, error),
                );
                continue;
            }
        };
        benchmark.add_mesh(
            &format!("World chunk ({}, {})", coord.x, coord.z),
            &mesh,
            started.elapsed(),
        );
        let started = Instant::now();
        let mesh = Mesh3d(meshes.add(mesh));
        benchmark.add_asset_time(started);
        let translation_x =
            (coord.x as i64 - neighborhood.center.x as i64) as f64 * CHUNK_SIZE_METRES;
        let translation_z =
            (coord.z as i64 - neighborhood.center.z as i64) as f64 * CHUNK_SIZE_METRES;
        commands.spawn((
            WorldTerrainChunk { coord: *coord },
            mesh,
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(translation_x as f32, 0.0, translation_z as f32),
        ));
    }
    benchmark.report("World terrain (including shared density preparation per chunk)");
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use crate::world_chunks::WorldChunk;
    use crate::world_coords::WorldCoordinate;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn world_spawn_meshes_a_loaded_neighborhood() {
        let west = ChunkCoord::new(0, 0);
        let east = ChunkCoord::new(1, 0);
        let neighborhood = WorldChunkNeighborhood {
            center: west,
            radius: 1,
            chunks: [
                (west, WorldChunk::blank(west, 4).unwrap()),
                (east, WorldChunk::blank(east, 4).unwrap()),
            ].into_iter().collect(),
            warnings: Vec::new(),
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<TerrainPbrMaterial>()
            .insert_resource(neighborhood)
            .add_systems(Startup, spawn_world_terrain);
        app.update();
        let mut query = app.world_mut().query::<(&WorldTerrainChunk, &Mesh3d, &Transform)>();
        let entities: Vec<_> = query.iter(app.world()).collect();
        assert_eq!(entities.len(), 2);
        for (chunk, mesh, transform) in entities {
            assert!(!app.world().resource::<Assets<Mesh>>().get(&mesh.0).unwrap().indices().unwrap().is_empty());
            assert_eq!(transform.translation.x, chunk.coord.x as f32 * 1000.0);
        }
    }

    #[test]
    fn world_mode_parses_integer_chunk_and_settings() {
        let settings = WorldTerrainSettings::from_args(&args(&[
            "game",
            "--world-chunk=-4,12",
            "--world-dir=test-world",
            "--world-radius=2",
        ]))
        .unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.center, ChunkCoord::new(-4, 12));
        assert_eq!(settings.world_dir, PathBuf::from("test-world"));
        assert_eq!(settings.radius, 2);
    }

    #[test]
    fn world_mode_can_start_from_geographic_position() {
        let settings =
            WorldTerrainSettings::from_args(&args(&["game", "--world-latlon=-31.9505,115.8605"]))
                .unwrap();
        assert!(settings.enabled);
        let projected = GeographicCoordinate::new(-31.9505, 115.8605)
            .unwrap()
            .to_world()
            .unwrap();
        assert_eq!(settings.center, projected.chunk_coord().unwrap());
    }

    #[test]
    fn world_mode_rejects_ambiguous_and_invalid_settings() {
        assert!(WorldTerrainSettings::from_args(&args(&[
            "game",
            "--world-chunk=1,2",
            "--world-latlon=-31,115",
        ]))
        .is_err());
        assert!(WorldTerrainSettings::from_args(&args(&["game", "--world-chunk=1"])).is_err());
        assert!(WorldTerrainSettings::from_args(&args(&["game", "--world-radius=99",])).is_err());
    }

    #[test]
    fn projected_chunk_centres_use_a_local_render_origin() {
        let center = WorldCoordinate::new(412_000.0, -873_000.0)
            .unwrap()
            .chunk_coord()
            .unwrap();
        assert_eq!(center, ChunkCoord::new(412, -873));
        let east_neighbor = ChunkCoord::new(center.x + 1, center.z);
        let relative_x =
            (east_neighbor.x as i64 - center.x as i64) as f32 * CHUNK_SIZE_METRES as f32;
        assert_eq!(relative_x, 1_000.0);
    }
}
