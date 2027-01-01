//! Static collision meshes track the rendered terrain, including editor rebuilds.

use std::collections::{HashMap, HashSet, VecDeque};

use avian3d::prelude::*;
use bevy::asset::{AssetEvent, AssetEventSystems, AssetId};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};

use crate::editor::{EditorState, TerrainMeshTasks};
use crate::player::Player;
use crate::terrain::{TerrainChunk, TerrainConfig};
use crate::vehicle::Driving;
use crate::world_chunks::{CHUNK_SIZE_METRES, ChunkCoord, WorldChunkNeighborhood};
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

const MAX_COLLIDER_TASKS: usize = 2;

#[derive(Resource)]
pub(crate) struct TerrainColliderTasks {
    tracked: HashMap<Entity, AssetId<Mesh>>,
    pending: VecDeque<Entity>,
    queued: HashSet<Entity>,
    active: HashMap<Entity, ColliderTask>,
    waiting_for_editor: bool,
    idle_frames: u8,
}

impl TerrainColliderTasks {
    pub(crate) fn is_busy(&self) -> bool {
        self.waiting_for_editor || !self.pending.is_empty() || !self.active.is_empty()
    }
}

impl Default for TerrainColliderTasks {
    fn default() -> Self {
        Self {
            tracked: HashMap::new(),
            pending: VecDeque::new(),
            queued: HashSet::new(),
            active: HashMap::new(),
            waiting_for_editor: true,
            idle_frames: 0,
        }
    }
}

struct ColliderTask {
    mesh: AssetId<Mesh>,
    task: Task<Option<Collider>>,
}

pub struct TerrainPhysicsPlugin;

impl Plugin for TerrainPhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainColliderTasks>()
            .init_resource::<EditorState>()
            .init_resource::<TerrainMeshTasks>()
            .add_systems(Startup, spawn_boundary_walls)
            .add_systems(Update, refresh_world_boundary_walls)
            .add_systems(PostUpdate, sync_terrain_colliders.after(AssetEventSystems))
            .add_systems(
                FixedPostUpdate,
                pause_for_editor.before(PhysicsSystems::First),
            );
    }
}

#[allow(clippy::too_many_arguments)]
fn pause_for_editor(
    editor: Res<EditorState>,
    tasks: Res<TerrainColliderTasks>,
    mut time: ResMut<Time<Physics>>,
    settings: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    driving: Option<Res<Driving>>,
    players: Query<&Transform, With<Player>>,
    transforms: Query<&Transform, Without<Player>>,
    terrain: Query<(&WorldTerrainChunk, Option<&Collider>)>,
) {
    let waiting_for_world = settings.as_ref().is_some_and(|settings| {
        if !settings.enabled {
            return false;
        }
        let position = driving
            .as_ref()
            .and_then(|driving| driving.vehicle)
            .and_then(|entity| transforms.get(entity).ok())
            .or_else(|| players.iter().next());
        let Some(position) = position else {
            return false;
        };
        let Some(chunks) = chunks.as_ref() else {
            return true;
        };
        let (origin_x, origin_z) = chunks.center.world_origin_metres();
        let coord = ChunkCoord::from_world_position(
            origin_x + CHUNK_SIZE_METRES * 0.5 + f64::from(position.translation.x),
            origin_z + CHUNK_SIZE_METRES * 0.5 + f64::from(position.translation.z),
        );
        match coord {
            Ok(coord) => {
                !chunks.chunks.contains_key(&coord)
                    || !terrain
                        .iter()
                        .any(|(chunk, collider)| chunk.coord == coord && collider.is_some())
            }
            Err(_) => true,
        }
    });
    if editor.open || tasks.waiting_for_editor || waiting_for_world {
        time.pause();
    } else {
        time.unpause();
    }
}

