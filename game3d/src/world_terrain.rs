//! Runtime loading and rendering of 1 km world terrain chunks.
//!
//! The default world generates missing terrain; `--world-chunk=x,z` (or
//! `--world-latlon=lat,lon`) previews saved chunks instead. The starting chunk
//! remains the local render origin as the neighbourhood moves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};

use crate::configuration::GameConfiguration;
use crate::generated_world::{ActiveGeneratedWorld, GeneratedWorld};
use crate::player::Player;
use crate::terrain::{
    TerrainPbrMaterial, mesh::build_world_chunk_mesh_with_climate, terrain_material,
    world_terrain_material,
};
use crate::vehicle::Driving;
use crate::world_chunks::{
    CHUNK_SIZE_METRES, ChunkCoord, MAX_NEIGHBORHOOD_RADIUS, WorldChunk, WorldChunkNeighborhood,
    WorldChunkStore, reconcile_shared_vertices,
};
use crate::world_coords::GeographicCoordinate;

/// CLI-selected persistent world area.
#[derive(Clone, Debug, Resource)]
pub struct WorldTerrainSettings {
    pub enabled: bool,
    pub world_dir: PathBuf,
    pub center: ChunkCoord,
    pub radius: u32,
    /// Generate missing terrain only for the new expandable world.
    pub procedural: bool,
    pub radius_override: bool,
}

impl Default for WorldTerrainSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            world_dir: PathBuf::from("world"),
            center: ChunkCoord::new(0, 0),
            radius: 1,
            procedural: false,
            radius_override: false,
        }
    }
}

impl WorldTerrainSettings {
    /// Parse `--world-chunk=x,z`, `--world-latlon=lat,lon`,
    /// `--world-dir=PATH`, and `--world-radius=N`.
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        let mut settings = Self {
            enabled: true,
            procedural: true,
            ..Self::default()
        };
        let mut explicit_center = false;
        let mut explicit_dir = false;
        let mut explicit_map = false;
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
                settings.procedural = false;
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
                settings.procedural = false;
            } else if let Some(value) = arg.strip_prefix("--world-dir=") {
                if value.trim().is_empty() {
                    return Err("--world-dir cannot be empty".to_string());
                }
                settings.world_dir = PathBuf::from(value);
                explicit_dir = true;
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
                settings.radius_override = true;
            } else if arg == "--map" || arg.starts_with("--map=") {
                explicit_map = true;
            }
        }
        if explicit_center && explicit_map {
            return Err("select either an authored map or a world chunk, not both".into());
        }
        if explicit_map {
            settings.enabled = false;
            settings.procedural = false;
        } else if !explicit_dir {
            settings.world_dir = if explicit_center {
                PathBuf::from("world")
            } else {
                default_world_dir()?
            };
        }
        Ok(settings)
    }
}

pub(crate) fn default_world_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        });
    root.map(|root| root.join("MilkToastTaco").join("maps").join("default"))
        .ok_or_else(|| "No user data directory is available for the expandable world".into())
}

struct StreamBatch {
    target: ChunkCoord,
    radius: u32,
    neighborhood: WorldChunkNeighborhood,
    meshes: BTreeMap<ChunkCoord, Mesh>,
    road_meshes: BTreeMap<crate::world_roads::RoadMeshKey, Mesh>,
    refreshed: BTreeSet<ChunkCoord>,
    replace_all: bool,
}

struct StreamBatchRequest {
    target: ChunkCoord,
    radius: u32,
    load_coords: Vec<ChunkCoord>,
    chunks: BTreeMap<ChunkCoord, WorldChunk>,
    expected_resolution: Option<u32>,
    mesh_height_range: (f32, f32),
    replace_all: bool,
}

/// Tag async terrain results so work from before a reset cannot be applied.
struct StreamTaskResult {
    generation: u64,
    result: Result<StreamBatch, String>,
}

#[derive(Resource)]
struct WorldStream {
    generator: Option<GeneratedWorld>,
    active_center: ChunkCoord,
    active_radius: u32,
    generation: u64,
    active_generation: u64,
    reset_notification_generation: Option<u64>,
    task: Option<Task<StreamTaskResult>>,
    requested: Option<(ChunkCoord, u32)>,
    startup_error: Option<String>,
    height_range: (f32, f32),
}

#[derive(SystemParam)]
struct WorldRoadAssets<'w> {
    types: Res<'w, crate::world_roads::RoadTypes>,
    materials: ResMut<'w, crate::world_roads::RoadMaterials>,
    standard_materials: ResMut<'w, Assets<StandardMaterial>>,
}

#[derive(SystemParam)]
struct WorldRoadRendering<'w, 's> {
    assets: WorldRoadAssets<'w>,
    chunks: Query<
        'w,
        's,
        (
            Entity,
            &'static crate::world_roads::WorldRoadChunk,
            &'static mut Mesh3d,
        ),
        Without<WorldTerrainChunk>,
    >,
}

#[derive(Default, Resource)]
pub(crate) struct WorldResetControl {
    pub(crate) confirmation_open: bool,
    pub(crate) requested: bool,
}

