//! Session-only visual tyre wear, driven by loaded vehicle wheel contacts.

use std::collections::{HashMap, HashSet};

use avian3d::prelude::{LinearVelocity, PhysicsSystems};
use bevy::asset::{AssetEvent, AssetEventSystems, AssetId, RenderAssetUsages};
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::mesh::{PrimitiveTopology, VertexAttributeValues};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};

use crate::configuration::GameConfiguration;
use crate::editor::EditorState;
use crate::maps::{MapDef, find_maps_dir};
use crate::roads::{SurfaceVertex, clip_triangle, road_track_exclusions};
use crate::terrain::TerrainChunk;
use crate::vehicle::{Vehicle, VehicleState, drive_vehicles};
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

const CELL: f32 = 0.25;
const PAGE_CELLS: i32 = 32;
const SAMPLE_STEP: f32 = 0.10;
const MAX_JUMP: f32 = 2.0;
const MAX_PAGES: usize = 4096;
const REBUILD_INTERVAL: f64 = 0.15;
const MAX_REBUILDS_PER_FRAME: usize = 2;
const MAX_INDEX_TASKS: usize = 2;
const MAX_NEW_SURFACES_PER_FRAME: usize = 2;
const SURFACE_OFFSET: f32 = 0.01;
const INDEX_CELL: f32 = 2.0;
const MAX_INDEX_CELLS_PER_TRIANGLE: i64 = 64;

#[derive(Clone, Copy)]
struct SurfaceTriangle {
    vertices: [SurfaceVertex; 3],
    rock: [f32; 3],
}

struct TerrainSurface {
    mesh: AssetId<Mesh>,
    transform: Transform,
    bounds: Option<(Vec2, Vec2)>,
    bin_size: f32,
    triangles: Option<Vec<SurfaceTriangle>>,
    bins: HashMap<IVec2, Vec<usize>>,
    large: Vec<usize>,
    revision: u64,
    stale: bool,
}

#[derive(Resource, Default)]
pub(crate) struct SurfaceCache {
    entries: HashMap<Entity, TerrainSurface>,
    jobs: HashMap<Entity, SurfaceIndexJob>,
    next_revision: u64,
}

struct SurfaceIndexJob {
    revision: u64,
    task: Task<Result<TerrainSurface, String>>,
}

impl TerrainSurface {
    fn new(id: AssetId<Mesh>, mesh: &Mesh, transform: &Transform) -> Result<Self, String> {
        let points = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|v| v.as_float3())
            .ok_or("terrain mesh has no positions")?;
        let bounds = points.iter().fold(None, |bounds: Option<(Vec2, Vec2)>, p| {
            let p = transform.transform_point(Vec3::from_array(*p)).xz();
            Some(bounds.map_or((p, p), |(min, max)| (min.min(p), max.max(p))))
        });
        Ok(Self {
            mesh: id,
            transform: *transform,
            bounds,
            bin_size: INDEX_CELL,
            triangles: None,
            bins: HashMap::new(),
            large: Vec::new(),
            revision: 0,
            stale: true,
        })
    }

    fn build_index(&mut self, mesh: &Mesh) -> Result<(), String> {
        if self.triangles.is_some() {
            return Ok(());
        }
        let points = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|v| v.as_float3())
            .ok_or("terrain mesh has no positions")?;
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .and_then(|v| v.as_float3())
            .ok_or("terrain mesh has no normals")?;
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            return Err("terrain mesh has no surface weights".to_string());
        };
        let indices = mesh.indices().ok_or("terrain mesh has no indices")?;
        if let Some((min, max)) = self.bounds {
            let size = max - min;
            let average_area = size.x * size.y / (indices.len() / 3).max(1) as f32;
            self.bin_size = (average_area.sqrt() * 2.0).max(INDEX_CELL);
        }
        let mut indices = indices.iter();
        let mut triangles = Vec::new();
        let mut bins: HashMap<IVec2, Vec<usize>> = HashMap::new();
        let mut large = Vec::new();
        while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
            let mut vertices = [SurfaceVertex {
                position: Vec3::ZERO,
                normal: Vec3::Y,
            }; 3];
            let mut rock = [0.0; 3];
            for (slot, index) in [a, b, c].into_iter().enumerate() {
                let (Some(point), Some(normal), Some(color)) =
                    (points.get(index), normals.get(index), colors.get(index))
                else {
                    return Err("terrain mesh has an invalid vertex index".to_string());
                };
                vertices[slot] = SurfaceVertex {
                    position: self.transform.transform_point(Vec3::from_array(*point)),
                    normal: self.transform.rotation * Vec3::from_array(*normal),
                };
                rock[slot] = color[3];
            }
            let p = vertices.map(|v| v.position);
            let min = index_cell(
                p[0].xz().min(p[1].xz()).min(p[2].xz()) - Vec2::splat(0.001),
                self.bin_size,
            );
            let max = index_cell(
                p[0].xz().max(p[1].xz()).max(p[2].xz()) + Vec2::splat(0.001),
                self.bin_size,
            );
            let width = i64::from(max.x) - i64::from(min.x) + 1;
            let height = i64::from(max.y) - i64::from(min.y) + 1;
            let index = triangles.len();
            triangles.push(SurfaceTriangle { vertices, rock });
            if width.saturating_mul(height) > MAX_INDEX_CELLS_PER_TRIANGLE {
                large.push(index);
            } else {
                for z in min.y..=max.y {
                    for x in min.x..=max.x {
                        bins.entry(IVec2::new(x, z)).or_default().push(index);
                    }
                }
            }
        }
        self.triangles = Some(triangles);
        self.bins = bins;
        self.large = large;
        Ok(())
    }

    fn overlaps(&self, min: Vec2, max: Vec2) -> bool {
        self.bounds.is_some_and(|(lo, hi)| {
            hi.x >= min.x && lo.x <= max.x && hi.y >= min.y && lo.y <= max.y
        })
    }
}

fn index_cell(point: Vec2, size: f32) -> IVec2 {
    (point / size).floor().as_ivec2()
}

impl SurfaceCache {
    fn new_revision(&mut self) -> u64 {
        self.next_revision = self.next_revision.wrapping_add(1);
        self.next_revision
    }