// Coalesce updates per entity while keeping an old collider until its replacement
// is ready. Completed snapshots are discarded if a newer edit is already queued.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn sync_terrain_colliders(
    mut commands: Commands,
    mut events: MessageReader<AssetEvent<Mesh>>,
    meshes: Res<Assets<Mesh>>,
    mut tasks: ResMut<TerrainColliderTasks>,
    editor: Res<EditorState>,
    mesh_tasks: Res<TerrainMeshTasks>,
    terrain: Query<
        (Entity, &Mesh3d, Option<&Transform>),
        Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>,
    >,
    players: Query<&Transform, With<Player>>,
    transforms: Query<&Transform, Without<Player>>,
    driving: Option<Res<Driving>>,
) {
    let changed: HashSet<AssetId<Mesh>> = events
        .read()
        .filter_map(|event| match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id } => {
                Some(*id)
            }
            _ => None,
        })
        .collect();
    let live: HashSet<Entity> = terrain.iter().map(|(entity, _, _)| entity).collect();
    tasks.tracked.retain(|entity, _| live.contains(entity));
    tasks.active.retain(|entity, _| live.contains(entity));
    tasks.pending.retain(|entity| live.contains(entity));
    tasks.queued.retain(|entity| live.contains(entity));
    for (entity, handle, _) in &terrain {
        let id = handle.0.id();
        if tasks.tracked.insert(entity, id) != Some(id) || changed.contains(&id) {
            if tasks.queued.insert(entity) {
                tasks.pending.push_back(entity);
            }
            if meshes.get(id).is_none_or(|mesh| mesh.count_vertices() == 0) {
                commands.entity(entity).remove::<Collider>();
            }
        }
    }

    let mut completed = Vec::new();
    for (entity, job) in &mut tasks.active {
        if let Some(result) = future::block_on(future::poll_once(&mut job.task)) {
            completed.push((*entity, job.mesh, result));
        }
    }
    for (entity, mesh, result) in completed {
        tasks.active.remove(&entity);
        if tasks.queued.contains(&entity)
            || tasks.tracked.get(&entity) != Some(&mesh)
            || meshes.get(mesh).is_none()
        {
            continue;
        }
        if let Some(collider) = result {
            commands
                .entity(entity)
                .insert((RigidBody::Static, collider));
        } else {
            crate::logging::error("physics", "Could not create terrain collider from mesh");
            commands.entity(entity).remove::<Collider>();
        }
    }
    // At most one job per entity, and at most two expensive builds at once.
    let focus = driving
        .as_ref()
        .and_then(|driving| driving.vehicle)
        .and_then(|entity| transforms.get(entity).ok())
        .or_else(|| players.iter().next())
        .map(|transform| transform.translation);
    while !editor.sculpting && tasks.active.len() < MAX_COLLIDER_TASKS {
        let Some(index) = tasks
            .pending
            .iter()
            .enumerate()
            .filter(|(_, entity)| !tasks.active.contains_key(*entity))
            .min_by(|(_, a), (_, b)| {
                let distance = |entity: &&Entity| {
                    focus
                        .and_then(|focus| {
                            terrain
                                .get(**entity)
                                .ok()
                                .and_then(|(_, _, transform)| transform)
                                .map(|transform| transform.translation.distance_squared(focus))
                        })
                        .unwrap_or(f32::INFINITY)
                };
                distance(a).total_cmp(&distance(b))
            })
            .map(|(index, _)| index)
        else {
            break;
        };
        let entity = tasks.pending.remove(index).unwrap();
        tasks.queued.remove(&entity);
        let Ok((_, handle, _)) = terrain.get(entity) else {
            continue;
        };
        let id = handle.0.id();
        let Some(mesh) = meshes.get(id) else {
            crate::logging::warning(
                "physics",
                "Terrain mesh is unavailable; removing its collider",
            );
            commands.entity(entity).remove::<Collider>();
            continue;
        };
        if mesh.count_vertices() == 0 {
            commands.entity(entity).remove::<Collider>();
            continue;
        }
        let snapshot = mesh.clone();
        let task =
            AsyncComputeTaskPool::get().spawn(async move { terrain_collider_from_mesh(&snapshot) });
        tasks.active.insert(entity, ColliderTask { mesh: id, task });
    }

    // Wait for the final editor mesh asset events before resuming the car.
    // Ordinary runtime deformation keeps physics running against the last collider.
    if editor.open {
        tasks.waiting_for_editor = true;
        tasks.idle_frames = 0;
    } else if tasks.waiting_for_editor {
        if mesh_tasks.is_busy(&editor) || !tasks.pending.is_empty() || !tasks.active.is_empty() {
            tasks.idle_frames = 0;
        } else {
            tasks.idle_frames = tasks.idle_frames.saturating_add(1);
            if tasks.idle_frames >= 2 {
                tasks.waiting_for_editor = false;
            }
        }
    }
}

// Heightfield meshes already share their vertices; duplicate welding hashes every
// vertex without changing the triangles used for terrain collision.
fn terrain_collider_from_mesh(mesh: &Mesh) -> Option<Collider> {
    Collider::trimesh_from_mesh_with_config(mesh, TrimeshFlags::empty())
}

