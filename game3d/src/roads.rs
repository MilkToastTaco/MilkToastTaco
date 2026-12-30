//! Textured road ribbons clipped to the actual rendered map terrain.

use std::collections::{HashMap, HashSet};

use bevy::asset::{AssetEvent, AssetEventSystems, AssetId, RenderAssetUsages};
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::mesh::PrimitiveTopology;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};

use crate::maps::{MapDef, Road};
use crate::terrain::TerrainChunk;
use crate::world_terrain::WorldTerrainSettings;

const ROAD_TEXTURE: &str = "3D/textures/Tile/Tile_05-512x512.png";
const SAMPLE_SPACING: f32 = 2.0;
const MAX_SAMPLES: usize = 8192;
const MAX_MAP_SAMPLES: usize = 16_384;
const MAX_VERTICES: usize = 1_000_000;
const SURFACE_OFFSET: f32 = 0.02;

#[derive(Resource, Default)]
struct RoadRender {
    mesh: Option<Handle<Mesh>>,
    task: Option<RoadJob>,
    dirty: bool,
    roads_revision: u64,
    road_bounds: Vec<(Vec2, Vec2)>,
    terrain_bounds: HashMap<AssetId<Mesh>, Option<(Vec2, Vec2)>>,
}

struct RoadJob {
    task: Task<Result<Mesh, String>>,
    roads_revision: u64,
}

fn road_bounds(roads: &[Road]) -> Vec<(Vec2, Vec2)> {
    roads
        .iter()
        .filter_map(|road| {
            let samples = sample_road(road).ok()?;
            if samples.len() < 2 {
                return None;
            }
            let (min, max) = samples.iter().fold(
                (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
                |(min, max), sample| (min.min(sample.point), max.max(sample.point)),
            );
            let margin = Vec2::splat(road.width);
            Some((min - margin, max + margin))
        })
        .collect()
}

fn mesh_bounds(mesh: &Mesh) -> Option<(Vec2, Vec2)> {
    let points = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    points
        .iter()
        .fold(None, |bounds: Option<(Vec2, Vec2)>, point| {
            let point = Vec2::new(point[0], point[2]);
            Some(bounds.map_or((point, point), |(min, max)| {
                (min.min(point), max.max(point))
            }))
        })
}

fn overlaps_roads(bounds: Option<(Vec2, Vec2)>, roads: &[(Vec2, Vec2)]) -> bool {
    let Some((min, max)) = bounds else {
        return true;
    };
    roads
        .iter()
        .any(|(lo, hi)| hi.x >= min.x && lo.x <= max.x && hi.y >= min.y && lo.y <= max.y)
}

pub struct RoadPlugin;

impl Plugin for RoadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoadRender>()
            .add_systems(PostUpdate, rebuild_roads.after(AssetEventSystems));
    }
}

#[derive(Clone, Copy)]
struct RoadSample {
    point: Vec2,
    distance: f32,
}

// Catmull-Rom passes through each authored point while smoothing the joins.
fn sample_road(road: &Road) -> Result<Vec<RoadSample>, String> {
    if road.points.len() < 2 {
        return Ok(Vec::new());
    }
    let mut samples: Vec<RoadSample> = Vec::new();
    for i in 0..road.points.len() - 1 {
        let p0 = road.points[i.saturating_sub(1)];
        let p1 = road.points[i];
        let p2 = road.points[i + 1];
        let p3 = road.points[(i + 2).min(road.points.len() - 1)];
        let steps = ((p2 - p1).length() / SAMPLE_SPACING).ceil().max(1.0) as usize;
        if steps > MAX_SAMPLES || samples.len().saturating_add(steps + 1) > MAX_SAMPLES {
            return Err("road is too long to render; add shorter roads".to_string());
        }
        for step in 0..=steps {
            if i > 0 && step == 0 {
                continue;
            }
            let t = step as f32 / steps as f32;
            let point = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);
            let distance = samples
                .last()
                .map_or(0.0, |last| last.distance + last.point.distance(point));
            if samples
                .last()
                .is_none_or(|last| last.point.distance_squared(point) > 1e-8)
            {
                samples.push(RoadSample { point, distance });
            }
        }
    }
    Ok(samples)
}