    fn mark_changed(&mut self, entity: Entity) {
        let revision = self.new_revision();
        if let Some(surface) = self.entries.get_mut(&entity) {
            surface.revision = revision;
            surface.stale = true;
        }
    }

    fn ensure(
        &mut self,
        entity: Entity,
        id: AssetId<Mesh>,
        mesh: &Mesh,
        transform: &Transform,
    ) -> Result<&mut TerrainSurface, String> {
        if self
            .entries
            .get(&entity)
            .is_none_or(|entry| entry.mesh != id || entry.transform != *transform)
        {
            let mut surface = TerrainSurface::new(id, mesh, transform)?;
            surface.revision = self.new_revision();
            self.entries.insert(entity, surface);
        }
        Ok(self.entries.get_mut(&entity).unwrap())
    }

    fn request_index(&mut self, entity: Entity, mesh: &Mesh) {
        let Some(surface) = self.entries.get(&entity) else {
            return;
        };
        if !surface.stale || self.jobs.contains_key(&entity) || self.jobs.len() >= MAX_INDEX_TASKS {
            return;
        }
        let id = surface.mesh;
        let transform = surface.transform;
        let revision = surface.revision;
        let mesh = mesh.clone();
        // Keep the previous index usable while its replacement is built.
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let mut result = TerrainSurface::new(id, &mesh, &transform)?;
            result.build_index(&mesh)?;
            Ok(result)
        });
        self.jobs.insert(entity, SurfaceIndexJob { revision, task });
    }

    fn poll_indexes(&mut self) -> Vec<(Vec2, Vec2)> {
        let completed: Vec<_> = self
            .jobs
            .iter_mut()
            .filter_map(|(entity, job)| {
                future::block_on(future::poll_once(&mut job.task))
                    .map(|result| (*entity, job.revision, result))
            })
            .collect();
        let mut changed_bounds = Vec::new();
        for (entity, revision, result) in completed {
            self.jobs.remove(&entity);
            let Some(current) = self.entries.get_mut(&entity) else {
                continue;
            };
            // A newer mesh or transform must not be overwritten by this snapshot.
            if current.revision != revision {
                continue;
            }
            match result {
                Ok(mut surface) => {
                    if let Some(bounds) = current.bounds {
                        changed_bounds.push(bounds);
                    }
                    if let Some(bounds) = surface.bounds {
                        changed_bounds.push(bounds);
                    }
                    surface.revision = revision;
                    surface.stale = false;
                    *current = surface;
                }
                Err(error) => {
                    current.stale = false;
                    crate::logging::error("tire_tracks", &error);
                }
            }
        }
        changed_bounds
    }
}

#[derive(Resource, Clone)]
struct TrackConfig {
    texture: String,
    width: f32,
    strength_per_metre: f32,
    max_opacity: f32,
    darkening: f32,
}

impl Default for TrackConfig {
    fn default() -> Self {
        Self {
            texture: "3D/textures/Dirt/Dirt_01-512x512.png".to_string(),
            width: 0.35,
            strength_per_metre: 0.18,
            max_opacity: 0.85,
            darkening: 0.70,
        }
    }
}

impl TrackConfig {
    fn load() -> Self {
        let path = find_maps_dir()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("data"))
            .join("tire_tracks3d.xml");
        let mut config = Self::default();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                crate::logging::warning(
                    "tire_tracks",
                    &format!("{}: {error}; using defaults", path.display()),
                );
                return config;
            }
        };
        let doc = match roxmltree::Document::parse(&text) {
            Ok(doc) if doc.root_element().has_tag_name("tire_tracks") => doc,
            _ => {
                crate::logging::warning(
                    "tire_tracks",
                    &format!("{}: invalid XML; using defaults", path.display()),
                );
                return config;
            }
        };
        let root = doc.root_element();
        if let Some(texture) = root.attribute("texture") {
            let path = std::path::Path::new(texture);
            if !texture.is_empty()
                && path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                config.texture = texture.to_string();
            } else {
                crate::logging::warning("tire_tracks", "Invalid texture path; using default");
            }
        }
        macro_rules! field {
            ($name:ident, $min:expr, $max:expr) => {
                if let Some(raw) = root.attribute(stringify!($name)) {
                    match raw.parse::<f32>() {
                        Ok(value) if value.is_finite() && ($min..=$max).contains(&value) => {
                            config.$name = value
                        }
                        _ => crate::logging::warning(
                            "tire_tracks",
                            &format!("Invalid {}={raw}; using default", stringify!($name)),
                        ),
                    }
                }
            };
        }
        field!(width, 0.15, 2.0);
        field!(strength_per_metre, 0.01, 5.0);
        field!(max_opacity, 0.05, 1.0);
        field!(darkening, 0.1, 1.0);
        config
    }
}

#[derive(Clone, Copy)]
struct TrackCell {
    strength: f32,
    height: f32,
}

#[derive(Default, Clone)]
struct TrackPage {
    cells: HashMap<IVec2, Vec<TrackCell>>,
    dirty: bool,
    mesh: Option<Handle<Mesh>>,
    last_build: f64,
    revision: u64,
}

struct TrackJob {
    task: Task<Result<Mesh, String>>,
    revision: u64,
}

#[derive(Resource, Default)]
pub(crate) struct TrackState {
    pages: HashMap<IVec2, TrackPage>,
    // Keep clean, accumulated pages out of the per-frame rebuild scan.
    dirty_pages: HashSet<IVec2>,
    previous: HashMap<(Entity, usize), Vec3>,
    road_segments: Vec<(Vec2, Vec2, f32)>,
    material: Option<Handle<StandardMaterial>>,
    capacity_warned: bool,
    jobs: HashMap<IVec2, TrackJob>,
}

impl TrackState {
    fn mark_page_dirty(&mut self, coord: IVec2) {
        let Some(page) = self.pages.get_mut(&coord) else {
            return;
        };
        page.dirty = true;
        page.revision = page.revision.wrapping_add(1);
        self.dirty_pages.insert(coord);
    }
}

pub struct TireTrackPlugin;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TireTrackSet;

