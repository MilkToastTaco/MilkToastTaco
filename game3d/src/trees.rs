//! Deterministic tree placement and player-centred tree-distance streaming.

use std::collections::BTreeMap;

use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;

use crate::configuration::GameConfiguration;
use crate::generated_world::{ActiveGeneratedWorld, GeneratedWorld};
use crate::player::Player;
use crate::vehicle::Driving;
use crate::world_chunks::{ChunkCoord, WorldChunkNeighborhood};
use crate::world_terrain::WorldTerrainSettings;

const TREE_MODEL: &str = "3D/trees/tree_new_full_lod1.glb";
const TREE_CELL_SIZE: f64 = 48.0;
const TREE_SCALE_VARIATION: f32 = 0.05;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct TreeCell {
    x: i64,
    z: i64,
}

#[derive(Clone, Copy)]
struct TreePlacement {
    transform: Transform,
}

#[derive(Component)]
struct ProceduralTree;

#[derive(Resource, Default)]
struct TreePopulation {
    entities: BTreeMap<TreeCell, Entity>,
    last_player_position: Option<Vec2>,
    last_loaded_chunks: Vec<ChunkCoord>,
    last_view_distance_m: Option<u32>,
    last_scale_variation: Option<bool>,
    last_seed: Option<u32>,
}

pub(crate) struct ProceduralTreesPlugin;

impl Plugin for ProceduralTreesPlugin {
    fn build(&self, app: &mut App) {
        let enabled = app
            .world()
            .get_resource::<WorldTerrainSettings>()
            .is_some_and(|settings| settings.enabled && settings.procedural);
        if enabled {
            app.init_resource::<TreePopulation>()
                .add_systems(Update, update_procedural_trees);
        }
    }
}

/// Keep only nearby tree scenes alive; their positions and sizes are stable
/// across streaming updates because each placement is keyed by world cells.
fn update_procedural_trees(
    mut commands: Commands,
    settings: Res<WorldTerrainSettings>,
    active_world: Res<ActiveGeneratedWorld>,
    neighborhood: Option<Res<WorldChunkNeighborhood>>,
    configuration: Res<GameConfiguration>,
    driving: Res<Driving>,
    players: Query<&Transform, With<Player>>,
    transforms: Query<&Transform, (Without<Player>, Without<ProceduralTree>)>,
    asset_server: Res<AssetServer>,
    mut population: ResMut<TreePopulation>,
    mut tree_transforms: Query<
        &mut Transform,
        (With<ProceduralTree>, Without<Player>),
    >,
) {
    let Some(world) = active_world.0.as_ref() else {
        return;
    };
    let Some(neighborhood) = neighborhood else {
        return;
    };
    let position = driving
        .vehicle
        .and_then(|entity| transforms.get(entity).ok())
        .or_else(|| players.iter().next());
    let Some(position) = position else {
        return;
    };
    let player_position = Vec2::new(position.translation.x, position.translation.z);
    let loaded_chunks: Vec<_> = neighborhood.chunks.keys().copied().collect();
    let refresh = population
        .last_player_position
        .is_none_or(|last| player_position.distance_squared(last) >= 100.0)
        || population.last_loaded_chunks != loaded_chunks
        || population.last_view_distance_m != Some(configuration.tree_view_distance_m)
        || population.last_scale_variation != Some(configuration.tree_scale_variation)
        || population.last_seed != Some(world.seed());
    if !refresh {
        return;
    }

    let desired = tree_placements(
        world,
        &neighborhood,
        settings.center,
        player_position,
        configuration.tree_view_distance_m,
        configuration.tree_scale_variation,
    );
    population.entities.retain(|cell, entity| {
        if desired.contains_key(cell) {
            true
        } else {
            commands.entity(*entity).despawn();
            false
        }
    });
    let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(TREE_MODEL));
    for (cell, placement) in desired {
        if let Some(entity) = population.entities.get(&cell).copied() {
            if let Ok(mut transform) = tree_transforms.get_mut(entity) {
                *transform = placement.transform;
                continue;
            }
        }
        let entity = commands
            .spawn((
                ProceduralTree,
                WorldAssetRoot(scene.clone()),
                placement.transform,
                Visibility::Visible,
            ))
            .id();
        population.entities.insert(cell, entity);
    }
    population.last_player_position = Some(player_position);
    population.last_loaded_chunks = loaded_chunks;
    population.last_view_distance_m = Some(configuration.tree_view_distance_m);
    population.last_scale_variation = Some(configuration.tree_scale_variation);
    population.last_seed = Some(world.seed());
}