#[derive(Clone, Copy)]
pub(crate) struct SurfaceVertex {
    pub position: Vec3,
    pub normal: Vec3,
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

// Clip a terrain triangle against one road footprint triangle in the X/Z plane.
pub(crate) fn clip_triangle(triangle: [SurfaceVertex; 3], clip: [Vec2; 3]) -> Vec<SurfaceVertex> {
    let mut polygon = triangle.to_vec();
    for i in 0..3 {
        let a = clip[i];
        let edge = clip[(i + 1) % 3] - a;
        let input = std::mem::take(&mut polygon);
        if input.is_empty() {
            break;
        }
        let mut previous = *input.last().unwrap();
        let mut previous_side = cross(edge, previous.position.xz() - a);
        for current in input {
            let current_side = cross(edge, current.position.xz() - a);
            if (previous_side >= 0.0) != (current_side >= 0.0) {
                let t = previous_side / (previous_side - current_side);
                polygon.push(SurfaceVertex {
                    position: previous.position.lerp(current.position, t),
                    normal: previous.normal.lerp(current.normal, t),
                });
            }
            if current_side >= 0.0 {
                polygon.push(current);
            }
            previous = current;
            previous_side = current_side;
        }
    }
    polygon
}

/// Approximate the road footprint for excluding tyre marks on paved surfaces.
pub(crate) fn road_track_exclusions(roads: &[Road]) -> Vec<(Vec2, Vec2, f32)> {
    let mut segments = Vec::new();
    for road in roads {
        match sample_road(road) {
            Ok(samples) => {
                segments.extend(
                    samples
                        .windows(2)
                        .map(|p| (p[0].point, p[1].point, road.width * 0.5)),
                );
            }
            Err(error) => {
                crate::logging::warning("roads", &format!("{error} — skipping road exclusion"))
            }
        }
    }
    segments
}

fn build_road_mesh(roads: &[Road], terrain: &[&Mesh]) -> Result<Mesh, String> {
    let mut positions = Vec::<[f32; 3]>::new();
    let mut normals = Vec::<[f32; 3]>::new();
    let mut uvs = Vec::<[f32; 2]>::new();
    let mut total_samples = 0usize;
    let surfaces: Vec<_> = terrain
        .iter()
        .map(|mesh| {
            let points = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|v| v.as_float3())
                .ok_or("terrain mesh has no positions")?;
            let normals = mesh
                .attribute(Mesh::ATTRIBUTE_NORMAL)
                .and_then(|v| v.as_float3())
                .ok_or("terrain mesh has no normals")?;
            let indices: Vec<_> = mesh
                .indices()
                .ok_or("terrain mesh has no indices")?
                .iter()
                .collect();
            let (min, max) = points.iter().fold(
                (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
                |(min, max), p| {
                    let point = Vec2::new(p[0], p[2]);
                    (min.min(point), max.max(point))
                },
            );
            Ok((points, normals, indices, min, max))
        })
        .collect::<Result<_, &str>>()
        .map_err(str::to_string)?;
    for road in roads {
        let samples = match sample_road(road) {
            Ok(samples) => samples,
            Err(error) => {
                crate::logging::warning("roads", &format!("{error} — skipping this road"));
                continue;
            }
        };
        if total_samples.saturating_add(samples.len()) > MAX_MAP_SAMPLES {
            crate::logging::warning("roads", "Road sample limit reached — skipping this road");
            continue;
        }
        total_samples += samples.len();
        for (sample_index, pair) in samples.windows(2).enumerate() {
            let start = pair[0];
            let end = pair[1];
            let delta = end.point - start.point;
            let length = delta.length();
            if length < 1e-4 {
                continue;
            }
            let direction = delta / length;
            let side = Vec2::new(-direction.y, direction.x);
            let half = road.width * 0.5;
            let offset = |index: usize| {
                let before = if index > 0 {
                    (samples[index].point - samples[index - 1].point).normalize_or_zero()
                } else {
                    direction
                };
                let after = if index + 1 < samples.len() {
                    (samples[index + 1].point - samples[index].point).normalize_or_zero()
                } else {
                    direction
                };
                let tangent = (before + after).normalize_or_zero();
                let miter = Vec2::new(-tangent.y, tangent.x);
                let denominator = miter.dot(side);
                if denominator > 0.25 {
                    miter * (half / denominator).min(half * 2.0)
                } else {
                    side * half
                }
            };
            let start_offset = offset(sample_index);
            let end_offset = offset(sample_index + 1);
            let quad = [
                start.point - start_offset,
                end.point - end_offset,
                end.point + end_offset,
                start.point + start_offset,
            ];
            let min = quad
                .iter()
                .copied()
                .fold(Vec2::splat(f32::INFINITY), Vec2::min);
            let max = quad
                .iter()
                .copied()
                .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
            for (points, vertex_normals, indices, surface_min, surface_max) in &surfaces {
                if surface_max.x < min.x
                    || surface_min.x > max.x
                    || surface_max.y < min.y
                    || surface_min.y > max.y
                {
                    continue;
                }
                for indices in indices.as_chunks::<3>().0 {
                    let mut triangle = [SurfaceVertex {
                        position: Vec3::ZERO,
                        normal: Vec3::Y,
                    }; 3];
                    for (vertex, &index) in triangle.iter_mut().zip(indices) {
                        let (Some(point), Some(normal)) =
                            (points.get(index), vertex_normals.get(index))
                        else {
                            return Err("terrain mesh contains an invalid vertex index".to_string());
                        };
                        *vertex = SurfaceVertex {
                            position: Vec3::from_array(*point),
                            normal: Vec3::from_array(*normal),
                        };
                    }
                    let a = triangle[0].position;
                    let b = triangle[1].position;
                    let c = triangle[2].position;
                    if (b - a).cross(c - a).y <= 1e-8 {
                        continue;
                    }
                    let tri_min = a.xz().min(b.xz()).min(c.xz());
                    let tri_max = a.xz().max(b.xz()).max(c.xz());
                    if tri_max.x < min.x
                        || tri_min.x > max.x
                        || tri_max.y < min.y
                        || tri_min.y > max.y
                    {
                        continue;
                    }
                    for mut clip in [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]] {
                        let area = cross(clip[1] - clip[0], clip[2] - clip[0]);
                        if area.abs() < 1e-8 {
                            continue;
                        }
                        if area < 0.0 {
                            clip.swap(1, 2);
                        }
                        let polygon = clip_triangle(triangle, clip);
                        for index in 1..polygon.len().saturating_sub(1) {
                            for vertex in [polygon[0], polygon[index], polygon[index + 1]] {
                                if positions.len() >= MAX_VERTICES {
                                    return Err("road mesh exceeded its vertex limit".to_string());
                                }
                                let relative = vertex.position.xz() - start.point;
                                let along = relative.dot(direction).clamp(0.0, length);
                                positions
                                    .push((vertex.position + Vec3::Y * SURFACE_OFFSET).to_array());
                                normals.push(vertex.normal.normalize_or_zero().to_array());
                                uvs.push([
                                    0.5 + relative.dot(side) / road.width,
                                    (start.distance + along) / road.width,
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
    Ok(mesh)
}

#[allow(clippy::too_many_arguments)]
fn rebuild_roads(
    mut commands: Commands,
    def: Res<MapDef>,
    settings: Option<Res<WorldTerrainSettings>>,
    terrain: Query<&Mesh3d, With<TerrainChunk>>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    assets: Res<AssetServer>,
    mut render: ResMut<RoadRender>,
) {
    let mut changed = HashSet::new();
    for event in events.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id } =
            event
        {
            changed.insert(*id);
        }
    }
    if settings.is_some_and(|settings| settings.enabled) {
        return;
    }
    if def.is_changed() {
        render.roads_revision = render.roads_revision.wrapping_add(1);
        render.dirty = true;
        render.road_bounds = road_bounds(&def.roads);
    }
    if !def.roads.is_empty() || render.mesh.is_some() || render.task.is_some() {
        let mut live = HashSet::new();
        for handle in &terrain {
            let id = handle.0.id();
            live.insert(id);
            if changed.contains(&id) || !render.terrain_bounds.contains_key(&id) {
                let old = render.terrain_bounds.get(&id).copied();
                let bounds = meshes.get(id).and_then(mesh_bounds);
                let affected = old.is_none()
                    || old.is_some_and(|bounds| overlaps_roads(bounds, &render.road_bounds))
                    || overlaps_roads(bounds, &render.road_bounds);
                render.terrain_bounds.insert(id, bounds);
                render.dirty |= affected;
            }
        }
        if render.terrain_bounds.keys().any(|id| !live.contains(id)) {
            render.dirty = true;
            render.terrain_bounds.retain(|id, _| live.contains(id));
        }
    }
    let completed = render.task.as_mut().and_then(|job| {
        future::block_on(future::poll_once(&mut job.task))
            .map(|result| (job.roads_revision, result))
    });
    if let Some((revision, result)) = completed {
        render.task = None;
        // Terrain may keep changing while a build runs; publish its snapshot
        // and rebuild again, but never restore an outdated road edit.
        if revision == render.roads_revision {
            match result {
                Ok(mesh) => {
                    if let Some(handle) = &render.mesh {
                        if let Some(mut existing) = meshes.get_mut(handle) {
                            *existing = mesh;
                        } else {
                            crate::logging::error("roads", "Road mesh is no longer available");
                        }
                    } else {
                        let texture = assets
                            .load_builder()
                            .with_settings(|settings: &mut ImageLoaderSettings| {
                                settings.sampler =
                                    ImageSampler::Descriptor(ImageSamplerDescriptor {
                                        address_mode_u: ImageAddressMode::Repeat,
                                        address_mode_v: ImageAddressMode::Repeat,
                                        ..ImageSamplerDescriptor::linear()
                                    });
                            })
                            .load(ROAD_TEXTURE);
                        let handle = meshes.add(mesh);
                        commands.spawn((
                            Mesh3d(handle.clone()),
                            MeshMaterial3d(materials.add(StandardMaterial {
                                base_color_texture: Some(texture),
                                perceptual_roughness: 1.0,
                                ..default()
                            })),
                        ));
                        render.mesh = Some(handle);
                    }
                }
                Err(error) => crate::logging::warning("roads", &error),
            }
        }
    }
    if !render.dirty || render.task.is_some() {
        return;
    }
    if render.mesh.is_none() && def.roads.is_empty() {
        render.dirty = false;
        return;
    }
    let sources: Vec<Mesh> = terrain
        .iter()
        .filter_map(|handle| {
            let bounds = render.terrain_bounds.get(&handle.0.id()).copied().flatten();
            if !overlaps_roads(bounds, &render.road_bounds) {
                return None;
            }
            match meshes.get(&handle.0) {
                Some(mesh) => Some(mesh.clone()),
                None => {
                    crate::logging::warning("roads", "Some terrain meshes are not available yet");
                    None
                }
            }
        })
        .collect();
    let roads = def.roads.clone();
    let roads_revision = render.roads_revision;
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let sources: Vec<&Mesh> = sources.iter().collect();
        build_road_mesh(&roads, &sources)
    });
    render.task = Some(RoadJob {
        task,
        roads_revision,
    });
    render.dirty = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::render::mesh::Indices;

    fn sloped_terrain(height: f32) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [-10.0, height - 2.0, -10.0],
                [-10.0, height - 2.0, 10.0],
                [10.0, height + 2.0, -10.0],
                [10.0, height + 2.0, 10.0],
            ],
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; 4]);
        mesh.insert_indices(Indices::U32(vec![0, 1, 2, 2, 1, 3]));
        mesh
    }

    #[test]
    fn spline_passes_through_points_and_is_smooth() {
        let road = Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::ZERO, Vec2::new(8.0, 8.0)],
        };
        let samples = sample_road(&road).unwrap();
        assert_eq!(samples.first().unwrap().point, road.points[0]);
        assert_eq!(samples.last().unwrap().point, road.points[2]);
        assert!(samples.iter().any(|sample| sample.point == Vec2::ZERO));
        assert!(
            samples
                .iter()
                .any(|sample| sample.point.x < 0.0 && sample.point.y < 0.0)
        );
    }

    #[test]
    fn road_is_clipped_to_and_follows_rendered_triangles() {
        let road = Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)],
        };
        for height in [0.0, 5.0] {
            let terrain = sloped_terrain(height);
            let mesh = build_road_mesh(std::slice::from_ref(&road), &[&terrain]).unwrap();
            let points = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            assert!(!points.is_empty());
            for point in points {
                assert!((point[1] - (height + point[0] * 0.2 + SURFACE_OFFSET)).abs() < 1e-4);
                assert!(point[2].abs() <= 2.001);
            }
        }
    }

    #[test]
    fn road_draws_on_the_actual_heightfield_terrain_mesh() {
        let config = crate::terrain::TerrainConfig {
            size: Vec2::splat(20.0),
            chunks: UVec2::ONE,
            resolution: 16,
            ..default()
        };

        let terrain = crate::terrain::build_chunk_mesh(
            &config,
            &crate::terrain::height_source::FlatHeightSource { height: 1.0 },
            IVec2::ZERO,
        );
        let road = Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)],
        };
        let mesh = build_road_mesh(&[road], &[&terrain]).unwrap();
        assert!(
            mesh.count_vertices() > 0,
            "road was not projected onto terrain"
        );
    }

    #[test]
    fn curved_road_covers_its_spline_without_gaps() {
        let road = Road {
            width: 6.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::ZERO, Vec2::new(0.0, 8.0)],
        };
        let terrain = sloped_terrain(0.0);
        let mesh = build_road_mesh(std::slice::from_ref(&road), &[&terrain]).unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        for sample in sample_road(&road).unwrap() {
            let covered = positions.as_chunks::<3>().0.iter().any(|vertices| {
                let a = Vec2::new(vertices[0][0], vertices[0][2]);
                let b = Vec2::new(vertices[1][0], vertices[1][2]);
                let c = Vec2::new(vertices[2][0], vertices[2][2]);
                if cross(b - a, c - a).abs() < 1e-6 {
                    return false;
                }
                let sides = [
                    cross(b - a, sample.point - a),
                    cross(c - b, sample.point - b),
                    cross(a - c, sample.point - c),
                ];
                sides.iter().all(|side| *side >= -1e-4) || sides.iter().all(|side| *side <= 1e-4)
            });
            assert!(covered, "road gap at {:?}", sample.point);
        }
    }

    #[test]
    fn rejects_excessively_long_splines() {
        let road = Road {
            width: 6.0,
            points: vec![Vec2::ZERO, Vec2::new(100_000.0, 0.0)],
        };
        assert!(sample_road(&road).is_err());
    }

    #[test]
    fn terrain_mesh_changes_rebuild_existing_road() {
        let mut app = App::new();
        let mut def = MapDef::builtin("test");
        def.roads.push(Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)],
        });
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_resource::<RoadRender>()
            .insert_resource(def)
            .add_systems(Update, rebuild_roads);
        let terrain = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(sloped_terrain(0.0));
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(terrain.clone())));
        wait_for_road(&mut app);
        let road_mesh = app.world().resource::<RoadRender>().mesh.clone().unwrap();
        let before = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(&road_mesh)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()[0][1];
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&terrain)
            .unwrap() = sloped_terrain(5.0);
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Modified { id: terrain.id() });
        wait_for_road(&mut app);
        let after = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(&road_mesh)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()[0][1];
        assert!((after - before - 5.0).abs() < 1e-4);
    }

    fn wait_for_road(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            app.update();
            let render = app.world().resource::<RoadRender>();
            if render.task.is_none() && !render.dirty {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "road build timed out");
            std::thread::yield_now();
        }
    }

    #[test]
    fn changed_roads_discard_outdated_background_results() {
        let mut app = App::new();
        let mut def = MapDef::builtin("test");
        def.roads.push(Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)],
        });
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_resource::<RoadRender>()
            .insert_resource(def)
            .add_systems(Update, rebuild_roads);
        let terrain = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(sloped_terrain(0.0));
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(terrain)));
        app.update();
        assert!(app.world().resource::<RoadRender>().task.is_some());
        app.world_mut().resource_mut::<MapDef>().roads.clear();
        wait_for_road(&mut app);
        assert!(app.world().resource::<RoadRender>().mesh.is_none());
    }

    #[test]
    fn distant_terrain_changes_do_not_rebuild_roads() {
        let mut app = App::new();
        let mut def = MapDef::builtin("test");
        def.roads.push(Road {
            width: 4.0,
            points: vec![Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)],
        });
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_resource::<RoadRender>()
            .insert_resource(def)
            .add_systems(Update, rebuild_roads);
        let near = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(sloped_terrain(0.0));
        let mut distant = sloped_terrain(0.0);
        let Some(bevy::render::mesh::VertexAttributeValues::Float32x3(points)) =
            distant.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing terrain positions");
        };
        for point in points {
            point[0] += 100.0;
        }
        let distant = app.world_mut().resource_mut::<Assets<Mesh>>().add(distant);
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(near)));
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::X }, Mesh3d(distant.clone())));
        wait_for_road(&mut app);
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Modified { id: distant.id() });
        app.update();
        let render = app.world().resource::<RoadRender>();
        assert!(render.task.is_none() && !render.dirty);
    }
}