impl Plugin for TireTrackPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(TrackConfig::load())
            .init_resource::<TrackState>()
            .init_resource::<SurfaceCache>()
            .add_systems(Startup, initialise_road_exclusions)
            .add_systems(Update, refresh_road_exclusions)
            .add_systems(
                FixedPostUpdate,
                record_contacts
                    .in_set(TireTrackSet)
                    .after(drive_vehicles)
                    .before(PhysicsSystems::StepSimulation),
            )
            .add_systems(PostUpdate, render_tracks.after(AssetEventSystems));
    }
}

fn initialise_road_exclusions(
    def: Res<MapDef>,
    world: Res<WorldTerrainSettings>,
    mut tracks: ResMut<TrackState>,
) {
    if !world.enabled {
        tracks.road_segments = road_track_exclusions(&def.roads);
    }
}

fn refresh_road_exclusions(
    def: Res<MapDef>,
    world: Res<WorldTerrainSettings>,
    mut tracks: ResMut<TrackState>,
) {
    if !world.enabled && def.is_changed() {
        tracks.road_segments = road_track_exclusions(&def.roads);
    }
}

fn on_road(point: Vec2, segments: &[(Vec2, Vec2, f32)]) -> bool {
    segments.iter().any(|&(a, b, half_width)| {
        let delta = b - a;
        let t = if delta.length_squared() > 1e-8 {
            ((point - a).dot(delta) / delta.length_squared()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        point.distance_squared(a + delta * t) <= half_width * half_width
    })
}

pub(crate) fn road_covers(tracks: &TrackState, point: Vec2) -> bool {
    on_road(point, &tracks.road_segments)
}

pub(crate) fn road_overlaps_disc(tracks: &TrackState, point: Vec2, radius: f32) -> bool {
    tracks.road_segments.iter().any(|&(a, b, half)| {
        let delta = b - a;
        let t = if delta.length_squared() > 1e-8 {
            ((point - a).dot(delta) / delta.length_squared()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        point.distance_squared(a + delta * t) <= (half + radius).powi(2)
    })
}

pub(crate) fn terrain_softness(
    cache: &mut SurfaceCache,
    entity: Entity,
    mesh: &Mesh,
    handle: &Mesh3d,
    transform: &Transform,
    point: Vec3,
) -> Result<Option<f32>, String> {
    cache.ensure(entity, handle.0.id(), mesh, transform)?;
    cache.request_index(entity, mesh);
    Ok(surface_softness_at(&cache.entries[&entity], point))
}

fn page_for(cell: IVec2) -> IVec2 {
    IVec2::new(cell.x.div_euclid(PAGE_CELLS), cell.y.div_euclid(PAGE_CELLS))
}

// Integrate wear by distance, not time or physics tick count.
fn stamp(tracks: &mut TrackState, config: &TrackConfig, position: Vec3, distance: f32) {
    let center = position.xz();
    let radius = config.width * 0.5;
    let reach = radius + CELL * 0.5;
    let min = ((center - Vec2::splat(reach)) / CELL).floor().as_ivec2();
    let max = ((center + Vec2::splat(reach)) / CELL).floor().as_ivec2();
    for z in min.y..=max.y {
        for x in min.x..=max.x {
            let cell = IVec2::new(x, z);
            let cell_center = (cell.as_vec2() + Vec2::splat(0.5)) * CELL;
            let coverage = ((reach - center.distance(cell_center)) / (CELL * 0.5)).clamp(0.0, 1.0);
            if coverage <= 0.0 || on_road(cell_center, &tracks.road_segments) {
                continue;
            }
            let page = page_for(cell);
            if !tracks.pages.contains_key(&page) && tracks.pages.len() >= MAX_PAGES {
                if !tracks.capacity_warned {
                    crate::logging::warning(
                        "tire_tracks",
                        "Track capacity reached; new areas will not retain marks",
                    );
                    tracks.capacity_warned = true;
                }
                continue;
            }
            let mut changed = false;
            {
                let page = tracks.pages.entry(page).or_default();
                let layers = page.cells.entry(cell).or_default();
                let layer = layers
                    .iter()
                    .position(|layer| (layer.height - position.y).abs() <= 0.8);
                let entry = match layer {
                    Some(index) => &mut layers[index],
                    None => {
                        layers.push(TrackCell {
                            strength: 0.0,
                            height: position.y,
                        });
                        layers.last_mut().unwrap()
                    }
                };
                let old = entry.strength;
                entry.strength = (entry.strength
                    + config.strength_per_metre * distance / config.width * coverage)
                    .min(1.0);
                if entry.strength > old || (entry.height - position.y).abs() > 0.05 {
                    changed = true;
                }
                entry.height = position.y;
            }
            if changed {
                tracks.mark_page_dirty(page);
            }
        }
    }
}

fn advance_track(tracks: &mut TrackState, config: &TrackConfig, key: (Entity, usize), point: Vec3) {
    let Some(previous) = tracks.previous.insert(key, point) else {
        return;
    };
    let distance = previous.xz().distance(point.xz());
    if !(0.0001..=MAX_JUMP).contains(&distance) || (point.y - previous.y).abs() > MAX_JUMP {
        return;
    }
    let steps = (distance / SAMPLE_STEP).ceil() as usize;
    let step_distance = distance / steps as f32;
    for i in 1..=steps {
        let sample = previous.lerp(point, i as f32 / steps as f32);
        stamp(tracks, config, sample, step_distance);
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn record_contacts(
    editor: Res<EditorState>,
    game_config: Res<GameConfiguration>,
    config: Res<TrackConfig>,
    mut tracks: ResMut<TrackState>,
    mut surfaces: ResMut<SurfaceCache>,
    vehicles: Query<(Entity, &VehicleState, &LinearVelocity), With<Vehicle>>,
    terrain: Query<(&Mesh3d, &Transform), Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    meshes: Res<Assets<Mesh>>,
) {
    if editor.open || !game_config.tire_tracks_enabled {
        tracks.previous.clear();
        return;
    }
    let mut live = HashSet::new();
    for (entity, state, velocity) in &vehicles {
        for (index, contact) in state.contacts.iter().enumerate() {
            let key = (entity, index);
            live.insert(key);
            match contact {
                Some(contact) if velocity.0.xz().length_squared() > 0.01 => {
                    if let Ok((handle, transform)) = terrain.get(contact.entity) {
                        if let Some(mesh) = meshes.get(&handle.0) {
                            let surface = terrain_softness(
                                &mut surfaces,
                                contact.entity,
                                mesh,
                                handle,
                                transform,
                                contact.point,
                            )
                            .map(|softness| softness.is_some_and(|value| value > 0.0));
                            match surface {
                                Ok(true) => {
                                    advance_track(&mut tracks, &config, key, contact.point);
                                    continue;
                                }
                                Ok(false) => {}
                                Err(error) => crate::logging::warning("tire_tracks", &error),
                            }
                        } else {
                            crate::logging::warning(
                                "tire_tracks",
                                "Contact terrain mesh is unavailable",
                            );
                        }
                    }
                    tracks.previous.remove(&key);
                }
                _ => {
                    tracks.previous.remove(&key);
                }
            }
        }
    }
    tracks.previous.retain(|key, _| live.contains(key));
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

// Terrain colours hold the same surface blend weights used by its shader.
#[cfg(test)]
fn soft_surface_at(surface: &TerrainSurface, point: Vec3) -> bool {
    surface_softness_at(surface, point).is_some_and(|softness| softness > 0.0)
}

fn surface_softness_at(surface: &TerrainSurface, point: Vec3) -> Option<f32> {
    let Some(triangles) = &surface.triangles else {
        return None;
    };
    let indices = surface
        .bins
        .get(&index_cell(point.xz(), surface.bin_size))
        .into_iter()
        .flatten()
        .chain(&surface.large);
    for &index in indices {
        let surface_triangle = triangles[index];
        let triangle = surface_triangle.vertices.map(|v| v.position);
        let min = triangle[0].xz().min(triangle[1].xz()).min(triangle[2].xz());
        let max = triangle[0].xz().max(triangle[1].xz()).max(triangle[2].xz());
        if point.x < min.x - 0.001
            || point.x > max.x + 0.001
            || point.z < min.y - 0.001
            || point.z > max.y + 0.001
        {
            continue;
        }
        let Some(weights) = barycentric(point.xz(), triangle) else {
            continue;
        };
        if weights.iter().any(|w| *w < -0.001) {
            continue;
        }
        let height =
            weights[0] * triangle[0].y + weights[1] * triangle[1].y + weights[2] * triangle[2].y;
        if (height - point.y).abs() > 0.05 {
            continue;
        }
        let rock = weights[0] * surface_triangle.rock[0]
            + weights[1] * surface_triangle.rock[1]
            + weights[2] * surface_triangle.rock[2];
        return Some((1.0 - rock / 0.55).clamp(0.0, 1.0));
    }
    None
}

fn barycentric(point: Vec2, triangle: [Vec3; 3]) -> Option<[f32; 3]> {
    let a = triangle[0].xz();
    let b = triangle[1].xz();
    let c = triangle[2].xz();
    let area = cross(b - a, c - a);
    if area.abs() < 1e-8 {
        return None;
    }
    let v = cross(point - a, c - a) / area;
    let w = cross(b - a, point - a) / area;
    Some([1.0 - v - w, v, w])
}

// Clip occupied cells to the actual terrain triangles, retaining their heights.
fn build_track_mesh(
    page_coord: IVec2,
    page: &TrackPage,
    config: &TrackConfig,
    terrain: &[Vec<SurfaceTriangle>],
) -> Result<Mesh, String> {
    let mut positions = Vec::<[f32; 3]>::new();
    let mut normals = Vec::<[f32; 3]>::new();
    let mut uvs = Vec::<[f32; 2]>::new();
    let mut colors = Vec::<[f32; 4]>::new();
    let page_min = page_coord * PAGE_CELLS;
    let page_max = page_min + IVec2::splat(PAGE_CELLS - 1);
    for source in terrain {
        for surface_triangle in source {
            let triangle = surface_triangle.vertices;
            let rock = surface_triangle.rock;
            let p = triangle.map(|v| v.position);
            if (p[1] - p[0]).cross(p[2] - p[0]).y <= 1e-8 {
                continue;
            }
            let min = (p[0].xz().min(p[1].xz()).min(p[2].xz()) / CELL)
                .floor()
                .as_ivec2()
                .max(page_min);
            let max = (p[0].xz().max(p[1].xz()).max(p[2].xz()) / CELL)
                .floor()
                .as_ivec2()
                .min(page_max);
            if min.x > max.x || min.y > max.y {
                continue;
            }
            for z in min.y..=max.y {
                for x in min.x..=max.x {
                    let cell = IVec2::new(x, z);
                    let Some(layers) = page.cells.get(&cell) else {
                        continue;
                    };
                    let lower = cell.as_vec2() * CELL;
                    let center = lower + Vec2::splat(CELL * 0.5);
                    let Some(weights) = barycentric(center, p) else {
                        continue;
                    };
                    let height = weights[0] * p[0].y + weights[1] * p[1].y + weights[2] * p[2].y;
                    // A track belongs to its contacted layer, not a cave above or below it.
                    let gradient = ((p[1].y - p[0].y).abs() + (p[2].y - p[0].y).abs())
                        / (p[1].xz().distance(p[0].xz()) + p[2].xz().distance(p[0].xz())).max(0.01);
                    let Some(track) = layers
                        .iter()
                        .min_by(|a, b| {
                            (height - a.height)
                                .abs()
                                .total_cmp(&(height - b.height).abs())
                        })
                        .filter(|track| (height - track.height).abs() <= 0.6 + gradient * CELL)
                    else {
                        continue;
                    };
                    let corners = [
                        lower,
                        lower + Vec2::new(CELL, 0.0),
                        lower + Vec2::splat(CELL),
                        lower + Vec2::new(0.0, CELL),
                    ];
                    for clip in [
                        [corners[0], corners[1], corners[2]],
                        [corners[0], corners[2], corners[3]],
                    ] {
                        let polygon = clip_triangle(triangle, clip);
                        for index in 1..polygon.len().saturating_sub(1) {
                            for vertex in [polygon[0], polygon[index], polygon[index + 1]] {
                                let Some(weights) = barycentric(vertex.position.xz(), p) else {
                                    continue;
                                };
                                let rock_weight = (weights[0] * rock[0]
                                    + weights[1] * rock[1]
                                    + weights[2] * rock[2])
                                    .clamp(0.0, 1.0);
                                let soft = (1.0 - rock_weight / 0.55).clamp(0.0, 1.0);
                                positions
                                    .push((vertex.position + Vec3::Y * SURFACE_OFFSET).to_array());
                                normals.push(vertex.normal.normalize_or_zero().to_array());
                                uvs.push([vertex.position.x * 0.35, vertex.position.z * 0.35]);
                                colors.push([
                                    1.0,
                                    1.0,
                                    1.0,
                                    track.strength * config.max_opacity * soft,
                                ]);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    Ok(mesh)
}

fn triangles_for_page(
    surface: &TerrainSurface,
    coord: IVec2,
) -> Result<Vec<SurfaceTriangle>, String> {
    let triangles = surface
        .triangles
        .as_ref()
        .ok_or("terrain index unavailable")?;
    let page_min = coord * PAGE_CELLS;
    let bin_min = index_cell(page_min.as_vec2() * CELL, surface.bin_size);
    let bin_max = index_cell(
        (page_min + IVec2::splat(PAGE_CELLS)).as_vec2() * CELL,
        surface.bin_size,
    );
    let mut candidates: HashSet<usize> = surface.large.iter().copied().collect();
    for z in bin_min.y..=bin_max.y {
        for x in bin_min.x..=bin_max.x {
            if let Some(indices) = surface.bins.get(&IVec2::new(x, z)) {
                candidates.extend(indices);
            }
        }
    }
    Ok(candidates
        .into_iter()
        .map(|index| triangles[index])
        .collect())
}

fn dirty_pages_overlapping(tracks: &mut TrackState, bounds: &[(Vec2, Vec2)]) {
    if bounds.is_empty() {
        return;
    }
    let page_size = PAGE_CELLS as f32 * CELL;
    let mut dirty = Vec::new();
    for (coord, page) in &mut tracks.pages {
        let min = coord.as_vec2() * page_size;
        let max = min + Vec2::splat(page_size);
        if bounds
            .iter()
            .any(|(lo, hi)| hi.x >= min.x && lo.x <= max.x && hi.y >= min.y && lo.y <= max.y)
        {
            page.dirty = true;
            page.revision = page.revision.wrapping_add(1);
            dirty.push(*coord);
        }
    }
    tracks.dirty_pages.extend(dirty);
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn render_tracks(
    mut commands: Commands,
    time: Res<Time>,
    config: Res<TrackConfig>,
    mut tracks: ResMut<TrackState>,
    mut surfaces: ResMut<SurfaceCache>,
    terrain: Query<
        (Entity, &Mesh3d, &Transform),
        Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>,
    >,
    mut events: MessageReader<AssetEvent<Mesh>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    assets: Res<AssetServer>,
) {
    let mut changed_assets = HashSet::new();
    for event in events.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id } =
            event
        {
            changed_assets.insert(*id);
        }
    }
    let live: HashSet<_> = terrain.iter().map(|(entity, _, _)| entity).collect();
    let mut changed_bounds: Vec<_> = surfaces
        .entries
        .iter()
        .filter_map(|(entity, surface)| {
            (!live.contains(entity)).then_some(surface.bounds).flatten()
        })
        .collect();
    surfaces.entries.retain(|entity, _| live.contains(entity));
    surfaces.jobs.retain(|entity, _| live.contains(entity));
    let mut unknown_bounds = false;
    for (entity, handle, transform) in &terrain {
        let changed_transform = surfaces
            .entries
            .get(&entity)
            .is_some_and(|entry| entry.transform != *transform || entry.mesh != handle.0.id());
        if changed_assets.contains(&handle.0.id()) || changed_transform {
            if let Some(old) = surfaces
                .entries
                .get(&entity)
                .and_then(|surface| surface.bounds)
            {
                changed_bounds.push(old);
            }
            if !surfaces.entries.contains_key(&entity) {
                unknown_bounds |= !tracks.pages.is_empty();
                continue;
            }
            match meshes.get(&handle.0) {
                Some(mesh) => {
                    match surfaces.ensure(entity, handle.0.id(), mesh, transform) {
                        Ok(surface) => {
                            if let Some(bounds) = surface.bounds {
                                changed_bounds.push(bounds);
                            }
                        }
                        Err(error) => {
                            crate::logging::error("tire_tracks", &error);
                            unknown_bounds = true;
                            continue;
                        }
                    }
                    surfaces.mark_changed(entity);
                    surfaces.request_index(entity, mesh);
                }
                None => {
                    surfaces.entries.remove(&entity);
                    surfaces.jobs.remove(&entity);
                    unknown_bounds = true;
                }
            }
        }
        if let Some(mesh) = meshes.get(&handle.0) {
            if surfaces
                .entries
                .get(&entity)
                .is_some_and(|surface| surface.triangles.is_some())
            {
                surfaces.request_index(entity, mesh);
            }
        }
    }
    changed_bounds.extend(surfaces.poll_indexes());

    if unknown_bounds {
        let dirty: Vec<_> = tracks
            .pages
            .iter_mut()
            .map(|(coord, page)| {
                page.dirty = true;
                page.revision = page.revision.wrapping_add(1);
                *coord
            })
            .collect();
        tracks.dirty_pages.extend(dirty);
    } else {
        dirty_pages_overlapping(&mut tracks, &changed_bounds);
    }
    if tracks.pages.is_empty() {
        return;
    }
    if tracks.material.is_none() {
        let texture = assets
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::Repeat,
                    address_mode_v: ImageAddressMode::Repeat,
                    ..ImageSamplerDescriptor::linear()
                });
            })
            .load(config.texture.clone());
        tracks.material = Some(materials.add(StandardMaterial {
            base_color: Color::srgba(config.darkening, config.darkening, config.darkening, 1.0),
            base_color_texture: Some(texture),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 1.0,
            ..default()
        }));
    }
    let now = time.elapsed_secs_f64();
    let completed: Vec<_> = tracks
        .jobs
        .iter_mut()
        .filter_map(|(coord, job)| {
            future::block_on(future::poll_once(&mut job.task))
                .map(|result| (*coord, job.revision, result))
        })
        .collect();
    for (coord, revision, result) in completed {
        tracks.jobs.remove(&coord);
        let mesh = match result {
            Ok(mesh) => mesh,
            Err(error) => {
                crate::logging::error("tire_tracks", &error);
                tracks.dirty_pages.insert(coord);
                continue;
            }
        };
        let Some(page) = tracks.pages.get(&coord) else {
            continue;
        };
        let handle = if let Some(handle) = &page.mesh {
            let Some(mut target) = meshes.get_mut(handle) else {
                crate::logging::error("tire_tracks", "Track mesh asset is unavailable");
                tracks.dirty_pages.insert(coord);
                continue;
            };
            *target = mesh;
            handle.clone()
        } else {
            let handle = meshes.add(mesh);
            commands.spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(tracks.material.as_ref().unwrap().clone()),
                NotShadowCaster,
            ));
            handle
        };
        let dirty = {
            let page = tracks.pages.get_mut(&coord).unwrap();
            page.mesh = Some(handle);
            page.last_build = now;
            page.dirty = page.revision != revision;
            page.dirty
        };
        if dirty {
            tracks.dirty_pages.insert(coord);
        }
    }
    let slots = MAX_REBUILDS_PER_FRAME.saturating_sub(tracks.jobs.len());
    let mut selected: Vec<_> = tracks
        .dirty_pages
        .iter()
        .filter_map(|coord| {
            let page = tracks.pages.get(coord)?;
            (!tracks.jobs.contains_key(coord)
                && page.dirty
                && (page.mesh.is_none() || now - page.last_build >= REBUILD_INTERVAL))
                .then_some((*coord, page.last_build))
        })
        .collect();
    selected.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    let mut surface_budget = MAX_NEW_SURFACES_PER_FRAME;
    for (coord, _) in selected.into_iter().take(slots) {
        let min = (coord * PAGE_CELLS).as_vec2() * CELL;
        let max = min + Vec2::splat(PAGE_CELLS as f32 * CELL);
        let mut source_ids = Vec::new();
        let mut unavailable = false;
        for (entity, handle, transform) in &terrain {
            let Some(mesh) = meshes.get(&handle.0) else {
                crate::logging::warning(
                    "tire_tracks",
                    "Terrain mesh unavailable; track rebuild deferred",
                );
                unavailable = true;
                break;
            };
            if !surfaces.entries.contains_key(&entity) {
                if surface_budget == 0 {
                    unavailable = true;
                    break;
                }
                surface_budget -= 1;
            }
            match surfaces.ensure(entity, handle.0.id(), mesh, transform) {
                Ok(surface) if surface.overlaps(min, max) => {
                    let ready = surface.triangles.is_some();
                    surfaces.request_index(entity, mesh);
                    if ready {
                        source_ids.push(entity);
                    } else {
                        unavailable = true;
                        break;
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    crate::logging::error("tire_tracks", &error);
                    unavailable = true;
                    break;
                }
            }
        }
        if unavailable {
            continue;
        }
        let sources: Result<Vec<_>, _> = source_ids
            .iter()
            .map(|id| triangles_for_page(&surfaces.entries[id], coord))
            .collect();
        let sources = match sources {
            Ok(sources) => sources,
            Err(error) => {
                crate::logging::error("tire_tracks", &error);
                continue;
            }
        };
        let page = tracks.pages[&coord].clone();
        let revision = page.revision;
        let config = (*config).clone();
        let task = AsyncComputeTaskPool::get()
            .spawn(async move { build_track_mesh(coord, &page, &config, &sources) });
        tracks.jobs.insert(coord, TrackJob { task, revision });
        tracks.dirty_pages.remove(&coord);
    }
}

#[cfg(test)]
pub(crate) fn install_driving_test_tracks(app: &mut App) {
    use avian3d::prelude::{Collider, RigidBody};
    use bevy::render::mesh::Indices;
    let mut ground = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    ground.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [-50.0, 0.5, -50.0],
            [50.0, 0.5, -50.0],
            [-50.0, 0.5, 50.0],
            [50.0, 0.5, 50.0],
        ],
    );
    ground.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0, 1.0, 0.0, 0.0]; 4]);
    ground.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; 4]);
    ground.insert_indices(Indices::U32(vec![0, 2, 1, 1, 2, 3]));
    let handle = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(ground.clone());
    let entity = app
        .world_mut()
        .spawn((
            TerrainChunk { coord: IVec2::ZERO },
            Mesh3d(handle.clone()),
            RigidBody::Static,
            Collider::cuboid(100.0, 1.0, 100.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ))
        .id();
    app.init_resource::<TrackState>()
        .init_resource::<SurfaceCache>()
        .init_resource::<GameConfiguration>()
        .insert_resource(TrackConfig::default())
        .add_systems(
            FixedPostUpdate,
            record_contacts
                .after(drive_vehicles)
                .before(PhysicsSystems::StepSimulation),
        );
    let mut cache = app.world_mut().resource_mut::<SurfaceCache>();
    let surface = cache
        .ensure(
            entity,
            handle.id(),
            &ground,
            &Transform::from_xyz(0.0, -0.5, 0.0),
        )
        .unwrap();
    surface.build_index(&ground).unwrap();
    surface.stale = false;
}

#[cfg(test)]
pub(crate) fn driving_test_track_count(app: &App) -> usize {
    app.world()
        .resource::<TrackState>()
        .pages
        .values()
        .map(|page| page.cells.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::mesh::Indices;

    fn terrain(rock: f32, heights: [f32; 4]) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [0.0, heights[0], 0.0],
                [1.0, heights[1], 0.0],
                [0.0, heights[2], 1.0],
                [1.0, heights[3], 1.0],
            ],
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; 4]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0, 1.0 - rock, 0.0, rock]; 4]);
        mesh.insert_indices(Indices::U32(vec![0, 2, 1, 1, 2, 3]));
        mesh
    }

    fn track_strength(tracks: &TrackState, cell: IVec2) -> f32 {
        tracks.pages[&page_for(cell)].cells[&cell][0].strength
    }

    fn indexed(mesh: &Mesh, transform: &Transform) -> TerrainSurface {
        let mut surface = TerrainSurface::new(AssetId::default(), mesh, transform).unwrap();
        surface.build_index(mesh).unwrap();
        surface
    }

    #[test]
    fn repeated_driving_builds_wear_but_stationary_and_jumps_do_not() {
        let mut tracks = TrackState::default();
        let config = TrackConfig::default();
        let key = (Entity::from_raw_u32(1).unwrap(), 0);
        advance_track(&mut tracks, &config, key, Vec3::new(0.1, 0.0, 0.1));
        advance_track(&mut tracks, &config, key, Vec3::new(0.1, 0.0, 0.1));
        assert!(tracks.pages.is_empty());
        advance_track(&mut tracks, &config, key, Vec3::new(0.8, 0.0, 0.1));
        let before = track_strength(&tracks, IVec2::ZERO);
        advance_track(&mut tracks, &config, key, Vec3::new(0.1, 0.0, 0.1));
        assert!(track_strength(&tracks, IVec2::ZERO) > before);
        advance_track(&mut tracks, &config, key, Vec3::new(10.0, 0.0, 0.1));
        assert!(
            !tracks.pages[&IVec2::ZERO]
                .cells
                .contains_key(&IVec2::new(20, 0))
        );
    }

    #[test]
    fn new_marks_and_terrain_updates_invalidate_in_flight_page_snapshots() {
        let mut tracks = TrackState::default();
        let config = TrackConfig::default();
        let point = Vec3::new(0.125, 0.0, 0.125);
        stamp(&mut tracks, &config, point, 0.1);
        let first = tracks.pages[&IVec2::ZERO].revision;
        assert!(tracks.dirty_pages.contains(&IVec2::ZERO));
        stamp(&mut tracks, &config, point, 0.1);
        let second = tracks.pages[&IVec2::ZERO].revision;
        assert_ne!(first, second);
        dirty_pages_overlapping(&mut tracks, &[(Vec2::ZERO, Vec2::ONE)]);
        assert_ne!(second, tracks.pages[&IVec2::ZERO].revision);
    }

    #[test]
    fn empty_terrain_changes_do_not_dirty_track_pages() {
        let mut tracks = TrackState::default();
        tracks.pages.insert(IVec2::ZERO, TrackPage::default());

        dirty_pages_overlapping(&mut tracks, &[]);

        assert!(!tracks.pages[&IVec2::ZERO].dirty);
        assert!(tracks.dirty_pages.is_empty());
    }

    #[test]
    fn distance_drives_accumulation_not_tick_count() {
        let config = TrackConfig::default();
        let key = (Entity::from_raw_u32(1).unwrap(), 0);
        let mut coarse = TrackState::default();
        let mut fine = TrackState::default();
        for i in 0..=10 {
            advance_track(
                &mut coarse,
                &config,
                key,
                Vec3::new(i as f32 * 0.1, 0.0, 0.125),
            );
        }
        for i in 0..=100 {
            advance_track(
                &mut fine,
                &config,
                key,
                Vec3::new(i as f32 * 0.01, 0.0, 0.125),
            );
        }
        let a = track_strength(&coarse, IVec2::new(1, 0));
        let b = track_strength(&fine, IVec2::new(1, 0));
        assert!((a - b).abs() < 0.015, "{a} vs {b}");
    }

    #[test]
    fn roads_and_negative_page_coordinates() {
        let mut tracks = TrackState::default();
        tracks
            .road_segments
            .push((Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0), 0.5));
        stamp(
            &mut tracks,
            &TrackConfig::default(),
            Vec3::new(0.125, 0.0, 0.125),
            0.1,
        );
        assert!(tracks.pages.is_empty());
        stamp(
            &mut tracks,
            &TrackConfig::default(),
            Vec3::new(-0.125, 0.0, -0.875),
            0.1,
        );
        assert_eq!(page_for(IVec2::new(-1, -4)), IVec2::new(-1, -1));
        assert!(tracks.pages.contains_key(&IVec2::new(-1, -1)));
    }

    #[test]
    fn surface_classification_uses_contacted_layer_and_transform() {
        let transform = Transform::from_xyz(10.0, 4.0, -2.0);
        let soft = terrain(0.0, [0.0, 1.0, 0.0, 1.0]);
        let rock = terrain(1.0, [0.0, 1.0, 0.0, 1.0]);
        let point = Vec3::new(10.25, 4.25, -1.75);
        let soft = indexed(&soft, &transform);
        let rock = indexed(&rock, &transform);
        assert!(soft_surface_at(&soft, point));
        assert!(!soft_surface_at(&rock, point));
        assert!(!soft_surface_at(&soft, point + Vec3::Y * 2.0));
    }

    #[test]
    fn mesh_follows_slopes_and_keeps_cave_layers_separate() {
        let config = TrackConfig::default();
        let mut tracks = TrackState::default();
        stamp(&mut tracks, &config, Vec3::new(10.125, 4.125, -1.875), 0.5);
        stamp(&mut tracks, &config, Vec3::new(10.125, 9.125, -1.875), 0.5);
        let coord = page_for(IVec2::new(40, -8));
        let page = &tracks.pages[&coord];
        assert_eq!(page.cells[&IVec2::new(40, -8)].len(), 2);
        let source = terrain(0.0, [0.0, 1.0, 0.0, 1.0]);
        let lower = Transform::from_xyz(10.0, 4.0, -2.0);
        let upper = Transform::from_xyz(10.0, 9.0, -2.0);
        let lower = indexed(&source, &lower);
        let upper = indexed(&source, &upper);
        let mesh = build_track_mesh(
            coord,
            page,
            &config,
            &[
                triangles_for_page(&lower, coord).unwrap(),
                triangles_for_page(&upper, coord).unwrap(),
            ],
        )
        .unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(!positions.is_empty());
        assert!(positions.iter().any(|p| p[1] < 6.0));
        assert!(positions.iter().any(|p| p[1] > 8.0));
        for p in positions {
            let base = if p[1] < 6.0 { 4.0 } else { 9.0 };
            assert!((p[1] - (base + p[0] - 10.0 + SURFACE_OFFSET)).abs() < 0.001);
        }
    }

    #[test]
    fn rock_receives_no_visible_overlay() {
        let config = TrackConfig::default();
        let mut tracks = TrackState::default();
        stamp(&mut tracks, &config, Vec3::new(0.125, 0.0, 0.125), 0.5);
        let source = terrain(1.0, [0.0; 4]);
        let source = indexed(&source, &Transform::IDENTITY);
        let mesh = build_track_mesh(
            IVec2::ZERO,
            &tracks.pages[&IVec2::ZERO],
            &config,
            &[triangles_for_page(&source, IVec2::ZERO).unwrap()],
        )
        .unwrap();
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing colors")
        };
        assert!(!colors.is_empty());
        assert!(colors.iter().all(|color| color[3] == 0.0));
    }

    #[test]
    fn dense_terrain_indexes_only_nearby_triangles() {
        use crate::terrain::{
            TerrainConfig, height_source::FlatHeightSource, mesh::build_chunk_mesh,
        };
        let config = TerrainConfig::default();
        let mesh = build_chunk_mesh(&config, &FlatHeightSource { height: 1.0 }, IVec2::new(2, 2));
        let surface = indexed(&mesh, &Transform::IDENTITY);
        let total = surface.triangles.as_ref().unwrap().len();
        let point = Vec3::new(0.1, 1.0, 0.1);
        let candidates = surface
            .bins
            .get(&index_cell(point.xz(), surface.bin_size))
            .map_or(0, Vec::len)
            + surface.large.len();
        assert!(soft_surface_at(&surface, point));
        assert!(
            candidates < total / 10,
            "{candidates} candidates for {total} triangles"
        );
    }

    #[test]
    fn cache_replaces_index_for_new_mesh_or_transform() {
        let mesh = terrain(0.0, [0.0; 4]);
        let entity = Entity::from_raw_u32(1).unwrap();
        let mut cache = SurfaceCache::default();
        let id = AssetId::default();
        cache
            .ensure(entity, id, &mesh, &Transform::IDENTITY)
            .unwrap()
            .build_index(&mesh)
            .unwrap();
        assert!(soft_surface_at(
            &cache.entries[&entity],
            Vec3::new(0.25, 0.0, 0.25)
        ));
        let moved = Transform::from_xyz(-10.0, 5.0, 4.0);
        let entry = cache.ensure(entity, id, &mesh, &moved).unwrap();
        assert!(entry.triangles.is_none());
        entry.build_index(&mesh).unwrap();
        assert!(soft_surface_at(entry, Vec3::new(-9.75, 5.0, 4.25)));
        assert!(!soft_surface_at(entry, Vec3::new(0.25, 0.0, 0.25)));
    }

    #[test]
    fn stale_background_index_cannot_replace_newer_terrain() {
        bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let soft = terrain(0.0, [0.0; 4]);
        let rock = terrain(1.0, [0.0; 4]);
        let entity = Entity::from_raw_u32(1).unwrap();
        let id = AssetId::default();
        let mut cache = SurfaceCache::default();
        cache
            .ensure(entity, id, &soft, &Transform::IDENTITY)
            .unwrap()
            .build_index(&soft)
            .unwrap();
        cache.mark_changed(entity);
        cache.request_index(entity, &rock);
        cache.mark_changed(entity);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !cache.jobs.is_empty() && std::time::Instant::now() < deadline {
            cache.poll_indexes();
            std::thread::yield_now();
        }
        assert!(cache.jobs.is_empty());
        assert!(soft_surface_at(
            &cache.entries[&entity],
            Vec3::new(0.25, 0.0, 0.25)
        ));
        cache.request_index(entity, &rock);
        while !cache.jobs.is_empty() && std::time::Instant::now() < deadline {
            cache.poll_indexes();
            std::thread::yield_now();
        }
        assert!(cache.jobs.is_empty());
        assert!(!soft_surface_at(
            &cache.entries[&entity],
            Vec3::new(0.25, 0.0, 0.25)
        ));
        assert!(!cache.entries[&entity].stale);
    }

    #[test]
    fn new_surface_becomes_available_after_background_indexing() {
        bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let mesh = terrain(0.0, [0.0; 4]);
        let handle = Mesh3d(Handle::default());
        let entity = Entity::from_raw_u32(2).unwrap();
        let mut cache = SurfaceCache::default();
        let point = Vec3::new(0.25, 0.0, 0.25);
        assert_eq!(
            terrain_softness(
                &mut cache,
                entity,
                &mesh,
                &handle,
                &Transform::IDENTITY,
                point
            )
            .unwrap(),
            None
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !cache.jobs.is_empty() && std::time::Instant::now() < deadline {
            cache.poll_indexes();
            std::thread::yield_now();
        }
        assert!(cache.jobs.is_empty());
        assert_eq!(
            terrain_softness(
                &mut cache,
                entity,
                &mesh,
                &handle,
                &Transform::IDENTITY,
                point
            )
            .unwrap(),
            Some(1.0)
        );
    }

    #[test]
    fn oversized_triangles_and_bin_boundaries_remain_queryable() {
        let mut points = vec![[0.0, 0.0, 0.0], [100.1, 0.0, 100.0], [100.0, 0.0, 100.0]];
        let mut indices = vec![0, 1, 2];
        for _ in 0..2000 {
            let first = points.len() as u32;
            points.extend([[2.0, 0.0, 0.0], [2.0, 0.0, 1.0], [3.0, 0.0, 0.0]]);
            indices.extend([first, first + 1, first + 2]);
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; points.len()]);
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![[0.0, 1.0, 0.0, 0.0]; points.len()],
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, points);
        mesh.insert_indices(Indices::U32(indices));
        let surface = indexed(&mesh, &Transform::IDENTITY);
        assert_eq!(surface.large.len(), 1);
        assert!(soft_surface_at(&surface, Vec3::new(50.025, 0.0, 50.0)));
        let boundary = indexed(&terrain(0.0, [0.0; 4]), &Transform::from_xyz(2.0, 0.0, 0.0));
        assert!(soft_surface_at(&boundary, Vec3::new(1.9999, 0.0, 0.25)));
    }
}
