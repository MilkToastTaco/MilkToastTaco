//! Session-only visual tyre wear, driven by loaded vehicle wheel contacts.

use std::collections::{HashMap, HashSet};

use avian3d::prelude::{LinearVelocity, PhysicsSystems};
use bevy::asset::{AssetEvent, AssetEventSystems, RenderAssetUsages};
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::mesh::{PrimitiveTopology, VertexAttributeValues};

use crate::editor::EditorState;
use crate::maps::{find_maps_dir, MapDef};
use crate::roads::{clip_triangle, road_track_exclusions, SurfaceVertex};
use crate::terrain::TerrainChunk;
use crate::vehicle::{drive_vehicles, Vehicle, VehicleState};
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

const CELL: f32 = 0.25;
const PAGE_CELLS: i32 = 32;
const SAMPLE_STEP: f32 = 0.10;
const MAX_JUMP: f32 = 2.0;
const MAX_PAGES: usize = 4096;
const REBUILD_INTERVAL: f64 = 0.15;
const MAX_REBUILDS_PER_FRAME: usize = 2;
const SURFACE_OFFSET: f32 = 0.01;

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

#[derive(Default)]
struct TrackPage {
    cells: HashMap<IVec2, Vec<TrackCell>>,
    dirty: bool,
    mesh: Option<Handle<Mesh>>,
    last_build: f64,
}

#[derive(Resource, Default)]
struct TrackState {
    pages: HashMap<IVec2, TrackPage>,
    previous: HashMap<(Entity, usize), Vec3>,
    road_segments: Vec<(Vec2, Vec2, f32)>,
    material: Option<Handle<StandardMaterial>>,
    capacity_warned: bool,
}

pub struct TireTrackPlugin;

