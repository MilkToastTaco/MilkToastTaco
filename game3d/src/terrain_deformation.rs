//! Session-only wheel compaction and digging on map density terrain.

use std::collections::{HashMap, HashSet, VecDeque};

use avian3d::prelude::{Gravity, PhysicsSystems};
use bevy::prelude::*;

use crate::configuration::GameConfiguration;
use crate::editor::{EditorState, TerrainMeshTasks, dirty_chunks};
use crate::maps::{HeightGrid, find_maps_dir};
use crate::physics::TerrainColliderTasks;
use crate::terrain::{DensityVolume, TerrainChunk, TerrainConfig};
use crate::tire_tracks::{SurfaceCache, TrackState, road_covers, road_overlaps_disc, terrain_softness};
use crate::vehicle::{Vehicle, VehicleConfig, VehicleState, drive_vehicles};
use crate::world_terrain::WorldTerrainSettings;

const QUEUE_CELL: f32 = 0.20;
const MAX_PENDING: usize = 4096;
const MAX_BATCH: usize = 64;
const MAX_LOAD_RATIO: f32 = 2.0;

#[derive(Resource)]
struct DeformationConfig {
    soft_grip: f32,
    rut_per_metre: f32,
    dig_per_slip_metre: f32,
    slip_threshold: f32,
    rut_radius: f32,
    dig_radius: f32,
    max_depth: f32,
    update_interval: f32,
}

impl Default for DeformationConfig {
    fn default() -> Self {
        Self {
            soft_grip: 0.62,
            rut_per_metre: 0.025,
            dig_per_slip_metre: 0.06,
            slip_threshold: 0.5,
            rut_radius: 0.48,
            dig_radius: 0.65,
            max_depth: 0.45,
            update_interval: 0.1,
        }
    }
}

impl DeformationConfig {
    fn load() -> Self {
        let path = find_maps_dir()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("data"))
            .join("terrain_deformation3d.xml");
        let mut config = Self::default();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                crate::logging::warning(
                    "terrain_deformation",
                    &format!("{}: {error}; using defaults", path.display()),
                );
                return config;
            }
        };
        let document = match roxmltree::Document::parse(&text) {
            Ok(document) if document.root_element().has_tag_name("terrain_deformation") => document,
            _ => {
                crate::logging::warning(
                    "terrain_deformation",
                    &format!("{}: invalid XML; using defaults", path.display()),
                );
                return config;
            }
        };
        let root = document.root_element();
        macro_rules! field {
            ($name:ident, $min:expr, $max:expr) => {
                if let Some(raw) = root.attribute(stringify!($name)) {
                    match raw.parse::<f32>() {
                        Ok(value) if value.is_finite() && ($min..=$max).contains(&value) => {
                            config.$name = value
                        }
                        _ => crate::logging::warning(
                            "terrain_deformation",
                            &format!("Invalid {}={raw}; using default", stringify!($name)),
                        ),
                    }
                }
            };
        }
        field!(soft_grip, 0.1, 1.0);
        field!(rut_per_metre, 0.0, 0.5);
        field!(dig_per_slip_metre, 0.0, 1.0);
        field!(slip_threshold, 0.0, 10.0);
        field!(rut_radius, 0.2, 3.0);
        field!(dig_radius, 0.2, 3.0);
        field!(max_depth, 0.01, 2.0);
        field!(update_interval, 0.1, 5.0);
        config
    }
}

#[derive(Clone, Copy, Default)]
struct PendingDab {
    point: Vec3,
    rut: f32,
    dig: f32,
}

#[derive(Resource, Default)]
pub(crate) struct DeformationState {
    pending: HashMap<IVec3, PendingDab>,
    pending_order: VecDeque<IVec3>,
    // Positions, not lattice indices, remain valid when the field grows vertically.
    deltas: HashMap<[u32; 3], (Vec3, f32)>,
    seed: Option<u32>,
    last_batch: f64,
    capacity_warned: bool,
}

pub struct TerrainDeformationPlugin;

impl Plugin for TerrainDeformationPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DeformationConfig::load())
            .init_resource::<DeformationState>()
            .add_systems(
                FixedPostUpdate,
                collect_wheel_deformation
                    .after(drive_vehicles)
                    .before(PhysicsSystems::StepSimulation),
            )
            .add_systems(Update, apply_pending_deformation);
    }
}

