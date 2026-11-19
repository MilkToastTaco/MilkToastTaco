//! Static collision meshes track the rendered terrain, including editor rebuilds.

use std::collections::HashSet;

use avian3d::prelude::*;
use bevy::asset::{AssetEvent, AssetId};
use bevy::prelude::*;

use crate::editor::EditorState;
use crate::terrain::{TerrainChunk, TerrainConfig};
use crate::world_chunks::{ChunkCoord, WorldChunkNeighborhood, CHUNK_SIZE_METRES};
use crate::world_terrain::{WorldTerrainChunk, WorldTerrainSettings};

#[derive(Component)]
struct TerrainColliderSynced;

pub struct TerrainPhysicsPlugin;

impl Plugin for TerrainPhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_boundary_walls)
            .add_systems(Update, sync_terrain_colliders)
            .add_systems(
                FixedPostUpdate,
                pause_for_editor.before(PhysicsSystems::First),
            );
    }
}

fn pause_for_editor(editor: Res<EditorState>, mut time: ResMut<Time<Physics>>) {
    if editor.open {
        time.pause();
    } else {
        time.unpause();
    }
}

#[allow(clippy::type_complexity)]
fn sync_terrain_colliders(
    mut commands: Commands,
    mut events: MessageReader<AssetEvent<Mesh>>,
    meshes: Res<Assets<Mesh>>,
    terrain: Query<
        (Entity, &Mesh3d, Has<TerrainColliderSynced>),
        Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>,
    >,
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
    for (entity, handle, synced) in &terrain {
        if synced && !changed.contains(&handle.0.id()) {
            continue;
        }
        let mut entity = commands.entity(entity);
        let Some(mesh) = meshes.get(&handle.0) else {
            crate::logging::warning(
                "physics",
                "Terrain mesh is unavailable; removing its collider",
            );
            entity.remove::<Collider>().insert(TerrainColliderSynced);
            continue;
        };
        if mesh.count_vertices() == 0 {
            entity.remove::<Collider>().insert(TerrainColliderSynced);
        } else if let Some(collider) = Collider::trimesh_from_mesh(mesh) {
            entity.insert((RigidBody::Static, collider, TerrainColliderSynced));
        } else {
            crate::logging::error("physics", "Could not create terrain collider from mesh");
            entity.remove::<Collider>().insert(TerrainColliderSynced);
        }
    }
}

fn spawn_boundary_walls(
    mut commands: Commands,
    config: Res<TerrainConfig>,
    settings: Res<WorldTerrainSettings>,
    chunks: Res<WorldChunkNeighborhood>,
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
        return;
    }
    let size = CHUNK_SIZE_METRES as f32;
    for coord in chunks.chunks.keys() {
        let center = Vec3::new(
            (coord.x as i64 - chunks.center.x as i64) as f32 * size,
            0.0,
            (coord.z as i64 - chunks.center.z as i64) as f32 * size,
        );
        for (dx, dz) in [(-1_i32, 0_i32), (1, 0), (0, -1), (0, 1)] {
            let neighbor = coord
                .x
                .checked_add(dx)
                .zip(coord.z.checked_add(dz))
                .map(|(x, z)| ChunkCoord::new(x, z));
            if neighbor.is_some_and(|coord| chunks.chunks.contains_key(&coord)) {
                continue;
            }
            let offset = Vec3::new(dx as f32 * size * 0.5, 0.0, dz as f32 * size * 0.5);
            let dimensions = if dx == 0 {
                Vec3::new(size, HEIGHT, THICKNESS)
            } else {
                Vec3::new(THICKNESS, HEIGHT, size)
            };
            wall(center + offset, dimensions);
        }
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
    fn terrain_collider_tracks_replaced_mesh() {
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
        )))
        .add_systems(Update, sync_terrain_colliders);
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
        for _ in 0..10 {
            app.update();
        }
        assert!((ray_distance(&mut app).unwrap() - 9.5).abs() < 0.05);
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&handle)
            .unwrap() = Mesh::from(Cuboid::new(4.0, 4.0, 4.0));
        for _ in 0..10 {
            app.update();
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
            .add_systems(Startup, spawn_boundary_walls);
        app.update();
        let positions: Vec<Vec3> = app
            .world_mut()
            .query_filtered::<&Transform, With<RigidBody>>()
            .iter(app.world())
            .map(|transform| transform.translation)
            .collect();
        assert_eq!(positions.len(), 6);
        assert!(!positions
            .iter()
            .any(|position| position.x == 500.0 && position.z == 0.0));
    }
}