/// Identifies a terrain entity rendered from one persistent world chunk.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldTerrainChunk {
    pub coord: ChunkCoord,
}

/// Loads and streams the selected chunk neighbourhood.
pub struct WorldTerrainPlugin;

impl Plugin for WorldTerrainPlugin {
    fn build(&self, app: &mut App) {
        let settings = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .cloned()
            .unwrap_or_default();
        let mut startup_error = None;
        let generator = if settings.enabled && settings.procedural {
            match GeneratedWorld::open(&settings.world_dir) {
                Ok(generator) => Some(generator),
                Err(error) => {
                    crate::logging::error("world", &error);
                    startup_error = Some(error);
                    None
                }
            }
        } else {
            None
        };
        let (road_types, road_warnings) = if generator.is_some() {
            crate::world_roads::RoadTypes::open(&settings.world_dir)
        } else {
            (crate::world_roads::RoadTypes::default(), Vec::new())
        };
        for warning in road_warnings {
            crate::logging::warning("roads", &warning);
        }
        app.insert_resource(ActiveGeneratedWorld(generator.clone()));
        app.insert_resource(road_types)
            .init_resource::<crate::world_roads::RoadMaterials>();
        let radius = if settings.radius_override {
            settings.radius
        } else {
            app.world()
                .get_resource::<GameConfiguration>()
                .map_or(settings.radius, |config| config.render_distance)
        };
        let neighborhood = if settings.enabled && (!settings.procedural || generator.is_some()) {
            let started = Instant::now();
            let result = load_area(&settings, generator.as_ref(), settings.center, radius);
            crate::logging::note(
                "benchmark",
                &format!(
                    "World neighborhood load: {:.2} ms",
                    started.elapsed().as_secs_f64() * 1000.0
                ),
            );
            match result {
                Ok(neighborhood) => neighborhood,
                Err(error) => {
                    crate::logging::error(
                        "world",
                        &format!("Could not load chunk neighborhood: {error}"),
                    );
                    startup_error = Some(error);
                    empty_neighborhood(&settings)
                }
            }
        } else {
            empty_neighborhood(&settings)
        };
        let height_range = generator.as_ref().map_or_else(
            || height_range(&neighborhood.chunks),
            GeneratedWorld::height_range,
        );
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
            .insert_resource(WorldStream {
                generator,
                active_center: settings.center,
                active_radius: radius,
                generation: 0,
                active_generation: 0,
                reset_notification_generation: None,
                task: None,
                requested: None,
                startup_error,
                height_range,
            })
            .init_resource::<WorldResetControl>()
            .add_systems(Startup, (spawn_world_terrain, notify_world_startup_status))
            .add_systems(Update, (process_world_reset, stream_world).chain());
    }
}

fn notify_world_startup_status(
    stream: Res<WorldStream>,
    settings: Res<WorldTerrainSettings>,
    neighborhood: Res<WorldChunkNeighborhood>,
    notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
) {
    if let Some(mut notifications) = notifications {
        if let Some(error) = &stream.startup_error {
            notifications.notify_with_level(
                crate::notifications::NotificationLevel::Error,
                format!("The world could not be loaded: {error}"),
            );
        } else if settings.enabled && !neighborhood.chunks.contains_key(&settings.center) {
            notifications.notify_with_level(
                crate::notifications::NotificationLevel::Error,
                "No terrain is available at the starting location. Check the game log.",
            );
        } else if settings.enabled {
            notifications.notify_with_level(
                crate::notifications::NotificationLevel::Success,
                "World loaded successfully.",
            );
        }
    }
}

/// Replace the seed and clear saved chunks, restoring them if saving fails.
fn regenerate_world(
    settings: &WorldTerrainSettings,
    generator: &GeneratedWorld,
) -> Result<(GeneratedWorld, Option<String>), String> {
    let store = WorldChunkStore::new(&settings.world_dir);
    let backup = store.stage_chunks_for_reset()?;
    let regenerated = match generator.reseed_and_save(&settings.world_dir) {
        Ok(regenerated) => regenerated,
        Err(error) => {
            return match store.restore_staged_chunks(backup.as_deref()) {
                Ok(()) => Err(error),
                Err(restore_error) => Err(format!("{error}; {restore_error}")),
            };
        }
    };
    let cleanup_warning = store.discard_staged_chunks(backup.as_deref()).err();
    Ok((regenerated, cleanup_warning))
}