fn wheel_effect(
    load: f32,
    nominal: f32,
    ground_speed: f32,
    slip_speed: f32,
    softness: f32,
    dt: f32,
    config: &DeformationConfig,
) -> (f32, f32) {
    let load_ratio = (load / nominal.max(1.0)).clamp(0.0, MAX_LOAD_RATIO);
    let factor = load_ratio * softness.clamp(0.0, 1.0) * dt;
    (
        config.rut_per_metre * ground_speed.abs() * factor,
        config.dig_per_slip_metre * (slip_speed.abs() - config.slip_threshold).max(0.0) * factor,
    )
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn collect_wheel_deformation(
    time: Res<Time<Fixed>>,
    gravity: Res<Gravity>,
    editor: Res<EditorState>,
    world: Res<WorldTerrainSettings>,
    terrain_config: Res<TerrainConfig>,
    game_config: Res<GameConfiguration>,
    vehicle_config: Res<VehicleConfig>,
    config: Res<DeformationConfig>,
    mut deformation: ResMut<DeformationState>,
    mut surfaces: ResMut<SurfaceCache>,
    tracks: Res<TrackState>,
    mut vehicles: Query<&mut VehicleState, With<Vehicle>>,
    terrain: Query<(&Mesh3d, &Transform), With<TerrainChunk>>,
    meshes: Res<Assets<Mesh>>,
) {
    if deformation.seed != Some(terrain_config.seed) {
        deformation.clear_pending();
        deformation.deltas.clear();
        deformation.seed = Some(terrain_config.seed);
    }
    if !game_config.terrain_deformation_enabled || editor.open || world.enabled {
        deformation.clear_pending();
        for mut state in &mut vehicles {
            state.grip = [1.0; 4];
        }
        return;
    }
    let nominal_load = vehicle_config.mass * gravity.0.length() * 0.25;
    for mut state in &mut vehicles {
        for index in 0..4 {
            state.grip[index] = 1.0;
            let Some(contact) = state.contacts[index] else {
                continue;
            };
            if road_covers(&tracks, contact.point.xz()) {
                continue;
            }
            let Ok((handle, transform)) = terrain.get(contact.entity) else {
                continue;
            };
            let Some(mesh) = meshes.get(&handle.0) else {
                crate::logging::warning(
                    "terrain_deformation",
                    "Contact terrain mesh is unavailable",
                );
                continue;
            };
            let softness = match terrain_softness(
                &mut surfaces,
                contact.entity,
                mesh,
                handle,
                transform,
                contact.point,
            ) {
                Ok(Some(softness)) => softness,
                Ok(None) => continue,
                Err(error) => {
                    crate::logging::warning("terrain_deformation", &error);
                    continue;
                }
            };
            if softness <= 0.0 {
                continue;
            }
            state.grip[index] = 1.0 - (1.0 - config.soft_grip) * softness;
            let (rut, dig) = wheel_effect(
                contact.load,
                nominal_load,
                contact.ground_speed,
                contact.slip_speed,
                softness,
                time.delta_secs(),
                &config,
            );
            if rut <= 0.0 && dig <= 0.0 {
                continue;
            }
            let key = IVec3::new(
                (contact.point.x / QUEUE_CELL).floor() as i32,
                (contact.point.y / 0.5).floor() as i32,
                (contact.point.z / QUEUE_CELL).floor() as i32,
            );
            if !deformation.pending.contains_key(&key) && deformation.pending.len() >= MAX_PENDING {
                if !deformation.capacity_warned {
                    crate::logging::warning(
                        "terrain_deformation",
                        "Deformation queue is full; some wheel marks were skipped",
                    );
                    deformation.capacity_warned = true;
                }
                continue;
            }
            deformation.enqueue(key, contact.point, rut, dig, config.max_depth);
        }
    }
}

// Density edits and remeshes are coalesced, and do not outrun collider updates.
#[allow(clippy::too_many_arguments)]
fn apply_pending_deformation(
    time: Res<Time>,
    config: Res<DeformationConfig>,
    game_config: Res<GameConfiguration>,
    terrain_config: Res<TerrainConfig>,
    mut deformation: ResMut<DeformationState>,
    mut editor: ResMut<EditorState>,
    mesh_tasks: Res<TerrainMeshTasks>,
    collider_tasks: Res<TerrainColliderTasks>,
    tracks: Res<TrackState>,
    mut volume: ResMut<DensityVolume>,
) {
    if !game_config.terrain_deformation_enabled {
        deformation.clear_pending();
        return;
    }
    if editor.open
        || deformation.pending.is_empty()
        || time.elapsed_secs_f64() - deformation.last_batch < f64::from(config.update_interval)
        || mesh_tasks.is_busy(&editor)
        || collider_tasks.is_busy()
    {
        return;
    }
    let mut dirty = HashSet::new();
    for _ in 0..MAX_BATCH {
        let Some(dab) = deformation.pop_pending() else {
            break;
        };
        for (depth, radius) in [(dab.rut, config.rut_radius), (dab.dig, config.dig_radius)] {
            if depth <= 0.0 || road_overlaps_disc(&tracks, dab.point.xz(), radius) {
                continue;
            }
            match apply_dab(
                &mut volume,
                &mut deformation.deltas,
                dab.point,
                radius,
                depth,
                config.max_depth,
            ) {
                Ok(true) => {
                    let halo = 2.0 * volume.spacing.x.max(volume.spacing.z);
                    dirty.extend(dirty_chunks(&terrain_config, dab.point.xz(), radius + halo));
                }
                Ok(false) => {}
                Err(error) => crate::logging::error("terrain_deformation", &error),
            }
        }
    }
    editor.queue_mesh_chunks(&dirty.into_iter().collect::<Vec<_>>());
    deformation.last_batch = time.elapsed_secs_f64();
}

fn apply_dab(
    volume: &mut DensityVolume,
    deltas: &mut HashMap<[u32; 3], (Vec3, f32)>,
    point: Vec3,
    radius: f32,
    depth: f32,
    max_depth: f32,
) -> Result<bool, String> {
    let changed = volume.apply_spherical_brush(point, radius, depth, 1.0, false)?;
    let mut corrected = Vec::new();
    let mut any = false;
    for (position, previous) in changed {
        let Some(current) = volume.grid_sample_at(position) else {
            continue;
        };
        let key = position.to_array().map(f32::to_bits);
        let entry = deltas.entry(key).or_insert((position, 0.0));
        let total = (entry.1 + current - previous).max(-max_depth);
        let applied = total - entry.1;
        if applied.abs() > f32::EPSILON {
            any = true;
        }
        if (previous + applied - current).abs() > f32::EPSILON {
            corrected.push((position, previous + applied));
        }
        entry.1 = total;
    }
    volume.restore_samples(&corrected);
    Ok(any)
}

impl DeformationState {
    fn clear_pending(&mut self) {
        self.pending.clear();
        self.pending_order.clear();
        self.capacity_warned = false;
    }

    fn enqueue(&mut self, key: IVec3, point: Vec3, rut: f32, dig: f32, max_depth: f32) {
        let dab = self.pending.entry(key).or_insert_with(|| {
            self.pending_order.push_back(key);
            PendingDab::default()
        });
        dab.point = point;
        dab.rut = (dab.rut + rut).min(max_depth);
        dab.dig = (dab.dig + dig).min(max_depth);
    }

    fn pop_pending(&mut self) -> Option<PendingDab> {
        let key = self.pending_order.pop_front()?;
        self.pending.remove(&key)
    }

    pub(crate) fn delta_at(&self, position: Vec3) -> f32 {
        self.deltas
            .get(&position.to_array().map(f32::to_bits))
            .map_or(0.0, |(_, delta)| *delta)
    }

    pub(crate) fn restore_deltas(&mut self, values: &[(Vec3, f32)]) {
        for &(position, delta) in values {
            let key = position.to_array().map(f32::to_bits);
            if delta == 0.0 {
                self.deltas.remove(&key);
            } else {
                self.deltas.insert(key, (position, delta));
            }
        }
    }

    pub(crate) fn reset(&mut self, seed: u32) {
        self.clear_pending();
        self.deltas.clear();
        self.seed = Some(seed);
    }

    /// Remove session-only changes from a copy, preserving edits made over them.
    pub(crate) fn authored_copy(
        &self,
        volume: &DensityVolume,
        grid: &HeightGrid,
    ) -> (DensityVolume, HeightGrid) {
        let mut clean = volume.clone();
        let mut restore = Vec::new();
        let mut columns = HashSet::new();
        for &(position, delta) in self.deltas.values() {
            if let Some(current) = clean.grid_sample_at(position) {
                restore.push((position, current - delta));
                let min_x = (((position.x - clean.spacing.x - grid.origin.x) / grid.cell).ceil()
                    as isize)
                    .max(0);
                let max_x = (((position.x + clean.spacing.x - grid.origin.x) / grid.cell).floor()
                    as isize)
                    .min(grid.nx as isize - 1);
                let min_z = (((position.z - clean.spacing.z - grid.origin.y) / grid.cell).ceil()
                    as isize)
                    .max(0);
                let max_z = (((position.z + clean.spacing.z - grid.origin.y) / grid.cell).floor()
                    as isize)
                    .min(grid.ny as isize - 1);
                for z in min_z..=max_z {
                    for x in min_x..=max_x {
                        columns.insert((x as usize, z as usize));
                    }
                }
            }
        }
        clean.restore_samples(&restore);
        let mut clean_grid = grid.clone();
        for (x, z) in columns {
            let wx = clean_grid.origin.x + x as f32 * clean_grid.cell;
            let wz = clean_grid.origin.y + z as f32 * clean_grid.cell;
            if let Some(height) = clean.surface_height(wx, wz) {
                clean_grid.heights[z * clean_grid.nx + x] = height;
            }
        }
        (clean, clean_grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::FlatHeightSource;

    fn flat_terrain() -> (TerrainConfig, DensityVolume, HeightGrid) {
        let config = TerrainConfig {
            size: Vec2::splat(8.0),
            chunks: UVec2::ONE,
            resolution: 32,
            height_scale: 3.0,
            ..default()
        };
        let volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        let grid = HeightGrid {
            origin: Vec2::splat(-4.0),
            cell: 0.25,
            nx: 33,
            ny: 33,
            heights: vec![1.0; 33 * 33],
        };
        (config, volume, grid)
    }

    #[test]
    fn wheel_load_and_slip_control_ruts_and_digging() {
        let config = DeformationConfig::default();
        let nominal = 3000.0;
        let (rut, dig) = wheel_effect(nominal, nominal, 4.0, 0.0, 1.0, 0.25, &config);
        assert!(rut > 0.0);
        assert_eq!(dig, 0.0);
        let (stationary_rut, spin_dig) =
            wheel_effect(nominal, nominal, 0.0, 4.0, 1.0, 0.25, &config);
        assert_eq!(stationary_rut, 0.0);
        assert!(spin_dig > rut);
        assert_eq!(
            wheel_effect(0.0, nominal, 4.0, 4.0, 1.0, 1.0, &config),
            (0.0, 0.0)
        );
        assert_eq!(
            wheel_effect(nominal, nominal, 4.0, 4.0, 0.0, 1.0, &config),
            (0.0, 0.0)
        );
        let heavy = wheel_effect(nominal * 2.0, nominal, 4.0, 0.0, 1.0, 0.25, &config);
        assert!((heavy.0 - 2.0 * rut).abs() < 1e-6);
        let tiny_step = wheel_effect(nominal, nominal, 4.0, 4.0, 1.0, 0.01, &config);
        let large_step = wheel_effect(nominal, nominal, 4.0, 4.0, 1.0, 1.0, &config);
        assert!((tiny_step.0 * 100.0 - large_step.0).abs() < 1e-5);
        assert!((tiny_step.1 * 100.0 - large_step.1).abs() < 1e-5);
    }

    #[test]
    fn pending_dabs_are_coalesced_and_processed_in_arrival_order() {
        let mut state = DeformationState::default();
        let first = IVec3::new(1, 0, 0);
        let second = IVec3::new(2, 0, 0);
        state.enqueue(first, Vec3::X, 0.1, 0.0, 0.5);
        state.enqueue(second, Vec3::X * 2.0, 0.2, 0.0, 0.5);
        state.enqueue(first, Vec3::X * 1.1, 0.3, 0.1, 0.5);

        assert_eq!(state.pending_order.len(), 2);
        let dab = state.pop_pending().unwrap();
        assert_eq!(dab.point, Vec3::X * 1.1);
        assert!((dab.rut - 0.4).abs() < 1e-6);
        assert!((dab.dig - 0.1).abs() < 1e-6);
        assert_eq!(state.pop_pending().unwrap().point, Vec3::X * 2.0);
        assert!(state.pop_pending().is_none());
        state.enqueue(first, Vec3::ZERO, 0.1, 0.0, 0.5);
        state.clear_pending();
        assert!(state.pending.is_empty() && state.pending_order.is_empty());
    }

    #[test]
    fn repeated_dabs_lower_real_terrain_and_respect_depth_limit() {
        let (_, mut volume, _) = flat_terrain();
        let mut deltas = HashMap::new();
        let point = Vec3::new(0.0, 1.0, 0.0);
        let original = volume.surface_height(0.0, 0.0).unwrap();
        assert!(apply_dab(&mut volume, &mut deltas, point, 0.6, 0.15, 0.3).unwrap());
        let first = volume.surface_height(0.0, 0.0).unwrap();
        assert!(first < original - 0.05, "{first} vs {original}");
        for _ in 0..10 {
            apply_dab(&mut volume, &mut deltas, point, 0.6, 0.15, 0.3).unwrap();
        }
        let repeated = volume.surface_height(0.0, 0.0).unwrap();
        assert!(repeated < first);
        assert!(deltas.values().all(|(_, amount)| *amount >= -0.30001));
        assert_eq!(volume.surface_height(3.0, 3.0).unwrap(), original);
    }

    #[test]
    fn saved_density_excludes_ruts_but_retains_later_editor_edits() {
        let (_, mut volume, grid) = flat_terrain();
        let original = volume.clone();
        let mut state = DeformationState::default();
        let point = Vec3::new(0.0, 1.0, 0.0);
        apply_dab(&mut volume, &mut state.deltas, point, 0.6, 0.2, 0.4).unwrap();
        volume
            .apply_spherical_brush(point, 0.6, 0.1, 1.0, true)
            .unwrap();
        let mut expected = original.clone();
        expected
            .apply_spherical_brush(point, 0.6, 0.1, 1.0, true)
            .unwrap();
        let (clean, clean_grid) = state.authored_copy(&volume, &grid);
        for (position, _) in state.deltas.values() {
            let actual = clean.grid_sample_at(*position).unwrap();
            let wanted = expected.grid_sample_at(*position).unwrap();
            assert!((actual - wanted).abs() < 1e-5, "{actual} vs {wanted}");
        }
        assert!(
            (clean_grid.sample(0.0, 0.0) - clean.surface_height(0.0, 0.0).unwrap()).abs() < 1e-5
        );
        assert_ne!(volume.sample(point), clean.sample(point));
    }

    #[test]
    fn undo_restores_the_overlay_that_existed_at_the_stroke() {
        let (_, mut volume, grid) = flat_terrain();
        let mut state = DeformationState::default();
        let point = Vec3::new(0.0, 1.0, 0.0);
        let previous = volume
            .apply_spherical_brush(point, 0.6, 0.1, 1.0, true)
            .unwrap();
        apply_dab(&mut volume, &mut state.deltas, point, 0.6, 0.2, 0.4).unwrap();
        volume.restore_samples(&previous);
        state.restore_deltas(&previous.iter().map(|(p, _)| (*p, 0.0)).collect::<Vec<_>>());
        let (clean, _) = state.authored_copy(&volume, &grid);
        for (position, value) in previous {
            assert!((clean.grid_sample_at(position).unwrap() - value).abs() < 1e-5);
        }
    }

    #[test]
    fn clean_height_projection_covers_finer_compatibility_grids() {
        let (_, mut volume, _) = flat_terrain();
        let mut grid = HeightGrid {
            origin: Vec2::splat(-4.0),
            cell: 0.125,
            nx: 65,
            ny: 65,
            heights: vec![1.0; 65 * 65],
        };
        let mut state = DeformationState::default();
        apply_dab(
            &mut volume,
            &mut state.deltas,
            Vec3::new(0.0, 1.0, 0.0),
            0.6,
            0.2,
            0.4,
        )
        .unwrap();
        for z in 0..grid.ny {
            for x in 0..grid.nx {
                let wx = grid.origin.x + x as f32 * grid.cell;
                let wz = grid.origin.y + z as f32 * grid.cell;
                grid.heights[z * grid.nx + x] = volume.surface_height(wx, wz).unwrap();
            }
        }
        let (clean, clean_grid) = state.authored_copy(&volume, &grid);
        for z in 0..grid.ny {
            for x in 0..grid.nx {
                let wx = grid.origin.x + x as f32 * grid.cell;
                let wz = grid.origin.y + z as f32 * grid.cell;
                assert!(
                    (clean_grid.heights[z * grid.nx + x] - clean.surface_height(wx, wz).unwrap())
                        .abs()
                        < 1e-5
                );
            }
        }
    }

    #[test]
    fn terrain_regeneration_discards_session_overlay() {
        let (_, mut volume, _) = flat_terrain();
        let mut state = DeformationState::default();
        apply_dab(
            &mut volume,
            &mut state.deltas,
            Vec3::new(0.0, 1.0, 0.0),
            0.6,
            0.2,
            0.4,
        )
        .unwrap();
        state.pending.insert(IVec3::ZERO, PendingDab::default());
        state.reset(42);
        assert!(state.deltas.is_empty() && state.pending.is_empty());
        assert_eq!(state.seed, Some(42));
    }
}