impl Plugin for TireTrackPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(TrackConfig::load())
            .init_resource::<TrackState>()
            .add_systems(Startup, initialise_road_exclusions)
            .add_systems(Update, refresh_road_exclusions)
            .add_systems(
                FixedPostUpdate,
                record_contacts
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
            page.dirty |= entry.strength > old || (entry.height - position.y).abs() > 0.05;
            entry.height = position.y;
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

#[allow(clippy::type_complexity)]
fn record_contacts(
    editor: Res<EditorState>,
    config: Res<TrackConfig>,
    mut tracks: ResMut<TrackState>,
    vehicles: Query<(Entity, &VehicleState, &LinearVelocity), With<Vehicle>>,
    terrain: Query<(&Mesh3d, &Transform), Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    meshes: Res<Assets<Mesh>>,
) {
    if editor.open {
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
                            if soft_surface_at(mesh, transform, contact.point) {
                                advance_track(&mut tracks, &config, key, contact.point);
                                continue;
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
fn soft_surface_at(mesh: &Mesh, transform: &Transform, point: Vec3) -> bool {
    let Some(points) = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|v| v.as_float3())
    else {
        crate::logging::warning("tire_tracks", "Contact terrain has no positions");
        return false;
    };
    let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        crate::logging::warning("tire_tracks", "Contact terrain has no surface weights");
        return false;
    };
    let Some(indices) = mesh.indices() else {
        crate::logging::warning("tire_tracks", "Contact terrain has no indices");
        return false;
    };
    let mut indices = indices.iter();
    while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
        let indices = [a, b, c];
        let Some((&a, &b, &c)) = points
            .get(indices[0])
            .zip(points.get(indices[1]))
            .zip(points.get(indices[2]))
            .map(|((a, b), c)| (a, b, c))
        else {
            continue;
        };
        let triangle = [a, b, c].map(|p| transform.transform_point(Vec3::from_array(p)));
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
        let Some((&ca, &cb, &cc)) = colors
            .get(indices[0])
            .zip(colors.get(indices[1]))
            .zip(colors.get(indices[2]))
            .map(|((a, b), c)| (a, b, c))
        else {
            continue;
        };
        let rock = weights[0] * ca[3] + weights[1] * cb[3] + weights[2] * cc[3];
        return rock < 0.55;
    }
    false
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
    terrain: &[(&Mesh, &Transform)],
) -> Result<Mesh, String> {
    let mut positions = Vec::<[f32; 3]>::new();
    let mut normals = Vec::<[f32; 3]>::new();
    let mut uvs = Vec::<[f32; 2]>::new();
    let mut colors = Vec::<[f32; 4]>::new();
    let page_min = page_coord * PAGE_CELLS;
    let page_max = page_min + IVec2::splat(PAGE_CELLS - 1);
    for (mesh, transform) in terrain {
        let points = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|v| v.as_float3())
            .ok_or("terrain mesh has no positions")?;
        let mesh_normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .and_then(|v| v.as_float3())
            .ok_or("terrain mesh has no normals")?;
        let Some(VertexAttributeValues::Float32x4(mesh_colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            return Err("terrain mesh has no surface weights".to_string());
        };
        let mut indices = mesh.indices().ok_or("terrain mesh has no indices")?.iter();
        let page_world_min = page_min.as_vec2() * CELL;
        let page_world_max = (page_max.as_vec2() + Vec2::ONE) * CELL;
        // Terrain tiles may use local coordinates (persistent world mode).
        let bounds = points.iter().fold(None, |bounds: Option<(Vec2, Vec2)>, p| {
            let p = transform.transform_point(Vec3::from_array(*p)).xz();
            Some(bounds.map_or((p, p), |(min, max)| (min.min(p), max.max(p))))
        });
        if let Some((min, max)) = bounds {
            if max.x < page_world_min.x
                || min.x > page_world_max.x
                || max.y < page_world_min.y
                || min.y > page_world_max.y
            {
                continue;
            }
        }
        while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
            let indices = [a, b, c];
            let mut triangle = [SurfaceVertex {
                position: Vec3::ZERO,
                normal: Vec3::Y,
            }; 3];
            let mut rock = [0.0; 3];
            for (slot, &index) in indices.iter().enumerate() {
                let (Some(point), Some(normal), Some(color)) = (
                    points.get(index),
                    mesh_normals.get(index),
                    mesh_colors.get(index),
                ) else {
                    return Err("terrain mesh has an invalid vertex index".to_string());
                };
                triangle[slot] = SurfaceVertex {
                    position: transform.transform_point(Vec3::from_array(*point)),
                    normal: transform.rotation * Vec3::from_array(*normal),
                };
                rock[slot] = color[3];
            }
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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn render_tracks(
    mut commands: Commands,
    time: Res<Time>,
    config: Res<TrackConfig>,
    mut tracks: ResMut<TrackState>,
    terrain: Query<(&Mesh3d, &Transform), Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    assets: Res<AssetServer>,
) {
    let mut terrain_changed = false;
    for event in events.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id } =
            event
        {
            terrain_changed |= terrain.iter().any(|(handle, _)| handle.0.id() == *id);
        }
    }

    if terrain_changed {
        for page in tracks.pages.values_mut() {
            page.dirty = true;
        }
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
    let mut selected: Vec<_> = tracks
        .pages
        .iter()
        .filter(|(_, page)| {
            page.dirty && (page.mesh.is_none() || now - page.last_build >= REBUILD_INTERVAL)
        })
        .map(|(coord, page)| (*coord, page.last_build))
        .collect();
    selected.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    for (coord, _) in selected.into_iter().take(MAX_REBUILDS_PER_FRAME) {
        let sources: Vec<_> = terrain
            .iter()
            .filter_map(|(handle, transform)| meshes.get(&handle.0).map(|mesh| (mesh, transform)))
            .collect();
        if sources.len() != terrain.iter().count() {
            crate::logging::warning(
                "tire_tracks",
                "Terrain mesh unavailable; track rebuild deferred",
            );
            continue;
        }
        let result = build_track_mesh(coord, &tracks.pages[&coord], &config, &sources);
        let mesh = match result {
            Ok(mesh) => mesh,
            Err(error) => {
                crate::logging::error("tire_tracks", &error);
                continue;
            }
        };
        let existing = tracks.pages[&coord].mesh.clone();
        let handle = if let Some(handle) = existing {
            let Some(mut target) = meshes.get_mut(&handle) else {
                crate::logging::error("tire_tracks", "Track mesh asset is unavailable");
                continue;
            };
            *target = mesh;
            handle
        } else {
            let handle = meshes.add(mesh);
            commands.spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(tracks.material.as_ref().unwrap().clone()),
            ));
            handle
        };
        let page = tracks.pages.get_mut(&coord).unwrap();
        page.mesh = Some(handle);
        page.last_build = now;
        page.dirty = false;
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
    ground.insert_indices(Indices::U32(vec![0, 2, 1, 1, 2, 3]));
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(ground);
    app.world_mut().spawn((
        TerrainChunk { coord: IVec2::ZERO },
        Mesh3d(handle),
        RigidBody::Static,
        Collider::cuboid(100.0, 1.0, 100.0),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
    app.init_resource::<TrackState>()
        .insert_resource(TrackConfig::default())
        .add_systems(
            FixedPostUpdate,
            record_contacts
                .after(drive_vehicles)
                .before(PhysicsSystems::StepSimulation),
        );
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
        assert!(!tracks.pages[&IVec2::ZERO]
            .cells
            .contains_key(&IVec2::new(20, 0)));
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
        assert!(soft_surface_at(&soft, &transform, point));
        assert!(!soft_surface_at(&rock, &transform, point));
        assert!(!soft_surface_at(&soft, &transform, point + Vec3::Y * 2.0));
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
        let mesh = build_track_mesh(
            coord,
            page,
            &config,
            &[(&source, &lower), (&source, &upper)],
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
        let mesh = build_track_mesh(
            IVec2::ZERO,
            &tracks.pages[&IVec2::ZERO],
            &config,
            &[(&source, &Transform::IDENTITY)],
        )
        .unwrap();
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing colors")
        };
        assert!(!colors.is_empty());
        assert!(colors.iter().all(|color| color[3] == 0.0));
    }
}