fn process_world_reset(
    settings: Res<WorldTerrainSettings>,
    mut reset: ResMut<WorldResetControl>,
    mut stream: ResMut<WorldStream>,
    mut notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
) {
    if !reset.requested {
        return;
    }
    reset.requested = false;
    if !settings.enabled || !settings.procedural {
        if let Some(notifications) = &mut notifications {
            notifications.notify_with_level(
                crate::notifications::NotificationLevel::Error,
                "World regeneration is only available in the expandable world.",
            );
        }
        return;
    }
    let Some(generator) = stream.generator.as_ref() else {
        if let Some(notifications) = &mut notifications {
            notifications.notify_with_level(
                crate::notifications::NotificationLevel::Error,
                "The world could not be regenerated because its definition is unavailable.",
            );
        }
        return;
    };
    match regenerate_world(&settings, generator) {
        Ok((generator, cleanup_warning)) => {
            stream.generator = Some(generator);
            // Invalidate any in-flight neighborhood built from the previous seed.
            stream.generation = stream.generation.wrapping_add(1);
            stream.requested = None;
            stream.startup_error = None;
            stream.reset_notification_generation = Some(stream.generation);
            if let Some(error) = cleanup_warning {
                crate::logging::warning("world", &error);
                if let Some(notifications) = &mut notifications {
                    notifications.notify_with_level(
                        crate::notifications::NotificationLevel::Warning,
                        "The new world is ready, but some old chunk data could not be cleaned up.",
                    );
                }
            }
        }
        Err(error) => {
            crate::logging::error("world", &format!("Could not regenerate the world: {error}"));
            if let Some(notifications) = &mut notifications {
                notifications.notify_with_level(
                    crate::notifications::NotificationLevel::Error,
                    format!("The world could not be regenerated: {error}"),
                );
            }
        }
    }
}

fn load_area(
    settings: &WorldTerrainSettings,
    generator: Option<&GeneratedWorld>,
    target: ChunkCoord,
    radius: u32,
) -> Result<WorldChunkNeighborhood, String> {
    let store = WorldChunkStore::new(&settings.world_dir);
    let mut area = store.load_neighborhood(target, radius)?;
    if let Some(generator) = generator {
        for dz in -(radius as i64)..=radius as i64 {
            for dx in -(radius as i64)..=radius as i64 {
                let Some(x) = i32::try_from(target.x as i64 + dx).ok() else {
                    continue;
                };
                let Some(z) = i32::try_from(target.z as i64 + dz).ok() else {
                    continue;
                };
                let coord = ChunkCoord::new(x, z);
                if area.chunks.contains_key(&coord) {
                    continue;
                }
                // Never replace a corrupt or incompatible saved chunk with generated data.
                match store.load_chunk(coord) {
                    Ok(None) => {
                        let generated = generator.generate(coord)?;
                        if area
                            .chunks
                            .values()
                            .next()
                            .is_none_or(|c| c.resolution == generated.resolution)
                        {
                            area.chunks.insert(coord, generated);
                        } else {
                            area.warnings.push(format!(
                                "skipping generated chunk ({x}, {z}): incompatible resolution"
                            ));
                        }
                    }
                    Ok(Some(_)) => {}
                    Err(error) => area
                        .warnings
                        .push(format!("skipping chunk ({x}, {z}): {error}")),
                }
            }
        }
        let adjusted = reconcile_shared_vertices(&mut area.chunks);
        if adjusted > 0 {
            area.warnings.push(format!(
                "reconciled {adjusted} saved/generated shared terrain vertices"
            ));
        }
    }
    // The local render origin must not move when the streaming target changes.
    area.center = settings.center;
    Ok(area)
}