fn spawn_boundary_walls(
    mut commands: Commands,
    config: Res<TerrainConfig>,
    settings: Res<WorldTerrainSettings>,
) {
    let mut wall = |center: Vec3, size: Vec3| {
        commands.spawn((
            RigidBody::Static,
            Collider::cuboid(size.x, size.y, size.z),
            Transform::from_translation(center),
        ));
    };
    const HEIGHT: f32 = 10_000.0;
    const THICKNESS: f32 = 0.3;
    if !settings.enabled {
        for side in [-1.0, 1.0] {
            wall(
                Vec3::new(side * config.size.x * 0.5, 0.0, 0.0),
                Vec3::new(THICKNESS, HEIGHT, config.size.y),
            );
            wall(
                Vec3::new(0.0, 0.0, side * config.size.y * 0.5),
                Vec3::new(config.size.x, HEIGHT, THICKNESS),
            );
        }
    }
}

#[derive(Component, Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct WorldBoundary {
    coord: ChunkCoord,
    dx: i32,
    dz: i32,
}

fn refresh_world_boundary_walls(
    mut commands: Commands,
    settings: Res<WorldTerrainSettings>,
    chunks: Res<WorldChunkNeighborhood>,
    walls: Query<(Entity, &WorldBoundary)>,
) {
    if !settings.enabled || !chunks.is_changed() {
        return;
    }
    const HEIGHT: f32 = 10_000.0;
    const THICKNESS: f32 = 0.3;
    let size = CHUNK_SIZE_METRES as f32;
    let mut needed = std::collections::BTreeSet::new();
    for coord in chunks.chunks.keys() {
        for (dx, dz) in [(-1_i32, 0_i32), (1, 0), (0, -1), (0, 1)] {
            let neighbor = coord
                .x
                .checked_add(dx)
                .zip(coord.z.checked_add(dz))
                .map(|(x, z)| ChunkCoord::new(x, z));
            if neighbor.is_some_and(|coord| chunks.chunks.contains_key(&coord)) {
                continue;
            }
            needed.insert(WorldBoundary {
                coord: *coord,
                dx,
                dz,
            });
        }
    }

    for (entity, wall) in &walls {
        if !needed.remove(wall) {
            commands.entity(entity).despawn();
        }
    }
    for wall in needed {
        let center = Vec3::new(
            (wall.coord.x as i64 - chunks.center.x as i64) as f32 * size,
            0.0,
            (wall.coord.z as i64 - chunks.center.z as i64) as f32 * size,
        );
        let offset = Vec3::new(
            wall.dx as f32 * size * 0.5,
            0.0,
            wall.dz as f32 * size * 0.5,
        );
        let dimensions = if wall.dx == 0 {
            Vec3::new(size, HEIGHT, THICKNESS)
        } else {
            Vec3::new(THICKNESS, HEIGHT, size)
        };
        commands.spawn((
            wall,
            RigidBody::Static,
            Collider::cuboid(dimensions.x, dimensions.y, dimensions.z),
            Transform::from_translation(center + offset),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_chunks::WorldChunk;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::ecs::system::SystemState;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    #[test]
    fn terrain_physics_plugin_initializes_editor_mesh_state() {
        let mut app = App::new();
        app.add_plugins(TerrainPhysicsPlugin);

        assert!(app.world().contains_resource::<EditorState>());
        assert!(app.world().contains_resource::<TerrainMeshTasks>());
    }

    fn ray_distance(app: &mut App) -> Option<f32> {
        let mut state: SystemState<SpatialQuery> = SystemState::new(app.world_mut());
        let spatial = state.get(app.world()).unwrap();
        spatial
            .cast_ray(
                Vec3::new(0.0, 10.0, 0.0),
                Dir3::NEG_Y,
                20.0,
                true,
                &SpatialQueryFilter::default(),
            )
            .map(|hit| hit.distance)
    }

    #[test]
    fn terrain_collider_preserves_raycast_geometry_without_welding() {
        let config = TerrainConfig {
            size: Vec2::splat(8.0),
            chunks: UVec2::ONE,
            resolution: 32,
            height_scale: 3.0,
            ..default()
        };
        let mut grid = crate::maps::bake_grid(
            Vec2::splat(-4.0),
            config.size,
            33,
            33,
            &crate::terrain::FlatHeightSource { height: 1.0 },
        );
        grid.apply_brush(Vec2::ZERO, 0.9, 1.0, 1.0, crate::maps::BrushOp::Lower);
        let terrain = crate::terrain::build_chunk_mesh(
            &config,
            &crate::maps::GridHeightSource { grid },
            IVec2::ZERO,
        );

        for mesh in [terrain, Mesh::from(Cuboid::new(4.0, 1.0, 4.0))] {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                AssetPlugin::default(),
                bevy::transform::TransformPlugin,
                PhysicsPlugins::default(),
            ))
            .init_asset::<Mesh>()
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
                1.0 / 60.0,
            )));
            let reference = app
                .world_mut()
                .spawn((
                    RigidBody::Static,
                    Collider::trimesh_from_mesh(&mesh).unwrap(),
                    Transform::default(),
                ))
                .id();
            let optimized = app
                .world_mut()
                .spawn((
                    RigidBody::Static,
                    terrain_collider_from_mesh(&mesh).unwrap(),
                    Transform::default(),
                ))
                .id();
            app.finish();
            app.cleanup();
            for _ in 0..4 {
                app.update();
            }
            let mut state: SystemState<SpatialQuery> = SystemState::new(app.world_mut());
            let spatial = state.get(app.world()).unwrap();
            for x in [-2.7, -0.37, 0.13, 0.61, 2.3] {
                for z in [-2.4, -0.23, 0.17, 0.73, 2.5] {
                    let origin = Vec3::new(x, 6.0, z);
                    let cast = |excluded| {
                        spatial.cast_ray(
                            origin,
                            Dir3::NEG_Y,
                            12.0,
                            true,
                            &SpatialQueryFilter::from_excluded_entities([excluded]),
                        )
                    };
                    let old = cast(optimized);
                    let new = cast(reference);
                    assert_eq!(old.is_some(), new.is_some(), "{origin:?}");
                    if let (Some(old), Some(new)) = (old, new) {
                        assert!((old.distance - new.distance).abs() < 1e-5, "{origin:?}");
                        assert!(old.normal.dot(new.normal) > 0.9999, "{origin:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn terrain_collider_tracks_replaced_mesh() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .init_resource::<EditorState>()
        .init_resource::<TerrainMeshTasks>()
        .init_resource::<TerrainColliderTasks>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )))
        .add_systems(PostUpdate, sync_terrain_colliders.after(AssetEventSystems));
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(4.0, 1.0, 4.0));
        app.world_mut().spawn((
            TerrainChunk { coord: IVec2::ZERO },
            Mesh3d(handle.clone()),
            Transform::default(),
        ));
        app.finish();
        app.cleanup();
        for _ in 0..120 {
            app.update();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!((ray_distance(&mut app).unwrap() - 9.5).abs() < 0.05);
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&handle)
            .unwrap() = Mesh::from(Cuboid::new(4.0, 4.0, 4.0));
        for _ in 0..120 {
            app.update();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!((ray_distance(&mut app).unwrap() - 8.0).abs() < 0.05);
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .remove(handle.id());
        for _ in 0..10 {
            app.update();
        }
        assert!(ray_distance(&mut app).is_none());
    }

    #[test]
    fn stale_collider_jobs_are_coalesced_and_never_installed() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_resource::<EditorState>()
            .init_resource::<TerrainMeshTasks>()
            .init_resource::<TerrainColliderTasks>()
            .add_systems(PostUpdate, sync_terrain_colliders.after(AssetEventSystems));
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(4.0, 1.0, 4.0));
        let entity = app
            .world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(handle.clone())))
            .id();
        app.finish();
        app.cleanup();
        app.update();
        let (send, receive) = std::sync::mpsc::channel();
        let old_mesh = Mesh::from(Cuboid::new(4.0, 1.0, 4.0));
        let task = AsyncComputeTaskPool::get().spawn(async move {
            receive.recv().unwrap();
            Collider::trimesh_from_mesh(&old_mesh)
        });
        app.world_mut()
            .resource_mut::<TerrainColliderTasks>()
            .active
            .insert(
                entity,
                ColliderTask {
                    mesh: handle.id(),
                    task,
                },
            );
        for height in [2.0, 4.0] {
            *app.world_mut()
                .resource_mut::<Assets<Mesh>>()
                .get_mut(&handle)
                .unwrap() = Mesh::from(Cuboid::new(4.0, height, 4.0));
            app.update();
            app.update();
        }
        assert_eq!(
            app.world().resource::<TerrainColliderTasks>().pending.len(),
            1
        );
        send.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !app
            .world()
            .resource::<TerrainColliderTasks>()
            .pending
            .is_empty()
        {
            app.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            app.world().get::<Collider>(entity).is_none(),
            "stale collider was installed"
        );
        while !app
            .world()
            .resource::<TerrainColliderTasks>()
            .active
            .is_empty()
        {
            app.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(app.world().get::<Collider>(entity).is_some());

        let (send, receive) = std::sync::mpsc::channel();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            receive.recv().unwrap();
            Collider::trimesh_from_mesh(&Mesh::from(Cuboid::new(4.0, 4.0, 4.0)))
        });
        app.world_mut()
            .resource_mut::<TerrainColliderTasks>()
            .active
            .insert(
                entity,
                ColliderTask {
                    mesh: handle.id(),
                    task,
                },
            );
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .remove(handle.id());
        app.update();
        app.update();
        assert!(app.world().get::<Collider>(entity).is_none());
        send.send(()).unwrap();
        while !app
            .world()
            .resource::<TerrainColliderTasks>()
            .active
            .is_empty()
        {
            app.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(app.world().get::<Collider>(entity).is_none());
    }

    #[test]
    fn editor_defers_builds_and_waits_for_colliders_before_resuming() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_resource::<EditorState>()
            .init_resource::<TerrainMeshTasks>()
            .init_resource::<TerrainColliderTasks>()
            .add_systems(PostUpdate, sync_terrain_colliders.after(AssetEventSystems));
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(4.0, 1.0, 4.0));
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(handle)));
        app.finish();
        app.cleanup();
        {
            let mut editor = app.world_mut().resource_mut::<EditorState>();
            editor.open = true;
            editor.sculpting = true;
        }
        app.update();
        assert_eq!(
            app.world().resource::<TerrainColliderTasks>().pending.len(),
            1
        );
        assert!(
            app.world()
                .resource::<TerrainColliderTasks>()
                .active
                .is_empty()
        );
        {
            let mut editor = app.world_mut().resource_mut::<EditorState>();
            editor.open = false;
            editor.sculpting = false;
        }
        app.update();
        assert!(
            app.world()
                .resource::<TerrainColliderTasks>()
                .waiting_for_editor
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app
            .world()
            .resource::<TerrainColliderTasks>()
            .waiting_for_editor
        {
            app.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            app.world()
                .resource::<TerrainColliderTasks>()
                .active
                .is_empty()
        );
    }

    #[test]
    fn editor_pauses_physics_and_resumes_it_after_closing() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .init_resource::<EditorState>()
        .insert_resource(TerrainColliderTasks {
            waiting_for_editor: false,
            ..default()
        })
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )))
        .add_systems(
            FixedPostUpdate,
            pause_for_editor.before(PhysicsSystems::First),
        );
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::sphere(0.5),
                Transform::from_xyz(0.0, 10.0, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..30 {
            app.update();
        }
        app.world_mut().resource_mut::<EditorState>().open = true;
        app.update();
        let paused_y = app.world().get::<Transform>(body).unwrap().translation.y;
        for _ in 0..60 {
            app.update();
        }
        assert_eq!(
            app.world().get::<Transform>(body).unwrap().translation.y,
            paused_y
        );
        app.world_mut().resource_mut::<EditorState>().open = false;
        for _ in 0..30 {
            app.update();
        }
        assert!(app.world().get::<Transform>(body).unwrap().translation.y < paused_y);
    }

    #[test]
    fn world_boundaries_leave_shared_chunk_edges_open() {
        let center = ChunkCoord::new(0, 0);
        let neighbor = ChunkCoord::new(1, 0);
        let chunks = [
            (center, WorldChunk::blank(center, 2).unwrap()),
            (neighbor, WorldChunk::blank(neighbor, 2).unwrap()),
        ]
        .into_iter()
        .collect();
        let mut app = App::new();
        app.insert_resource(TerrainConfig::default())
            .insert_resource(WorldTerrainSettings {
                enabled: true,
                ..default()
            })
            .insert_resource(WorldChunkNeighborhood {
                center,
                radius: 1,
                chunks,
                warnings: Vec::new(),
            })
            .add_systems(Startup, spawn_boundary_walls)
            .add_systems(Update, refresh_world_boundary_walls);
        app.update();
        let positions: Vec<Vec3> = app
            .world_mut()
            .query_filtered::<&Transform, With<RigidBody>>()
            .iter(app.world())
            .map(|transform| transform.translation)
            .collect();
        assert_eq!(positions.len(), 6);
        assert!(
            !positions
                .iter()
                .any(|position| position.x == 500.0 && position.z == 0.0)
        );
    }
}