fn tree_placements(
    world: &GeneratedWorld,
    neighborhood: &WorldChunkNeighborhood,
    world_center: ChunkCoord,
    player_position: Vec2,
    view_distance_m: u32,
    vary_scale: bool,
) -> BTreeMap<TreeCell, TreePlacement> {
    let (origin_x, origin_z) = world_center.world_origin_metres();
    let center_x = origin_x + 500.0;
    let center_z = origin_z + 500.0;
    let player_x = center_x + f64::from(player_position.x);
    let player_z = center_z + f64::from(player_position.y);
    let radius = f64::from(view_distance_m.clamp(50, 800));
    let min_x = ((player_x - radius) / TREE_CELL_SIZE).floor() as i64 - 1;
    let max_x = ((player_x + radius) / TREE_CELL_SIZE).ceil() as i64 + 1;
    let min_z = ((player_z - radius) / TREE_CELL_SIZE).floor() as i64 - 1;
    let max_z = ((player_z + radius) / TREE_CELL_SIZE).ceil() as i64 + 1;
    let radius_squared = radius * radius;
    let mut placements = BTreeMap::new();

    for cell_z in min_z..=max_z {
        for cell_x in min_x..=max_x {
            let cell = TreeCell {
                x: cell_x,
                z: cell_z,
            };
            let hash = cell_hash(world.seed(), cell);
            let world_x = (cell_x as f64 + 0.15 + hash_unit(hash, 1) * 0.7) * TREE_CELL_SIZE;
            let world_z = (cell_z as f64 + 0.15 + hash_unit(hash, 2) * 0.7) * TREE_CELL_SIZE;
            let dx = world_x - player_x;
            let dz = world_z - player_z;
            if dx * dx + dz * dz > radius_squared {
                continue;
            }
            let Ok(chunk_coord) = ChunkCoord::from_world_position(world_x, world_z) else {
                continue;
            };
            let Some(chunk) = neighborhood.chunks.get(&chunk_coord) else {
                continue;
            };
            let Ok((local_x, local_z)) = ChunkCoord::local_position(world_x, world_z) else {
                continue;
            };
            let Ok(height) = chunk.sample_height(local_x, local_z) else {
                continue;
            };
            let [temperature, moisture] = world.climate(world_x, world_z, f64::from(height));
            if hash_unit(hash, 3) as f32 >= tree_probability(temperature, moisture, height) {
                continue;
            }

            let scale = if vary_scale {
                1.0 + ((hash_unit(hash, 4) as f32 * 2.0) - 1.0) * TREE_SCALE_VARIATION
            } else {
                1.0
            };
            let yaw = hash_unit(hash, 5) as f32 * std::f32::consts::TAU;
            placements.insert(
                cell,
                TreePlacement {
                    transform: Transform {
                        translation: Vec3::new(
                            (world_x - center_x) as f32,
                            height,
                            (world_z - center_z) as f32,
                        ),
                        rotation: Quat::from_rotation_y(yaw),
                        scale: Vec3::splat(scale),
                    },
                },
            );
        }
    }
    placements
}

fn tree_probability(temperature: f32, moisture: f32, height: f32) -> f32 {
    if temperature < 0.16 || moisture < 0.28 || height > 2_500.0 {
        return 0.0;
    }
    let moisture_density = ((moisture - 0.28) / 0.52).clamp(0.0, 1.0).powf(1.25);
    let warmth = ((temperature - 0.16) / 0.44).clamp(0.0, 1.0);
    let elevation = ((2_600.0 - height) / 1_000.0).clamp(0.0, 1.0);
    (0.92 * moisture_density * warmth * elevation).clamp(0.0, 0.92)
}

fn cell_hash(seed: u32, cell: TreeCell) -> u64 {
    mix64(
        u64::from(seed)
            ^ (cell.x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (cell.z as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9),
    )
}

fn hash_unit(hash: u64, salt: u64) -> f64 {
    let bits = mix64(hash ^ salt.wrapping_mul(0x94d0_49bb_1331_11eb)) >> 11;
    bits as f64 / (1_u64 << 53) as f64
}

fn mix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climate_keeps_trees_out_of_dry_cold_and_high_biomes() {
        assert_eq!(tree_probability(0.8, 0.2, 100.0), 0.0);
        assert_eq!(tree_probability(0.1, 0.8, 100.0), 0.0);
        assert_eq!(tree_probability(0.8, 0.8, 2_600.0), 0.0);
        assert!(tree_probability(0.8, 0.8, 100.0) > 0.8);
        assert!(tree_probability(0.8, 0.4, 100.0) < tree_probability(0.8, 0.8, 100.0));
    }

    #[test]
    fn cell_placements_are_deterministic_and_scale_stays_within_five_percent() {
        let cell = TreeCell { x: -17, z: 42 };
        let hash = cell_hash(1337, cell);
        let repeated_hash = cell_hash(1337, cell);
        assert_eq!(hash, repeated_hash);
        let scale = 1.0 + ((hash_unit(hash, 4) as f32 * 2.0) - 1.0) * TREE_SCALE_VARIATION;
        assert!((0.95..=1.05).contains(&scale));
    }

    #[test]
    fn default_procedural_world_places_trees_near_the_start() {
        let world = GeneratedWorld::parse(include_str!("../../data/world3d.xml")).unwrap();
        let mut chunks = BTreeMap::new();
        for z in -1..=1 {
            for x in -1..=1 {
                let coord = ChunkCoord::new(x, z);
                chunks.insert(coord, world.generate(coord).unwrap());
            }
        }
        let neighborhood = WorldChunkNeighborhood {
            center: ChunkCoord::new(0, 0),
            radius: 1,
            chunks,
            warnings: Vec::new(),
        };
        let placements = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            true,
        );
        assert!(!placements.is_empty());
        assert!(placements.values().all(|tree| {
            (0.95..=1.05).contains(&tree.transform.scale.x)
                && tree
                    .transform
                    .translation
                    .x
                    .hypot(tree.transform.translation.z)
                    <= 300.0
        }));
        let fixed_scale = tree_placements(
            &world,
            &neighborhood,
            ChunkCoord::new(0, 0),
            Vec2::ZERO,
            300,
            false,
        );
        assert!(fixed_scale
            .values()
            .all(|tree| tree.transform.scale == Vec3::ONE));
    }
}