fn build_batch(
    settings: &WorldTerrainSettings,
    generator: Option<&GeneratedWorld>,
    road_types: &crate::world_roads::RoadTypes,
    request: StreamBatchRequest,
) -> Result<StreamBatch, String> {
    let StreamBatchRequest {
        target,
        radius,
        load_coords,
        mut chunks,
        expected_resolution,
        mesh_height_range,
        replace_all,
    } = request;
    let store = WorldChunkStore::new(&settings.world_dir);
    let existing_chunks = chunks.clone();
    let mut warnings = Vec::new();
    let mut expected_resolution = expected_resolution;
    let mut loaded = BTreeSet::new();
    let mut saved_chunks = Vec::new();
    let mut missing_coords = Vec::new();
    for coord in load_coords {
        match store.load_chunk(coord) {
            Ok(Some(chunk)) => saved_chunks.push((coord, chunk)),
            Ok(None) => missing_coords.push(coord),
            Err(error) => {
                warnings.push(format!(
                    "skipping chunk ({}, {}): {error}",
                    coord.x, coord.z
                ));
            }
        }
    }
    if expected_resolution.is_none() {
        expected_resolution = saved_chunks.first().map(|(_, chunk)| chunk.resolution);
    }
    for (coord, chunk) in saved_chunks {
        if let Some(resolution) = expected_resolution {
            if chunk.resolution != resolution {
                warnings.push(format!(
                    "skipping chunk ({}, {}): resolution {} differs from loaded neighborhood resolution {}",
                    coord.x, coord.z, chunk.resolution, resolution
                ));
                continue;
            }
        } else {
            expected_resolution = Some(chunk.resolution);
        }
        chunks.insert(coord, chunk);
        loaded.insert(coord);
    }
    if let Some(generator) = generator {
        for coord in missing_coords {
            let chunk = generator.generate(coord)?;
            if let Some(resolution) = expected_resolution {
                if chunk.resolution != resolution {
                    warnings.push(format!(
                        "skipping generated chunk ({}, {}): incompatible resolution",
                        coord.x, coord.z
                    ));
                    continue;
                }
            } else {
                expected_resolution = Some(chunk.resolution);
            }
            chunks.insert(coord, chunk);
            loaded.insert(coord);
        }
    }

    if loaded.is_empty() {
        return Ok(StreamBatch {
            target,
            radius,
            neighborhood: WorldChunkNeighborhood {
                center: settings.center,
                radius,
                chunks: BTreeMap::new(),
                warnings,
            },
            meshes: BTreeMap::new(),
            road_meshes: BTreeMap::new(),
            refreshed: BTreeSet::new(),
            replace_all,
        });
    }

    let adjusted = reconcile_shared_vertices(&mut chunks);
    if adjusted > 0 {
        warnings.push(format!(
            "reconciled {adjusted} saved/generated shared terrain vertices"
        ));
    }

    // New edge data changes the normals of adjacent meshes, including diagonal
    // chunks that share a corner; all other resident meshes remain untouched.
    let mut refresh_candidates = loaded.clone();
    for coord in chunks.keys().copied() {
        if loaded.iter().any(|new| chunk_distance(coord, *new) <= 1) {
            refresh_candidates.insert(coord);
        }
    }
    let mesh_height_range = if mesh_height_range.0.is_finite() && mesh_height_range.1.is_finite() {
        mesh_height_range
    } else {
        height_range(&chunks)
    };
    let mut meshes = BTreeMap::new();
    let mut refreshed = BTreeSet::new();
    for coord in &refresh_candidates {
        let Some(chunk) = chunks.get(coord) else {
            continue;
        };
        match build_world_chunk_mesh_with_climate(chunk, &chunks, mesh_height_range, generator) {
            Ok(mesh) => {
                meshes.insert(*coord, mesh);
                refreshed.insert(*coord);
            }
            Err(error) => warnings.push(format!(
                "could not mesh chunk ({}, {}): {error}",
                coord.x, coord.z
            )),
        }
    }

    let road_chunks = refreshed
        .iter()
        .filter_map(|coord| chunks.get(coord).cloned().map(|chunk| (*coord, chunk)))
        .collect::<BTreeMap<_, _>>();
    let (road_meshes, road_warnings) = if let Some(generator) = generator {
        crate::world_roads::build_neighborhood_meshes(&road_chunks, generator, road_types)
    } else {
        (BTreeMap::new(), Vec::new())
    };
    warnings.extend(road_warnings);

    // Return only new or seam-adjusted chunk data. Unchanged resident chunks
    // stay in the main resource without a full-neighborhood clone or reload.
    let changed_chunks = chunks
        .iter()
        .filter_map(|(coord, chunk)| {
            let changed = loaded.contains(coord)
                || existing_chunks
                    .get(coord)
                    .is_some_and(|existing| existing != chunk);
            (refreshed.contains(coord) && changed).then(|| (*coord, (*chunk).clone()))
        })
        .collect();
    Ok(StreamBatch {
        target,
        radius,
        neighborhood: WorldChunkNeighborhood {
            center: settings.center,
            radius,
            chunks: changed_chunks,
            warnings,
        },
        meshes,
        road_meshes,
        refreshed,
        replace_all,
    })
}

fn chunk_distance(a: ChunkCoord, b: ChunkCoord) -> i64 {
    (a.x as i64 - b.x as i64)
        .abs()
        .max((a.z as i64 - b.z as i64).abs())
}

fn neighborhood_coords(center: ChunkCoord, radius: u32) -> BTreeSet<ChunkCoord> {
    let radius = radius as i64;
    let mut coords = BTreeSet::new();
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            let Some(x) = i32::try_from(center.x as i64 + dx).ok() else {
                continue;
            };
            let Some(z) = i32::try_from(center.z as i64 + dz).ok() else {
                continue;
            };
            coords.insert(ChunkCoord::new(x, z));
        }
    }
    coords
}

fn height_range(chunks: &BTreeMap<ChunkCoord, WorldChunk>) -> (f32, f32) {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for chunk in chunks.values() {
        for &height in &chunk.heights {
            min = min.min(height);
            max = max.max(height);
        }
    }
    (min, max)
}

#[allow(clippy::too_many_arguments)]
fn stream_world(
    mut commands: Commands,
    settings: Res<WorldTerrainSettings>,
    config: Res<GameConfiguration>,
    driving: Res<Driving>,
    players: Query<&Transform, With<Player>>,
    transforms: Query<&Transform, Without<Player>>,
    mut stream: ResMut<WorldStream>,
    mut neighborhood: ResMut<WorldChunkNeighborhood>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainPbrMaterial>>,
    asset_server: Res<AssetServer>,
    mut road_rendering: WorldRoadRendering,
    mut notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
    mut chunks: Query<
        (Entity, &WorldTerrainChunk, &mut Mesh3d),
        Without<crate::world_roads::WorldRoadChunk>,
    >,
    mut active_world: ResMut<ActiveGeneratedWorld>,
) {
    if !settings.enabled || (settings.procedural && stream.generator.is_none()) {
        return;
    }
    let position = driving
        .vehicle
        .and_then(|entity| transforms.get(entity).ok())
        .or_else(|| players.iter().next());
    let Some(position) = position else {
        return;
    };
    let (origin_x, origin_z) = settings.center.world_origin_metres();
    let target = match ChunkCoord::from_world_position(
        origin_x + CHUNK_SIZE_METRES * 0.5 + f64::from(position.translation.x),
        origin_z + CHUNK_SIZE_METRES * 0.5 + f64::from(position.translation.z),
    ) {
        Ok(target) => target,
        Err(error) => {
            crate::logging::warning("world", &error);
            return;
        }
    };
    let radius = if settings.radius_override {
        settings.radius
    } else {
        config.render_distance
    };
    if let Some(task) = &mut stream.task {
        if let Some(result) = future::block_on(future::poll_once(task)) {
            stream.task = None;
            if result.generation != stream.generation {
                stream.requested = None;
            } else {
                match result.result {
                    Ok(mut batch) if batch.target == target && batch.radius == radius => {
                        for warning in &batch.neighborhood.warnings {
                            crate::logging::warning("world", warning);
                        }
                        let desired = neighborhood_coords(target, radius);
                        if batch.replace_all {
                            neighborhood.chunks.clear();
                        }
                        neighborhood
                            .chunks
                            .retain(|coord, _| desired.contains(coord));
                        neighborhood.chunks.append(&mut batch.neighborhood.chunks);
                        neighborhood.center = settings.center;
                        neighborhood.radius = radius;
                        neighborhood.warnings = std::mem::take(&mut batch.neighborhood.warnings);
                        let center_loaded = neighborhood.chunks.contains_key(&target);
                        if !center_loaded {
                            if let Some(notifications) = &mut notifications {
                                notifications.notify_with_level(
                                    crate::notifications::NotificationLevel::Error,
                                    "Terrain at your location could not be loaded. Check the game log.",
                                );
                            }
                        }
                        let mut pending = batch.meshes;
                        for (entity, chunk, mut handle) in &mut chunks {
                            if batch.replace_all || !desired.contains(&chunk.coord) {
                                commands.entity(entity).despawn();
                            } else if let Some(mesh) = pending.remove(&chunk.coord) {
                                *handle = Mesh3d(meshes.add(mesh));
                            } else if batch.refreshed.contains(&chunk.coord) {
                                commands.entity(entity).despawn();
                            }
                        }
                        for (entity, road, mut handle) in &mut road_rendering.chunks {
                            let key = (road.coord, road.road_type.clone(), road.surface);
                            if batch.replace_all
                                || !desired.contains(&road.coord)
                                || (batch.refreshed.contains(&road.coord)
                                    && !batch.road_meshes.contains_key(&key))
                            {
                                commands.entity(entity).despawn();
                            } else if let Some(mesh) = batch.road_meshes.remove(&key) {
                                *handle = Mesh3d(meshes.add(mesh));
                            }
                        }
                        if !pending.is_empty() {
                            let material = world_terrain_material(&asset_server, &mut materials);
                            for (coord, mesh) in pending {
                                let x = (coord.x as i64 - settings.center.x as i64) as f32
                                    * CHUNK_SIZE_METRES as f32;
                                let z = (coord.z as i64 - settings.center.z as i64) as f32
                                    * CHUNK_SIZE_METRES as f32;
                                commands.spawn((
                                    WorldTerrainChunk { coord },
                                    Mesh3d(meshes.add(mesh)),
                                    MeshMaterial3d(material.clone()),
                                    Transform::from_xyz(x, 0.0, z),
                                ));
                            }
                        }
                        if !batch.road_meshes.is_empty() {
                            for ((coord, road_type_id, surface), mesh) in batch.road_meshes {
                                let Some(road_type) =
                                    road_rendering.assets.types.get(&road_type_id)
                                else {
                                    crate::logging::warning(
                                        "roads",
                                        &format!(
                                            "unknown road type '{road_type_id}' in mesh batch"
                                        ),
                                    );
                                    continue;
                                };
                                let material = crate::world_roads::road_material(
                                    road_type,
                                    surface,
                                    &asset_server,
                                    &mut road_rendering.assets.standard_materials,
                                    &mut road_rendering.assets.materials,
                                );
                                let x = (coord.x as i64 - settings.center.x as i64) as f64
                                    * CHUNK_SIZE_METRES;
                                let z = (coord.z as i64 - settings.center.z as i64) as f64
                                    * CHUNK_SIZE_METRES;
                                commands.spawn((
                                    crate::world_roads::WorldRoadChunk {
                                        coord,
                                        road_type: road_type_id,
                                        surface,
                                    },
                                    Mesh3d(meshes.add(mesh)),
                                    MeshMaterial3d(material),
                                    Transform::from_xyz(x as f32, 0.0, z as f32),
                                ));
                            }
                        }
                        active_world.0 = stream.generator.clone();
                        stream.active_center = target;
                        stream.active_radius = radius;
                        stream.active_generation = result.generation;
                        stream.requested = None;
                        if stream.reset_notification_generation == Some(result.generation) {
                            stream.reset_notification_generation = None;
                            if center_loaded {
                                if let Some(notifications) = &mut notifications {
                                    notifications.notify_with_level(
                                        crate::notifications::NotificationLevel::Success,
                                        "Your world has been regenerated with a new seed.",
                                    );
                                }
                            }
                        }
                    }
                    Ok(_) => {
                        stream.requested = None;
                    }
                    Err(error) => {
                        crate::logging::error(
                            "world",
                            &format!("Could not stream terrain: {error}"),
                        );
                        if let Some(notifications) = &mut notifications {
                            notifications.notify_with_level(
                                crate::notifications::NotificationLevel::Error,
                                format!("Could not load nearby terrain: {error}"),
                            );
                        }
                        if stream.reset_notification_generation == Some(result.generation) {
                            stream.reset_notification_generation = None;
                        }
                        // Avoid retrying a failed request every frame.
                        stream.requested = Some((target, radius));
                    }
                }
            }
        }
    }
    if stream.task.is_none()
        && stream
            .requested
            .is_some_and(|request| request != (target, radius))
    {
        stream.requested = None;
    }
    if stream.task.is_none()
        && (target != stream.active_center
            || radius != stream.active_radius
            || stream.generation != stream.active_generation)
        && stream.requested != Some((target, radius))
    {
        let replace_all = stream.generation != stream.active_generation;
        let desired = neighborhood_coords(target, radius);
        let load_coords = desired
            .iter()
            .filter(|coord| replace_all || !neighborhood.chunks.contains_key(coord))
            .copied()
            .collect::<Vec<_>>();
        if load_coords.is_empty() && !replace_all {
            neighborhood
                .chunks
                .retain(|coord, _| desired.contains(coord));
            neighborhood.center = settings.center;
            neighborhood.radius = radius;
            neighborhood.warnings.clear();
            for (entity, chunk, _) in &mut chunks {
                if !desired.contains(&chunk.coord) {
                    commands.entity(entity).despawn();
                }
            }
            for (entity, road, _) in &mut road_rendering.chunks {
                if !desired.contains(&road.coord) {
                    commands.entity(entity).despawn();
                }
            }
            stream.active_center = target;
            stream.active_radius = radius;
            stream.active_generation = stream.generation;
            stream.requested = None;
        } else {
            let mut context_coords = BTreeSet::new();
            for coord in &load_coords {
                for dz in -2_i64..=2 {
                    for dx in -2_i64..=2 {
                        let Some(x) = i32::try_from(coord.x as i64 + dx).ok() else {
                            continue;
                        };
                        let Some(z) = i32::try_from(coord.z as i64 + dz).ok() else {
                            continue;
                        };
                        let candidate = ChunkCoord::new(x, z);
                        if desired.contains(&candidate) {
                            context_coords.insert(candidate);
                        }
                    }
                }
            }
            let existing_context = if replace_all {
                BTreeMap::new()
            } else {
                neighborhood
                    .chunks
                    .iter()
                    .filter(|(coord, _)| context_coords.contains(coord))
                    .map(|(coord, chunk)| (*coord, chunk.clone()))
                    .collect()
            };
            let expected_resolution = if replace_all {
                None
            } else {
                neighborhood
                    .chunks
                    .iter()
                    .find_map(|(coord, chunk)| desired.contains(coord).then_some(chunk.resolution))
            };
            let settings = settings.clone();
            let generator = stream.generator.clone();
            let road_types = road_rendering.assets.types.as_ref().clone();
            let has_retained_chunks = neighborhood
                .chunks
                .keys()
                .any(|coord| desired.contains(coord));
            let mesh_height_range = if stream.generator.is_some() || has_retained_chunks {
                stream.height_range
            } else {
                (f32::INFINITY, f32::NEG_INFINITY)
            };
            let generation = stream.generation;
            stream.requested = Some((target, radius));
            stream.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                StreamTaskResult {
                    generation,
                    result: build_batch(
                        &settings,
                        generator.as_ref(),
                        &road_types,
                        StreamBatchRequest {
                            target,
                            radius,
                            load_coords,
                            chunks: existing_context,
                            expected_resolution,
                            mesh_height_range,
                            replace_all,
                        },
                    ),
                }
            }));
        }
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
    stream: Option<Res<WorldStream>>,
    mut road_assets: WorldRoadAssets,
) {
    if neighborhood.chunks.is_empty() {
        return;
    }
    let (height_min, height_max) = stream
        .as_ref()
        .and_then(|stream| stream.generator.as_ref())
        .map_or_else(
            || height_range(&neighborhood.chunks),
            GeneratedWorld::height_range,
        );
    let material = terrain_material(&asset_server, &mut materials);

    let mut benchmark = crate::benchmark::TerrainBenchmark::default();
    for (coord, chunk) in &neighborhood.chunks {
        crate::logging::debug(
            "benchmark",
            &format!(
                "World chunk ({}, {}): height payload {} bytes",
                coord.x,
                coord.z,
                chunk.heights.len() * std::mem::size_of::<f32>()
            ),
        );
        let started = Instant::now();
        let result = build_world_chunk_mesh_with_climate(
            chunk,
            &neighborhood.chunks,
            (height_min, height_max),
            stream.as_ref().and_then(|stream| stream.generator.as_ref()),
        );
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
    if let Some(generator) = stream.as_ref().and_then(|stream| stream.generator.as_ref()) {
        let (road_meshes, warnings) = crate::world_roads::build_neighborhood_meshes(
            &neighborhood.chunks,
            generator,
            &road_assets.types,
        );
        for warning in warnings {
            crate::logging::warning("roads", &warning);
        }
        for ((coord, road_type_id, surface), mesh) in road_meshes {
            let Some(road_type) = road_assets.types.get(&road_type_id) else {
                crate::logging::warning("roads", &format!("unknown road type '{road_type_id}'"));
                continue;
            };
            let material = crate::world_roads::road_material(
                road_type,
                surface,
                &asset_server,
                &mut road_assets.standard_materials,
                &mut road_assets.materials,
            );
            let translation_x =
                (coord.x as i64 - neighborhood.center.x as i64) as f64 * CHUNK_SIZE_METRES;
            let translation_z =
                (coord.z as i64 - neighborhood.center.z as i64) as f64 * CHUNK_SIZE_METRES;
            commands.spawn((
                crate::world_roads::WorldRoadChunk {
                    coord,
                    road_type: road_type_id,
                    surface,
                },
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material),
                Transform::from_xyz(translation_x as f32, 0.0, translation_z as f32),
            ));
        }
    }
    benchmark.report("World terrain");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_chunks::WorldChunk;
    use crate::world_coords::WorldCoordinate;
    use bevy::asset::{AssetApp, AssetPlugin};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn test_directory() -> PathBuf {
        std::env::temp_dir().join(format!(
            "mtt-stream-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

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
            ]
            .into_iter()
            .collect(),
            warnings: Vec::new(),
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<TerrainPbrMaterial>()
            .init_resource::<crate::world_roads::RoadMaterials>()
            .insert_resource(crate::world_roads::RoadTypes::default())
            .insert_resource(neighborhood)
            .add_systems(Startup, spawn_world_terrain);
        app.update();
        let mut query = app
            .world_mut()
            .query::<(&WorldTerrainChunk, &Mesh3d, &Transform)>();
        let entities: Vec<_> = query.iter(app.world()).collect();
        assert_eq!(entities.len(), 2);
        for (chunk, mesh, transform) in entities {
            assert!(
                !app.world()
                    .resource::<Assets<Mesh>>()
                    .get(&mesh.0)
                    .unwrap()
                    .indices()
                    .unwrap()
                    .is_empty()
            );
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

        let maximum =
            WorldTerrainSettings::from_args(&args(&["game", "--world-radius=15"])).unwrap();
        assert_eq!(maximum.radius, MAX_NEIGHBORHOOD_RADIUS);
        assert!(WorldTerrainSettings::from_args(&args(&["game", "--world-radius=16"])).is_err());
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
        assert!(
            WorldTerrainSettings::from_args(&args(&[
                "game",
                "--world-chunk=1,2",
                "--world-latlon=-31,115",
            ]))
            .is_err()
        );
        assert!(WorldTerrainSettings::from_args(&args(&["game", "--world-chunk=1"])).is_err());
        assert!(WorldTerrainSettings::from_args(&args(&["game", "--world-radius=99",])).is_err());
    }

    #[test]
    fn default_world_and_explicit_authored_map_are_separate() {
        let world = WorldTerrainSettings::from_args(&args(&["game"])).unwrap();
        assert!(world.enabled && world.procedural);
        let map = WorldTerrainSettings::from_args(&args(&["game", "--map=default_hills"])).unwrap();
        assert!(!map.enabled);
        assert!(
            WorldTerrainSettings::from_args(&args(&[
                "game",
                "--map=default_hills",
                "--world-chunk=0,0"
            ]))
            .is_err()
        );
    }

    #[test]
    fn streaming_moves_and_resizes_the_loaded_area() {
        let root = test_directory();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("world.xml"),
            r#"<world version="1" seed="3" resolution="4" height_scale="20" wavelength="4000" />"#,
        )
        .unwrap();
        let settings = WorldTerrainSettings {
            enabled: true,
            procedural: true,
            world_dir: root.clone(),
            ..default()
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<TerrainPbrMaterial>()
            .init_resource::<crate::notifications::NotificationCenter>()
            .insert_resource(settings)
            .insert_resource(GameConfiguration::default())
            .init_resource::<Driving>()
            .add_plugins(WorldTerrainPlugin);
        let player = app.world_mut().spawn((Player, Transform::default())).id();
        app.update();
        assert_eq!(
            app.world()
                .resource::<WorldChunkNeighborhood>()
                .chunks
                .len(),
            9
        );
        assert!(
            app.world()
                .resource::<crate::notifications::NotificationCenter>()
                .contains_message("World loaded successfully.")
        );
        let unchanged_mesh = {
            let mut terrain = app.world_mut().query::<(&WorldTerrainChunk, &Mesh3d)>();
            terrain
                .iter(app.world())
                .find(|(chunk, _)| chunk.coord == ChunkCoord::new(0, 0))
                .map(|(_, mesh)| mesh.0.id())
                .unwrap()
        };
        assert!(root.join("roads.xml").is_file());
        let mut roads = app
            .world_mut()
            .query::<&crate::world_roads::WorldRoadChunk>();
        assert!(roads.iter(app.world()).count() > 0);
        assert!(roads
            .iter(app.world())
            .any(|road| { road.surface == crate::world_roads::RoadSurface::Road }));
        assert!(roads
            .iter(app.world())
            .any(|road| { road.surface == crate::world_roads::RoadSurface::Shoulder }));
        app.world_mut()
            .get_mut::<Transform>(player)
            .unwrap()
            .translation
            .x = 1_000.0;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            if app.world().resource::<WorldStream>().active_center == ChunkCoord::new(1, 0) {
                break;
            }
            assert!(Instant::now() < deadline, "streaming did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let loaded_coords = {
            let area = app.world().resource::<WorldChunkNeighborhood>();
            assert_eq!(area.chunks.len(), 9);
            assert!(area.chunks.contains_key(&ChunkCoord::new(2, 0)));
            assert!(!area.chunks.contains_key(&ChunkCoord::new(-1, 0)));
            assert!(area.contains_render_position(1_000.0, 0.0));
            area.chunks.keys().copied().collect::<Vec<_>>()
        };
        let current_mesh = {
            let mut terrain = app.world_mut().query::<(&WorldTerrainChunk, &Mesh3d)>();
            terrain
                .iter(app.world())
                .find(|(chunk, _)| chunk.coord == ChunkCoord::new(0, 0))
                .map(|(_, mesh)| mesh.0.id())
                .unwrap()
        };
        assert_eq!(
            current_mesh, unchanged_mesh,
            "streaming should keep unaffected terrain mesh assets"
        );
        let mut road_chunks = app
            .world_mut()
            .query::<&crate::world_roads::WorldRoadChunk>();
        assert!(
            road_chunks
                .iter(app.world())
                .all(|road| loaded_coords.contains(&road.coord))
        );

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .render_distance = 2;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            if app.world().resource::<WorldStream>().active_radius == 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "render distance change did not finish"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            app.world()
                .resource::<WorldChunkNeighborhood>()
                .chunks
                .len(),
            25
        );

        let center = ChunkCoord::new(1, 0);
        let old_heights = app.world().resource::<WorldChunkNeighborhood>().chunks[&center]
            .heights
            .clone();
        app.world_mut()
            .resource_mut::<WorldResetControl>()
            .requested = true;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            let stream = app.world().resource::<WorldStream>();
            if stream.generation > 0 && stream.active_generation == stream.generation {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "world regeneration did not finish"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_ne!(
            app.world().resource::<WorldChunkNeighborhood>().chunks[&center].heights,
            old_heights
        );
        assert!(
            app.world()
                .resource::<crate::notifications::NotificationCenter>()
                .contains_message("Your world has been regenerated with a new seed.")
        );
        let remote_coord = ChunkCoord::new(10, 0);
        WorldChunkStore::new(&root)
            .save_chunk(&WorldChunk::blank(remote_coord, 8).unwrap())
            .unwrap();
        app.world_mut()
            .get_mut::<Transform>(player)
            .unwrap()
            .translation
            .x = 9_500.0;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            if app.world().resource::<WorldStream>().active_center == remote_coord {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "streaming did not load a disjoint neighborhood"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let remote_area = app.world().resource::<WorldChunkNeighborhood>();
        assert_eq!(remote_area.chunks.len(), 1);
        assert_eq!(remote_area.chunks[&remote_coord].resolution, 8);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saved_chunks_take_precedence_and_corrupt_chunks_are_not_generated() {
        let root = test_directory();
        let generator = GeneratedWorld::open(&root).unwrap();
        let store = WorldChunkStore::new(&root);
        let mut saved = WorldChunk::blank(ChunkCoord::new(0, 0), 64).unwrap();
        saved.heights.fill(42.0);
        store.save_chunk(&saved).unwrap();
        let corrupt = ChunkCoord::new(1, 0);
        std::fs::create_dir_all(store.chunk_dir(corrupt)).unwrap();
        let settings = WorldTerrainSettings {
            world_dir: root.clone(),
            ..default()
        };
        let area = load_area(&settings, Some(&generator), ChunkCoord::new(0, 0), 1).unwrap();
        assert_eq!(
            area.chunks[&saved.coord]
                .sample_height(500.0, 500.0)
                .unwrap(),
            42.0
        );
        assert!(!area.chunks.contains_key(&corrupt));
        assert!(!area.warnings.is_empty());
        std::fs::remove_dir_all(root).unwrap();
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
