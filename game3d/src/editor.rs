//! In-game world editor: sculpt the map you're standing in.
//!
//! Toggle with `F2` (panel + orbit camera, walker freezes — same manners
//! as the 2D editor). It currently offers raise / lower / flatten /
//! smooth / roughen brushes driven by the mouse, with dirty-chunk rebuilds (only
//! touched tiles re-mesh), capped undo, and a save section offering both
//! "save as new map" and "overwrite this map" (your call every time).
//!
//! Height grids are the editable and saved source of truth. Mesh rebuilds
//! are coalesced during strokes; tyre deformation is excluded from saves.

use std::collections::{HashMap, HashSet};

use bevy::ecs::message::MessageReader;
use bevy::input::mouse::{MouseButton, MouseMotion, MouseWheel};
use bevy::prelude::*;
use bevy::tasks::{futures_lite::future, AsyncComputeTaskPool, Task};
use bevy::window::PrimaryWindow;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::maps::{
    bake_grid, find_maps_dir, sanitise_id, serialize_objects, BrushOp, HeightsKind, MapDef,
    TerrainHeights,
};
use crate::player::{FollowCamera, Player};
use crate::terrain::{
    build_chunk_mesh, chunk_count, chunk_size, HeightSource, TerrainChunk, TerrainConfig,
};
use crate::world_terrain::WorldTerrainSettings;

// Brush defaults.
const DEFAULT_RADIUS: f32 = 4.0;
const DEFAULT_STRENGTH: f32 = 2.0; // height units per second at the centre
                                   // Orbit camera defaults/limits.
const ORBIT_DIST: f32 = 25.0;
const ORBIT_MIN_DIST: f32 = 4.0;
const ORBIT_MAX_DIST: f32 = 80.0;
const ORBIT_MIN_PITCH: f32 = 0.12;
const ORBIT_MAX_PITCH: f32 = 1.45;
// Ray-march stride (world units) and reach for brush picking.
const MARCH_STEP: f32 = 0.5;
const MARCH_MAX_DIST: f32 = 500.0;
const MAX_MESH_TASKS: usize = 2;
// Maximum retained undo strokes.
const UNDO_DEPTH: usize = 25;

/// Editor UI + camera + stroke state. `open` freezes the walker and hands
/// the camera to the orbit rig; everything else only runs while open.
#[derive(Resource)]
pub struct EditorState {
    pub open: bool,
    pub tool: BrushOp,
    road_tool: bool,
    active_road: Option<usize>,
    pub radius: f32,
    pub strength: f32,
    /// Brush target the mouse currently points at (ring cursor + dab spot).
    pub brush_point: Option<Vec3>,
    /// True between LMB press and release (one undo entry per stroke).
    pub(crate) sculpting: bool,
    pending_meshes: Vec<IVec2>,
    /// Orbit rig (live while open).
    orbit_target: Vec3,
    orbit_yaw: f32,
    orbit_pitch: f32,
    orbit_dist: f32,
    /// Save-as folder name field.
    pub save_name: String,
    /// Overwrite needs two clicks (first arms, second writes).
    arm_overwrite: bool,
    /// Last save/error note shown in the panel.
    pub status: String,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            open: false,
            tool: BrushOp::Raise,
            road_tool: false,
            active_road: None,
            radius: DEFAULT_RADIUS,
            strength: DEFAULT_STRENGTH,
            brush_point: None,
            sculpting: false,
            pending_meshes: Vec::new(),
            orbit_target: Vec3::ZERO,
            orbit_yaw: 0.0,
            orbit_pitch: 0.8,
            orbit_dist: ORBIT_DIST,
            save_name: String::new(),
            arm_overwrite: false,
            status: String::new(),
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct TerrainMeshTasks {
    active: HashMap<IVec2, MeshTask>,
}

impl TerrainMeshTasks {
    pub(crate) fn is_busy(&self, state: &EditorState) -> bool {
        !self.active.is_empty() || !state.pending_meshes.is_empty()
    }
}

struct MeshTask {
    task: Task<Result<Mesh, String>>,
    handle: Handle<Mesh>,
    seed: u32,
}

impl EditorState {
    pub(crate) fn queue_mesh_chunks(&mut self, chunks: &[IVec2]) {
        for &chunk in chunks {
            if !self.pending_meshes.contains(&chunk) {
                self.pending_meshes.push(chunk);
            }
        }
    }
}

/// One height-grid snapshot per stroke.
#[derive(Resource, Default)]
pub struct UndoStack {
    strokes: Vec<UndoStroke>,
    active: Option<UndoStroke>,
}

#[derive(Default)]
struct UndoStroke {
    grid: Option<crate::maps::HeightGrid>,
    roads: Option<Vec<crate::maps::Road>>,
    deformation_deltas: HashMap<usize, f32>,
    touched: HashSet<usize>,
    mesh_chunks: Vec<IVec2>,
}

impl UndoStroke {
    fn restore_terrain(
        &self,
        grid: &mut crate::maps::HeightGrid,
        deformation: Option<&mut crate::terrain_deformation::DeformationState>,
    ) {
        let Some(before) = &self.grid else { return };
        for &index in &self.touched {
            grid.heights[index] = before.heights[index];
        }
        if let Some(deformation) = deformation {
            deformation.restore_deltas(&self.touched, &self.deformation_deltas);
        }
    }
}

impl UndoStack {
    fn begin(
        &mut self,
        grid: &crate::maps::HeightGrid,
        deformation: Option<&crate::terrain_deformation::DeformationState>,
    ) {
        self.active = Some(UndoStroke {
            grid: Some(grid.clone()),
            deformation_deltas: deformation
                .map_or_else(HashMap::new, |state| state.snapshot_deltas()),
            ..default()
        });
    }

    fn record_affected(&mut self, grid: &crate::maps::HeightGrid, center: Vec2, radius: f32) {
        let Some(active) = &mut self.active else {
            return;
        };
        let min_x = (((center.x - radius - grid.origin.x) / grid.cell).floor() as isize).max(0);
        let max_x = (((center.x + radius - grid.origin.x) / grid.cell).ceil() as isize)
            .min(grid.nx as isize - 1);
        let min_z = (((center.y - radius - grid.origin.y) / grid.cell).floor() as isize).max(0);
        let max_z = (((center.y + radius - grid.origin.y) / grid.cell).ceil() as isize)
            .min(grid.ny as isize - 1);
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let position = grid.origin + Vec2::new(x as f32, z as f32) * grid.cell;
                if position.distance_squared(center) <= radius * radius {
                    active.touched.insert(z as usize * grid.nx + x as usize);
                }
            }
        }
    }

    fn record_mesh_chunks(&mut self, chunks: &[IVec2]) {
        let Some(active) = &mut self.active else {
            return;
        };
        for &chunk in chunks {
            if !active.mesh_chunks.contains(&chunk) {
                active.mesh_chunks.push(chunk);
            }
        }
    }

    fn finish(&mut self) {
        if let Some(active) = self.active.take() {
            if self.strokes.len() >= UNDO_DEPTH {
                self.strokes.remove(0);
            }
            self.strokes.push(active);
        }
    }

    fn pop(&mut self) -> Option<UndoStroke> {
        self.strokes.pop()
    }

    fn record_roads(&mut self, roads: &[crate::maps::Road]) {
        self.finish();
        if self.strokes.len() >= UNDO_DEPTH {
            self.strokes.remove(0);
        }
        self.strokes.push(UndoStroke {
            roads: Some(roads.to_vec()),
            ..default()
        });
    }
}

/// March a ray through a heightfield: stride until below the surface, then
/// bisect to the crossing. Returns the hit point, or `None` for sky.
/// Pure — the editor calls this with the mouse ray, tests with flat land.
pub fn march_ray(
    origin: Vec3,
    dir: Vec3,
    heights: &dyn HeightSource,
    max_dist: f32,
    step: f32,
) -> Option<Vec3> {
    let step = step.max(0.01);
    let mut prev = origin;
    let mut t = 0.0;
    while t <= max_dist {
        let p = origin + dir * t;
        if p.y <= heights.height(p.x, p.z) {
            let (mut lo, mut hi) = (prev, p);
            for _ in 0..16 {
                let mid = (lo + hi) * 0.5;
                if mid.y <= heights.height(mid.x, mid.z) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return Some((lo + hi) * 0.5);
        }
        prev = p;
        t += step;
    }
    None
}

/// Chunk tiles overlapped by a brush disc (world centre + radius): only
/// these re-mesh per dab. Pure — pinned by tests below.
pub fn dirty_chunks(config: &TerrainConfig, center: Vec2, radius: f32) -> Vec<IVec2> {
    let count = chunk_count(config);
    let size = chunk_size(config);
    let half = Vec2::new(config.size.x, config.size.y) * 0.5;
    let to_chunk = |v: f32, half_axis: f32, cell: f32, max: i32| {
        (((v + half_axis) / cell).floor() as i32).clamp(0, max)
    };
    let min_cx = to_chunk(center.x - radius, half.x, size.x, count.x as i32 - 1);
    let max_cx = to_chunk(center.x + radius, half.x, size.x, count.x as i32 - 1);
    let min_cz = to_chunk(center.y - radius, half.y, size.y, count.y as i32 - 1);
    let max_cz = to_chunk(center.y + radius, half.y, size.y, count.y as i32 - 1);
    let mut out = Vec::new();
    for cx in min_cx..=max_cx {
        for cz in min_cz..=max_cz {
            out.push(IVec2::new(cx, cz));
        }
    }
    out
}

/// Bevy glue: context-dependent editor systems run in the egui pass.
/// Background mesh results are applied in Update before asset events flush.
pub struct EditorPlugin;

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorState>()
            .init_resource::<UndoStack>()
            .init_resource::<TerrainMeshTasks>()
            .add_systems(Update, rebuild_pending_height_meshes)
            .add_systems(
                EguiPrimaryContextPass,
                (
                    crate::vehicle::interact_vehicle,
                    crate::vehicle::sync_vehicle_physics,
                    toggle_editor,
                    sculpt_system,
                    road_point_system,
                    orbit_camera_system,
                    draw_brush_marker,
                    undo_system,
                    editor_panel,
                    crate::vehicle::vehicle_hint,
                    crate::vehicle::reset_vehicle,
                )
                    .chain(),
            );
    }
}

// `F2` opens/closes the editor, except while typing.
// Opening bakes noise land into a working grid so there is always
// something sculptable; the orbit rig starts over the walker.
fn editor_toggle_requested(
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    world_mode: bool,
    in_vehicle: bool,
) -> bool {
    keys.just_pressed(KeyCode::F2) && !typing && !world_mode && !in_vehicle
}

#[allow(clippy::too_many_arguments)]
fn toggle_editor(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut state: ResMut<EditorState>,
    mut undo: ResMut<UndoStack>,
    mut heights: ResMut<TerrainHeights>,
    config: Res<TerrainConfig>,
    mut def: ResMut<MapDef>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    mut notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
    driving: Res<crate::vehicle::Driving>,
    players: Query<&Transform, With<Player>>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if keys.just_pressed(KeyCode::F2)
        && !typing
        && world_settings
            .as_ref()
            .is_some_and(|settings| settings.enabled)
    {
        if let Some(notifications) = &mut notifications {
            notifications.notify("World editing is not available here yet. The original editor is available on the authored map.");
        }
    }
    if !editor_toggle_requested(
        &keys,
        typing,
        world_settings
            .as_ref()
            .is_some_and(|settings| settings.enabled),
        driving.vehicle.is_some(),
    ) {
        return;
    }
    state.open = !state.open;
    undo.finish();
    state.sculpting = false;
    state.arm_overwrite = false;
    if state.open {
        crate::logging::note(
            "world_editor",
            &format!("Opened editor for map '{}'", def.id),
        );
        // Opening the editor makes procedural terrain editable and disables regrowth.
        if heights.is_noise() {
            if let HeightsKind::Noise(noise) = &heights.kind {
                let total = Vec2::new(config.size.x, config.size.y);
                let count = chunk_count(&config);
                heights.kind = HeightsKind::Grid(bake_grid(
                    Vec2::new(-total.x * 0.5, -total.y * 0.5),
                    total,
                    count.x as usize * config.resolution.max(1) as usize + 1,
                    count.y as usize * config.resolution.max(1) as usize + 1,
                    noise,
                ));
                state.status = "Noise baked to an editable grid — sculpt away!".to_string();
            }
        } else if def.procedural() {
            state.status = "Noise baked to an editable grid — sculpt away!".to_string();
        } else {
            state.status.clear();
        }
        def.grid_active = true;
        state.save_name = format!("{}_edit", def.id);
        state.orbit_target = players
            .iter()
            .next()
            .map(|t| t.translation)
            .unwrap_or(Vec3::ZERO);
        state.orbit_dist = ORBIT_DIST;
    } else {
        crate::logging::note(
            "world_editor",
            &format!("Closed editor for map '{}'", def.id),
        );
    }
}

// Mouse ray from the cursor through the follow camera (None when the
// cursor leaves the window or the camera mis-projects).
fn cursor_ray(
    cameras: &Query<(&Camera, &GlobalTransform), With<FollowCamera>>,
    windows: &Query<&Window, With<PrimaryWindow>>,
) -> Option<(Vec3, Vec3)> {
    let cursor = windows.iter().next()?.cursor_position()?;
    let (camera, transform) = cameras.iter().next()?;
    let ray = camera.viewport_to_world(transform, cursor).ok()?;
    Some((ray.origin, ray.get_point(1.0) - ray.origin))
}

// True while the pointer is busy with the panel (sculpt/orbit yield).
fn pointer_busy(contexts: &mut EguiContexts) -> bool {
    contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_pointer_input())
        .unwrap_or(false)
}

// Per-frame sculpt: track the brush point and update nearby height samples.
#[allow(clippy::too_many_arguments)]
fn sculpt_system(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut contexts: EguiContexts,
    mut state: ResMut<EditorState>,
    mut heights: ResMut<TerrainHeights>,
    config: Res<TerrainConfig>,
    cameras: Query<(&Camera, &GlobalTransform), With<FollowCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut undo: ResMut<UndoStack>,
    deformation: Option<Res<crate::terrain_deformation::DeformationState>>,
) {
    if !state.open {
        return;
    }
    // Hover preview always tracks (cheap march, drives the ring cursor).
    state.brush_point = if pointer_busy(&mut contexts) {
        None
    } else {
        cursor_ray(&cameras, &windows).and_then(|(origin, dir)| {
            march_ray(origin, dir, heights.as_source(), MARCH_MAX_DIST, MARCH_STEP)
        })
    };
    let holding = mouse.pressed(MouseButton::Left);
    if state.road_tool {
        if state.sculpting {
            undo.finish();
            state.sculpting = false;
        }
        return;
    }
    if !holding {
        if state.sculpting {
            undo.finish();
        }
        state.sculpting = false;
        return;
    }
    let Some(point) = state.brush_point else {
        if state.sculpting {
            undo.finish();
        }
        state.sculpting = false;
        return;
    };
    if !state.sculpting {
        let HeightsKind::Grid(grid) = &mut heights.kind else {
            return;
        };
        undo.begin(grid, deformation.as_deref());
        state.sculpting = true;
        crate::logging::note(
            "world_editor",
            &format!(
                "Started {:?} brush stroke at ({:.1}, {:.1}), radius {:.1}",
                state.tool, point.x, point.z, state.radius
            ),
        );
    }
    let HeightsKind::Grid(grid) = &mut heights.kind else {
        return;
    };
    undo.record_affected(grid, point.xz(), state.radius);
    grid.apply_brush(
        point.xz(),
        state.radius,
        state.strength,
        time.delta_secs(),
        state.tool,
    );
    // Normals sample one grid cell beyond the affected vertices.
    let halo = grid.cell;
    let dirty = dirty_chunks(&config, Vec2::new(point.x, point.z), state.radius + halo);
    undo.record_mesh_chunks(&dirty);
    state.queue_mesh_chunks(&dirty);
}

// Each click appends a control point; finishing starts a separate spline.
fn road_point_system(
    mouse: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<EditorState>,
    mut def: ResMut<MapDef>,
    mut undo: ResMut<UndoStack>,
) {
    if !state.open || !state.road_tool || !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    let Some(point) = state.brush_point else {
        return;
    };
    let road_index = state.active_road.filter(|&index| index < def.roads.len());
    if let Some(index) = road_index {
        let road = &def.roads[index];
        if road.points.len() >= crate::maps::roads::MAX_ROAD_POINTS {
            state.status = "This road has reached its point limit.".to_string();
            return;
        }
        if road
            .points
            .last()
            .is_some_and(|last| last.distance_squared(point.xz()) < 0.01)
        {
            state.status = "Place the next point farther away.".to_string();
            return;
        }
    } else if def.roads.len() >= crate::maps::roads::MAX_ROADS {
        state.status = "This map has reached its road limit.".to_string();
        return;
    }
    undo.record_roads(&def.roads);
    let index = match road_index {
        Some(index) => index,
        None => {
            def.roads.push(crate::maps::Road::default());
            let index = def.roads.len() - 1;
            state.active_road = Some(index);
            index
        }
    };
    def.roads[index].points.push(point.xz());
    state.status = format!(
        "Road: {} point(s). Click to add more.",
        def.roads[index].points.len()
    );
}

// Extract meshes on worker threads. A tile edited during a build stays queued
// for another snapshot, so the final mesh always catches up after release.
fn rebuild_pending_height_meshes(
    mut state: ResMut<EditorState>,
    mut tasks: ResMut<TerrainMeshTasks>,
    config: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    mut meshes: ResMut<Assets<Mesh>>,
    chunks: Query<(&TerrainChunk, &Mesh3d)>,
) {
    tasks.active.retain(|coord, job| {
        let Some(result) = future::block_on(future::poll_once(&mut job.task)) else {
            return true;
        };
        match result {
            Ok(mesh) if job.seed == config.seed => {
                if !state.pending_meshes.contains(coord)
                    && chunks
                        .iter()
                        .any(|(chunk, handle)| chunk.coord == *coord && handle.0 == job.handle)
                {
                    if let Some(mut asset) = meshes.get_mut(&job.handle) {
                        *asset = mesh;
                    } else {
                        crate::logging::error(
                            "world_editor",
                            "Terrain mesh asset is no longer available",
                        );
                    }
                }
            }
            Ok(_) => {}
            Err(error) => crate::logging::error("world_editor", &error),
        }
        false
    });

    if tasks.active.len() >= MAX_MESH_TASKS {
        return;
    }
    let Some(index) = state
        .pending_meshes
        .iter()
        .position(|coord| !tasks.active.contains_key(coord))
    else {
        return;
    };
    let coord = state.pending_meshes.remove(index);
    let Some((_, handle)) = chunks.iter().find(|(chunk, _)| chunk.coord == coord) else {
        crate::logging::error(
            "world_editor",
            &format!("Terrain chunk {coord:?} is no longer available"),
        );
        return;
    };
    let HeightsKind::Grid(grid) = &heights.kind else {
        crate::logging::error(
            "world_editor",
            "Cannot rebuild terrain without a height grid",
        );
        return;
    };
    let snapshot = snapshot_height_chunk(&config, grid, coord);
    let seed = config.seed;
    let config = config.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let source = crate::maps::GridHeightSource { grid: snapshot };
        Ok(build_chunk_mesh(&config, &source, coord))
    });
    tasks.active.insert(
        coord,
        MeshTask {
            task,
            handle: handle.0.clone(),
            seed,
        },
    );
}

// Include a one-cell halo so edge normals match adjacent tiles.
fn snapshot_height_chunk(
    config: &TerrainConfig,
    grid: &crate::maps::HeightGrid,
    coord: IVec2,
) -> crate::maps::HeightGrid {
    let resolution = config.resolution.clamp(
        crate::terrain::MIN_RESOLUTION,
        crate::terrain::MAX_RESOLUTION,
    ) as usize;
    let start_x = (coord.x as usize * resolution).saturating_sub(1);
    let start_z = (coord.y as usize * resolution).saturating_sub(1);
    let end_x = ((coord.x as usize + 1) * resolution + 1).min(grid.nx - 1);
    let end_z = ((coord.y as usize + 1) * resolution + 1).min(grid.ny - 1);
    let nx = end_x - start_x + 1;
    let ny = end_z - start_z + 1;
    let mut heights = Vec::with_capacity(nx * ny);
    for z in start_z..=end_z {
        heights.extend_from_slice(&grid.heights[z * grid.nx + start_x..=z * grid.nx + end_x]);
    }
    crate::maps::HeightGrid {
        origin: grid.origin + Vec2::new(start_x as f32, start_z as f32) * grid.cell,
        cell: grid.cell,
        nx,
        ny,
        heights,
    }
}

// Orbit rig while open: RMB-drag orbits, wheel zooms, WASD/arrows pan the
// target across the ground. Yields to the panel like sculpting does.
#[allow(clippy::too_many_arguments)]
fn orbit_camera_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut contexts: EguiContexts,
    mut state: ResMut<EditorState>,
    mut cameras: Query<&mut Transform, With<FollowCamera>>,
) {
    if !state.open {
        return;
    }
    if pointer_busy(&mut contexts) {
        return;
    }
    if mouse.pressed(MouseButton::Right) {
        for event in motion.read() {
            state.orbit_yaw -= event.delta.x * 0.005;
            state.orbit_pitch =
                (state.orbit_pitch + event.delta.y * 0.005).clamp(ORBIT_MIN_PITCH, ORBIT_MAX_PITCH);
        }
    }
    for event in wheel.read() {
        state.orbit_dist =
            (state.orbit_dist * (1.0 - event.y * 0.1)).clamp(ORBIT_MIN_DIST, ORBIT_MAX_DIST);
    }
    // Pan across the ground, yaw-relative, speed scaled to distance.
    let mut pan = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        pan.y -= 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        pan.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        pan.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        pan.x += 1.0;
    }
    if pan != Vec2::ZERO {
        let (sin, cos) = state.orbit_yaw.sin_cos();
        // Camera-relative ground axes (forward = away from camera).
        let forward = Vec3::new(-sin, 0.0, -cos);
        let right = Vec3::new(cos, 0.0, -sin);
        let speed = state.orbit_dist * 0.8;
        state.orbit_target +=
            (right * pan.x - forward * pan.y).normalize_or_zero() * speed * time.delta_secs();
    }
    let (sin, cos) = state.orbit_yaw.sin_cos();
    let offset = Vec3::new(
        sin * state.orbit_pitch.cos(),
        state.orbit_pitch.sin(),
        cos * state.orbit_pitch.cos(),
    ) * state.orbit_dist;
    for mut cam in cameras.iter_mut() {
        cam.translation = state.orbit_target + offset;
        cam.look_at(state.orbit_target, Vec3::Y);
    }
}

// Brush ring cursor: a ground-plane cross at the brush point, sized to the
// brush radius and tinted per tool (gizmo lines — zero API risk, always
// visible against the paint).
fn draw_brush_marker(
    state: Res<EditorState>,
    def: Res<MapDef>,
    heights: Res<TerrainHeights>,
    mut gizmos: Gizmos,
) {
    if !state.open {
        return;
    }
    if state.road_tool {
        if let Some(road) = state.active_road.and_then(|index| def.roads.get(index)) {
            for point in &road.points {
                let p = Vec3::new(point.x, heights.height(point.x, point.y) + 0.2, point.y);
                gizmos.line(p - Vec3::X * 0.35, p + Vec3::X * 0.35, Color::WHITE);
                gizmos.line(p - Vec3::Z * 0.35, p + Vec3::Z * 0.35, Color::WHITE);
            }
        }
        if let Some(point) = state.brush_point {
            let p = point + Vec3::Y * 0.15;
            gizmos.line(p - Vec3::X * 0.5, p + Vec3::X * 0.5, Color::WHITE);
            gizmos.line(p - Vec3::Z * 0.5, p + Vec3::Z * 0.5, Color::WHITE);
        }
        return;
    }
    let Some(point) = state.brush_point else {
        return;
    };
    let color = match state.tool {
        BrushOp::Raise => Color::srgb(0.3, 1.0, 0.3),
        BrushOp::Lower => Color::srgb(1.0, 0.35, 0.3),
        BrushOp::Flatten => Color::srgb(0.35, 0.6, 1.0),
        BrushOp::Smooth => Color::srgb(1.0, 0.9, 0.3),
        BrushOp::Roughen => Color::srgb(0.85, 0.45, 1.0),
    };
    let r = state.radius;
    let p = point + Vec3::Y * 0.15;
    gizmos.line(
        p + Vec3::new(-r, 0.0, 0.0),
        p + Vec3::new(r, 0.0, 0.0),
        color,
    );
    gizmos.line(
        p + Vec3::new(0.0, 0.0, -r),
        p + Vec3::new(0.0, 0.0, r),
        color,
    );
}

// Ctrl+Z restores one stroke and queues only the tiles touched by that stroke.
#[allow(clippy::too_many_arguments)]
fn undo_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut state: ResMut<EditorState>,
    mut heights: ResMut<TerrainHeights>,
    mut undo: ResMut<UndoStack>,
    mut def: ResMut<MapDef>,
    mut deformation: Option<ResMut<crate::terrain_deformation::DeformationState>>,
) {
    if !state.open {
        return;
    }
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if typing {
        return;
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    if !ctrl || !keys.just_pressed(KeyCode::KeyZ) {
        return;
    }
    let Some(stroke) = undo.pop() else {
        return;
    };
    if let Some(roads) = stroke.roads {
        def.roads = roads;
        if state
            .active_road
            .is_some_and(|index| index >= def.roads.len())
        {
            state.active_road = None;
        }
        state.status = "Undid the last road point.".to_string();
        return;
    }
    crate::logging::note("world_editor", "Undid the last terrain sculpt stroke");
    if let HeightsKind::Grid(grid) = &mut heights.kind {
        stroke.restore_terrain(grid, deformation.as_deref_mut());
    }
    state.queue_mesh_chunks(&stroke.mesh_chunks);
}

// Serialize a grid to heights CSV (ny rows, row-major from min-z — the
// exact shape the loader validates against).
fn serialize_heights_csv(grid: &crate::maps::HeightGrid) -> String {
    let mut out = String::with_capacity(grid.heights.len() * 8);
    for iz in 0..grid.ny {
        for ix in 0..grid.nx {
            if ix > 0 {
                out.push(',');
            }
            out.push_str(&format!("{:.4}", grid.heights[iz * grid.nx + ix]));
        }
        out.push('\n');
    }
    out
}

// Serialize a map record (mirrors the shipped map.xml shape).
fn serialize_map_xml(
    id: &str,
    name: &str,
    def: &MapDef,
    version: u32,
    heightmap: Option<&str>,
    objects: Option<&str>,
) -> String {
    let total = def.total_size();
    let chunk_x = total.x / def.chunks.x.max(1) as f32;
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<map id=\"{}\" name=\"{}\" author=\"{}\" version=\"{}\">\n",
        id, name, def.author, version
    ));
    out.push_str(&format!(
        "    <description>{}</description>\n",
        def.description
    ));
    out.push_str(&format!(
        "    <chunks x=\"{}\" y=\"{}\" />\n",
        def.chunks.x.max(1),
        def.chunks.y.max(1)
    ));
    out.push_str(&format!("    <chunk_size>{:.3}</chunk_size>\n", chunk_x));
    out.push_str(&format!(
        "    <resolution>{}</resolution>\n",
        def.resolution
    ));
    out.push_str(&format!(
        "    <height_scale>{:.3}</height_scale>\n",
        def.height_scale
    ));
    out.push_str(&format!("    <seed>{}</seed>\n", def.seed));
    out.push_str(&format!("    <octaves>{}</octaves>\n", def.octaves));
    if let Some(file) = heightmap {
        out.push_str(&format!("    <heightmap file=\"{}\" />\n", file));
    }
    if let Some(file) = objects {
        out.push_str(&format!("    <objects file=\"{}\" />\n", file));
    }
    if !def.roads.is_empty() {
        out.push_str("    <roads file=\"roads.xml\" />\n");
    }
    out.push_str("</map>\n");
    out
}

// Atomic file write (tmp + rename, the repo-standard save discipline).
fn atomic_write(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

// "Save as new map": fresh folder with heights and optional objects. Refuses to clobber
// an existing folder — pick another name or overwrite instead.
fn save_as_new(
    maps_dir: &std::path::Path,
    name: &str,
    def: &MapDef,
    grid: &crate::maps::HeightGrid,
    heights: &dyn HeightSource,
) -> Result<String, String> {
    let dir = maps_dir.join(name);
    if dir.exists() {
        return Err(format!(
            "'{}' already exists — pick another name or overwrite",
            name
        ));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create folder: {}", e))?;
    let objects_file = if def.objects.is_empty() {
        None
    } else {
        Some("objects.xml")
    };
    if !def.roads.is_empty() {
        atomic_write(
            &dir.join("roads.xml"),
            &crate::maps::serialize_roads(&def.roads),
        )
        .map_err(|e| format!("roads.xml failed: {}", e))?;
    }
    atomic_write(
        &dir.join("map.xml"),
        &serialize_map_xml(name, name, def, 1, Some("heights.csv"), objects_file),
    )
    .map_err(|e| format!("map.xml failed: {}", e))?;
    atomic_write(&dir.join("heights.csv"), &serialize_heights_csv(grid))
        .map_err(|e| format!("heights.csv failed: {}", e))?;
    if !def.objects.is_empty() {
        let baked: Vec<crate::maps::MapObject> = def
            .objects
            .iter()
            .map(|obj| crate::maps::MapObject {
                y: Some(obj.y.unwrap_or_else(|| heights.height(obj.x, obj.z))),
                ..obj.clone()
            })
            .collect();
        atomic_write(&dir.join("objects.xml"), &serialize_objects(&baked))
            .map_err(|e| format!("objects.xml failed: {}", e))?;
    }
    Ok(format!("Saved as new map '{}' — now editing it!", name))
}

// "Overwrite this map": heights and objects
// into the open map's folder. Creates the folder when the map was a
// builtin fallback (first save christens it).
fn overwrite_map(
    maps_dir: &std::path::Path,
    def: &mut MapDef,
    grid: &crate::maps::HeightGrid,
    heights: &dyn HeightSource,
) -> Result<String, String> {
    let dir = maps_dir.join(&def.id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create folder: {}", e))?;
    let objects_file = if def.objects.is_empty() {
        None
    } else {
        Some("objects.xml")
    };
    if !def.roads.is_empty() {
        atomic_write(
            &dir.join("roads.xml"),
            &crate::maps::serialize_roads(&def.roads),
        )
        .map_err(|e| format!("roads.xml failed: {}", e))?;
    }
    atomic_write(
        &dir.join("map.xml"),
        &serialize_map_xml(
            &def.id.clone(),
            &def.name.clone(),
            def,
            def.version + 1,
            Some("heights.csv"),
            objects_file,
        ),
    )
    .map_err(|e| format!("map.xml failed: {}", e))?;
    atomic_write(&dir.join("heights.csv"), &serialize_heights_csv(grid))
        .map_err(|e| format!("heights.csv failed: {}", e))?;
    if !def.objects.is_empty() {
        let baked: Vec<crate::maps::MapObject> = def
            .objects
            .iter()
            .map(|obj| crate::maps::MapObject {
                y: Some(obj.y.unwrap_or_else(|| heights.height(obj.x, obj.z))),
                ..obj.clone()
            })
            .collect();
        atomic_write(&dir.join("objects.xml"), &serialize_objects(&baked))
            .map_err(|e| format!("objects.xml failed: {}", e))?;
    }
    def.version += 1;
    def.heightmap_file = Some("heights.csv".to_string());
    def.density_file = None;
    def.objects_file = objects_file.map(|s| s.to_string());
    def.roads_file = (!def.roads.is_empty()).then(|| "roads.xml".to_string());
    def.grid_active = true;
    Ok(format!("Overwrote '{}' (now v{})!", def.id, def.version))
}

// The editor panel: tool picker, brush sliders, undo, save section (name
// field + save-as-new / two-click overwrite), hints. Skipped while closed.
#[allow(clippy::too_many_arguments)]
fn editor_panel(
    mut contexts: EguiContexts,
    mut state: ResMut<EditorState>,
    mut def: ResMut<MapDef>,
    heights: Res<TerrainHeights>,
    mut undo: ResMut<UndoStack>,
    deformation: Option<Res<crate::terrain_deformation::DeformationState>>,
) {
    if !state.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Window::new("World Editor").show(ctx, |ui| {
        ui.label(format!(
            "World: {} ({}x{} chunks, {} object{}) — {}",
            def.name,
            def.chunks.x.max(1),
            def.chunks.y.max(1),
            def.objects.len(),
            if def.objects.len() == 1 { "" } else { "s" },
            if def.procedural() { "noise land" } else { "authored land" },
        ));
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut state.road_tool, false, "Terrain");
            ui.selectable_value(&mut state.road_tool, true, "Roads");
        });
        if state.road_tool {
            ui.label("Click on the terrain to add road points.");
            ui.label(format!("{} road(s)", def.roads.len()));
            egui::ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                for (index, road) in def.roads.iter().enumerate() {
                    if ui.selectable_label(
                        state.active_road == Some(index),
                        format!("Road {} ({} points)", index + 1, road.points.len()),
                    ).clicked() {
                        state.active_road = Some(index);
                    }
                }
            });
            if ui.button("Finish road / start another").clicked() {
                state.active_road = None;
                state.status = "Click to start a new road.".to_string();
            }
            if let Some(index) = state.active_road.filter(|&index| index < def.roads.len()) {
                if ui.button("Delete selected road").clicked() {
                    undo.record_roads(&def.roads);
                    def.roads.remove(index);
                    state.active_road = None;
                    state.status = "Road deleted.".to_string();
                }
            }
        } else {
            ui.label("Brush:");
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut state.tool, BrushOp::Raise, "Raise")
                    .on_hover_text("Push terrain upward.");
                ui.selectable_value(&mut state.tool, BrushOp::Lower, "Lower")
                    .on_hover_text("Push terrain downward.");
                ui.selectable_value(&mut state.tool, BrushOp::Flatten, "Flatten")
                    .on_hover_text("Ease terrain toward the height under the brush centre.");
                ui.selectable_value(&mut state.tool, BrushOp::Smooth, "Smooth")
                    .on_hover_text("Blend terrain toward its local neighbourhood average.");
                ui.selectable_value(&mut state.tool, BrushOp::Roughen, "Roughen")
                    .on_hover_text("Add repeatable, noisy terrain detail.");
            });
            let (brush_name, brush_help) = match state.tool {
                BrushOp::Raise => ("Raise", "Pushes terrain upward."),
                BrushOp::Lower => ("Lower", "Pushes terrain downward."),
                BrushOp::Flatten => ("Flatten", "Eases terrain toward the brush-centre height."),
                BrushOp::Smooth => ("Smooth", "Blends terrain toward its local average."),
                BrushOp::Roughen => ("Roughen", "Adds deterministic noise; the same stroke is repeatable."),
            };
            ui.label(
                egui::RichText::new(format!("Active brush: {brush_name} — {brush_help}"))
                    .strong()
                    .small(),
            );
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut state.radius, 1.0..=15.0).text("Radius"));
                ui.add(egui::Slider::new(&mut state.strength, 0.2..=8.0).text("Strength"));
            });
        }
        ui.horizontal(|ui| {
            // Undo pops through the panel too (same stack as Ctrl+Z).
            ui.label(format!("Undo: {} stroke{}", undo.strokes.len(), if undo.strokes.len() == 1 { "" } else { "s" }));
        });
        ui.separator();
        ui.label("Save:");
        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.text_edit_singleline(&mut state.save_name);
        });
        ui.horizontal(|ui| {
            if ui.button("Save as new map").clicked() {
                let name = sanitise_id(&state.save_name.clone());
                if name.is_empty() {
                    state.status = "Give the new map a name first!".to_string();
                } else if let HeightsKind::Grid(grid) = &heights.kind {
                    let clean_grid = deformation.as_ref().map_or_else(
                        || grid.clone(),
                        |deformation| deformation.authored_copy(grid),
                    );
                    let clean_heights = crate::maps::heightmap::GridHeightSource { grid: clean_grid.clone() };
                    match save_as_new(
                        &find_maps_dir(),
                        &name,
                        &def,
                        &clean_grid,
                        &clean_heights,
                    ) {
                        Ok(note) => {
                            crate::logging::note("world_editor", &note);
                            def.id = name.clone();
                            def.name = name;
                            def.version = 1;
                            def.heightmap_file = Some("heights.csv".to_string());
                            def.density_file = None;
                            def.roads_file = (!def.roads.is_empty()).then(|| "roads.xml".to_string());
                            if !def.objects.is_empty() {
                                def.objects_file = Some("objects.xml".to_string());
                            }
                            def.grid_active = true;
                            state.save_name = format!("{}_edit", def.id);
                            state.status = note;
                        }
                        Err(e) => {
                            crate::logging::error("world_editor", &e);
                            state.status = e;
                        }
                    }
                }
            }
            // Two-click overwrite: first click arms, second writes.
            let overwrite_label = if state.arm_overwrite {
                format!("Click again to overwrite '{}'!", def.id)
            } else {
                format!("Overwrite '{}'", def.id)
            };
            if ui.button(overwrite_label).clicked() {
                if !state.arm_overwrite {
                    state.arm_overwrite = true;
                    state.status = "Overwrite armed — click again to write!".to_string();
                } else if let HeightsKind::Grid(grid) = &heights.kind {
                    let clean_grid = deformation.as_ref().map_or_else(
                        || grid.clone(),
                        |deformation| deformation.authored_copy(grid),
                    );
                    let clean_heights = crate::maps::heightmap::GridHeightSource { grid: clean_grid.clone() };
                    match overwrite_map(
                        &find_maps_dir(),
                        &mut def,
                        &clean_grid,
                        &clean_heights,
                    ) {
                        Ok(note) => {
                            crate::logging::note("world_editor", &note);
                            state.status = note;
                            state.arm_overwrite = false;
                        }
                        Err(e) => {
                            crate::logging::error("world_editor", &e);
                            state.status = e;
                            state.arm_overwrite = false;
                        }
                    }
                }
            }
        });
        if !state.status.is_empty() {
            ui.label(egui::RichText::new(&state.status).small());
        }
        ui.separator();
        ui.label(
            egui::RichText::new(
                "LMB sculpt or add road points · RMB orbit · wheel zoom · WASD pan · Ctrl+Z undo · F2/Esc close",
            )
            .small()
            .weak(),
        );
        if ui.button("Close editor").clicked() {
            state.open = false;
            undo.finish();
            state.sculpting = false;
            state.arm_overwrite = false;
            crate::logging::note(
                "world_editor",
                &format!("Closed editor for map '{}'", def.id),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::HeightGrid;
    use crate::terrain::height_source::FlatHeightSource;

    #[test]
    fn only_f2_toggles_the_editor() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyE);
        assert!(!editor_toggle_requested(&keys, false, false, false));
        keys.press(KeyCode::F2);
        assert!(editor_toggle_requested(&keys, false, false, false));
        assert!(!editor_toggle_requested(&keys, true, false, false));
        assert!(!editor_toggle_requested(&keys, false, true, false));
        assert!(!editor_toggle_requested(&keys, false, false, true));
    }

    #[test]
    fn road_clicks_create_separate_splines_and_undo_snapshots() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<UndoStack>()
            .insert_resource(EditorState {
                open: true,
                road_tool: true,
                brush_point: Some(Vec3::new(1.0, 2.0, 3.0)),
                ..default()
            })
            .insert_resource(MapDef::builtin("test"))
            .add_systems(Update, road_point_system);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert_eq!(
            app.world().resource::<MapDef>().roads[0].points,
            vec![Vec2::new(1.0, 3.0)]
        );
        assert!(app
            .world_mut()
            .resource_mut::<UndoStack>()
            .pop()
            .unwrap()
            .roads
            .unwrap()
            .is_empty());

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset_all();
        {
            let mut state = app.world_mut().resource_mut::<EditorState>();
            state.brush_point = Some(Vec3::new(5.0, 2.0, 3.0));
            state.active_road = None;
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert_eq!(app.world().resource::<MapDef>().roads.len(), 2);
        assert_eq!(
            app.world_mut()
                .resource_mut::<UndoStack>()
                .pop()
                .unwrap()
                .roads
                .unwrap()
                .len(),
            1
        );
    }
    // Down rays hit flat land exactly; sky rays miss.
    #[test]
    fn march_hits_flat_and_misses_sky() {
        let flat = FlatHeightSource { height: 2.0 };
        let hit = march_ray(Vec3::new(1.0, 10.0, 3.0), Vec3::NEG_Y, &flat, 100.0, 0.5).unwrap();
        assert!((hit.x - 1.0).abs() < 1e-3);
        assert!((hit.z - 3.0).abs() < 1e-3);
        assert!((hit.y - 2.0).abs() < 1e-3);
        assert!(march_ray(Vec3::new(0.0, 10.0, 0.0), Vec3::Y, &flat, 100.0, 0.5).is_none());
        assert!(march_ray(Vec3::new(0.0, 3.0, 0.0), Vec3::X, &flat, 100.0, 0.5).is_none());
    }

    fn chunky_config() -> TerrainConfig {
        TerrainConfig {
            size: Vec2::new(100.0, 100.0),
            chunks: UVec2::new(5, 5),
            resolution: 64,
            ..TerrainConfig::default()
        }
    }

    // Small brush in the middle dirties exactly one tile.
    #[test]
    fn small_brush_dirties_one_chunk() {
        assert_eq!(
            dirty_chunks(&chunky_config(), Vec2::ZERO, 2.0),
            vec![IVec2::new(2, 2)]
        );
    }

    // Big brush dirties the whole board (25 tiles).
    #[test]
    fn big_brush_dirties_everything() {
        assert_eq!(dirty_chunks(&chunky_config(), Vec2::ZERO, 100.0).len(), 25);
    }

    // Brush on a tile corner spills onto its neighbours (2x2 tiles).
    #[test]
    fn corner_brush_spills_to_neighbours() {
        // Tile edges sit every 20 units: the (2,2)|(3,2)|(2,3)|(3,3)
        // corner is at (10,10).
        let mut dirty = dirty_chunks(&chunky_config(), Vec2::new(10.0, 10.0), 3.0);
        dirty.sort_by_key(|c| (c.x, c.y));
        assert_eq!(
            dirty,
            vec![
                IVec2::new(2, 2),
                IVec2::new(2, 3),
                IVec2::new(3, 2),
                IVec2::new(3, 3)
            ]
        );
    }

    #[test]
    fn sculpt_updates_coalesce_and_undo_tracks_affected_samples() {
        let mut state = EditorState::default();
        let chunk = IVec2::new(2, 3);
        state.queue_mesh_chunks(&[chunk, chunk]);
        assert_eq!(state.pending_meshes, vec![chunk]);

        let grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 2,
            ny: 2,
            heights: vec![0.0; 4],
        };
        let mut undo = UndoStack::default();
        undo.begin(&grid, None);
        undo.record_affected(&grid, Vec2::ZERO, 0.5);
        undo.record_affected(&grid, Vec2::ZERO, 0.5);
        undo.record_mesh_chunks(&[chunk, chunk]);
        undo.finish();
        let stroke = undo.pop().unwrap();
        assert_eq!(stroke.touched, HashSet::from([0]));
        assert_eq!(stroke.mesh_chunks, vec![chunk]);
    }

    #[test]
    fn undo_restores_only_sculpted_vertices_and_their_deformation() {
        let mut grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 3,
            ny: 3,
            heights: vec![1.0; 9],
        };
        let mut deformation = crate::terrain_deformation::DeformationState::default();
        let first = HashMap::from([(0, -0.2)]);
        deformation.restore_deltas(&HashSet::from([0]), &first);
        grid.heights[0] = 0.8;
        let mut undo = UndoStack::default();
        undo.begin(&grid, Some(&deformation));
        undo.record_affected(&grid, Vec2::ZERO, 0.5);
        grid.heights[0] = 1.2;
        undo.finish();

        deformation.restore_deltas(
            &HashSet::from([0, 8]),
            &HashMap::from([(0, -0.3), (8, -0.1)]),
        );
        grid.heights[0] -= 0.1;
        grid.heights[8] -= 0.1;
        undo.pop()
            .unwrap()
            .restore_terrain(&mut grid, Some(&mut deformation));
        let clean = deformation.authored_copy(&grid);
        assert!((grid.heights[0] - 0.8).abs() < 1e-6);
        assert!((grid.heights[8] - 0.9).abs() < 1e-6);
        assert!((clean.heights[0] - 1.0).abs() < 1e-6);
        assert!((clean.heights[8] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn chunk_snapshots_preserve_height_and_normal_seams() {
        let config = TerrainConfig {
            size: Vec2::splat(20.0),
            chunks: UVec2::new(3, 3),
            resolution: 7,
            ..default()
        };
        let source = crate::terrain::source_for(&config);
        let grid = bake_grid(-config.size * 0.5, config.size, 22, 22, &source);
        let full = crate::maps::GridHeightSource { grid: grid.clone() };
        for coord in [IVec2::ZERO, IVec2::new(1, 1), IVec2::new(2, 2)] {
            let snapshot = crate::maps::GridHeightSource {
                grid: snapshot_height_chunk(&config, &grid, coord),
            };
            let expected = build_chunk_mesh(&config, &full, coord);
            let actual = build_chunk_mesh(&config, &snapshot, coord);
            for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
                let expected = expected.attribute(attribute).unwrap().as_float3().unwrap();
                let actual = actual.attribute(attribute).unwrap().as_float3().unwrap();
                for (a, b) in actual.iter().zip(expected) {
                    assert!(Vec3::from_array(*a).distance(Vec3::from_array(*b)) < 1e-5);
                }
            }
        }
    }

    #[test]
    fn background_mesh_catches_up_after_edit_and_editor_close() {
        let config = TerrainConfig {
            size: Vec2::splat(4.0),
            chunks: UVec2::ONE,
            resolution: 8,
            height_scale: 2.0,
            ..default()
        };
        let grid = bake_grid(
            Vec2::splat(-2.0),
            config.size,
            9,
            9,
            &FlatHeightSource { height: 1.0 },
        );
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<TerrainMeshTasks>()
            .insert_resource(EditorState::default())
            .insert_resource(config.clone())
            .insert_resource(TerrainHeights {
                kind: HeightsKind::Grid(grid),
            })
            .add_systems(Update, rebuild_pending_height_meshes);
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::new(
                bevy::render::mesh::PrimitiveTopology::TriangleList,
                bevy::asset::RenderAssetUsages::default(),
            ));
        app.world_mut()
            .spawn((TerrainChunk { coord: IVec2::ZERO }, Mesh3d(handle.clone())));
        {
            let mut state = app.world_mut().resource_mut::<EditorState>();
            state.sculpting = true;
            state.queue_mesh_chunks(&[IVec2::ZERO]);
        }
        app.update();
        assert_eq!(app.world().resource::<TerrainMeshTasks>().active.len(), 1);
        if let HeightsKind::Grid(grid) = &mut app.world_mut().resource_mut::<TerrainHeights>().kind
        {
            grid.apply_brush(Vec2::ZERO, 1.0, 2.0, 1.0, BrushOp::Lower);
        }
        {
            let mut state = app.world_mut().resource_mut::<EditorState>();
            state.queue_mesh_chunks(&[IVec2::ZERO]);
            state.sculpting = false;
            state.open = false;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.update();
            if app.world().resource::<TerrainMeshTasks>().active.is_empty()
                && app
                    .world()
                    .resource::<EditorState>()
                    .pending_meshes
                    .is_empty()
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background mesh did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let expected = crate::terrain::build_chunk_mesh(
            &config,
            app.world().resource::<TerrainHeights>(),
            IVec2::ZERO,
        );
        let meshes = app.world().resource::<Assets<Mesh>>();
        let actual = meshes.get(&handle).unwrap();
        assert_eq!(actual.indices(), expected.indices());
        assert_eq!(
            actual.attribute(Mesh::ATTRIBUTE_POSITION),
            expected.attribute(Mesh::ATTRIBUTE_POSITION)
        );
    }

    #[test]
    fn stale_mesh_is_not_published_during_an_active_stroke() {
        let config = TerrainConfig {
            size: Vec2::splat(4.0),
            chunks: UVec2::ONE,
            resolution: 8,
            height_scale: 2.0,
            ..default()
        };
        let grid = bake_grid(
            Vec2::splat(-2.0),
            config.size,
            9,
            9,
            &FlatHeightSource { height: 1.0 },
        );
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<TerrainMeshTasks>()
            .insert_resource(EditorState::default())
            .insert_resource(config.clone())
            .insert_resource(TerrainHeights {
                kind: HeightsKind::Grid(grid),
            })
            .add_systems(Update, rebuild_pending_height_meshes);
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::new(
                bevy::render::mesh::PrimitiveTopology::TriangleList,
                bevy::asset::RenderAssetUsages::default(),
            ));
        let coord = IVec2::ZERO;
        app.world_mut()
            .spawn((TerrainChunk { coord }, Mesh3d(handle.clone())));
        app.update();
        let task =
            AsyncComputeTaskPool::get().spawn(async { Ok(Mesh::from(Cuboid::new(1.0, 1.0, 1.0))) });
        app.world_mut()
            .resource_mut::<TerrainMeshTasks>()
            .active
            .insert(
                coord,
                MeshTask {
                    task,
                    handle: handle.clone(),
                    seed: config.seed,
                },
            );
        {
            let mut state = app.world_mut().resource_mut::<EditorState>();
            state.sculpting = true;
            state.queue_mesh_chunks(&[coord]);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app
            .world()
            .resource::<EditorState>()
            .pending_meshes
            .is_empty()
        {
            app.update();
            assert!(
                std::time::Instant::now() < deadline,
                "stale mesh did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            app.world()
                .resource::<Assets<Mesh>>()
                .get(&handle)
                .unwrap()
                .count_vertices(),
            0,
            "outdated geometry was published before its replacement"
        );
    }

    // CSV serializes row-major and re-parses to the same numbers.
    #[test]
    fn heights_csv_roundtrips() {
        use crate::maps::parse_heights_csv;
        let grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 3,
            ny: 2,
            heights: vec![1.0, 2.5, 3.0, 4.25, 5.0, 6.75],
        };
        let rows = parse_heights_csv(&serialize_heights_csv(&grid)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 3);
        for (i, row) in rows.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                assert!((v - grid.heights[i * 3 + j]).abs() < 1e-3);
            }
        }
    }

    // map.xml serializes with the refs the loader expects.
    #[test]
    fn map_xml_carries_refs() {
        use crate::maps::parse_map_xml;
        let def = MapDef {
            chunks: UVec2::new(4, 9),
            ..MapDef::builtin("vale")
        };
        let text = serialize_map_xml(
            "vale",
            "Vale",
            &def,
            3,
            Some("heights.csv"),
            Some("objects.xml"),
        );
        let back = parse_map_xml(&text, "vale").unwrap();
        assert_eq!(back.chunks, UVec2::new(4, 9));
        assert_eq!(back.heightmap_file.as_deref(), Some("heights.csv"));
        assert_eq!(back.density_file, None);
        assert_eq!(back.version, 3);
    }

    #[test]
    fn editor_save_roundtrips_the_heightfield() {
        let root = std::env::temp_dir().join(format!(
            "mtt-editor-height-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut def = MapDef::builtin("blank");
        def.roads.push(crate::maps::Road {
            width: 6.0,
            points: vec![Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)],
        });
        def.chunks = UVec2::ONE;
        def.chunk_size = 2.0;
        def.resolution = 2;
        let mut grid = HeightGrid {
            origin: Vec2::splat(-1.0),
            cell: 1.0,
            nx: 3,
            ny: 3,
            heights: vec![0.0; 9],
        };
        grid.apply_brush(Vec2::ZERO, 1.0, 2.0, 1.0, BrushOp::Lower);
        save_as_new(
            &root,
            "carved",
            &def,
            &grid,
            &FlatHeightSource { height: 0.0 },
        )
        .unwrap();
        let (mut loaded_def, loaded_heights) = crate::maps::load_map(&root, "carved");
        assert_eq!(loaded_def.density_file, None);
        assert_eq!(loaded_def.roads_file.as_deref(), Some("roads.xml"));
        assert_eq!(loaded_def.roads, def.roads);
        assert!((loaded_heights.height(0.0, 0.0) - grid.sample(0.0, 0.0)).abs() < 1e-4);
        assert!(!root.join("carved").join("density.bin").exists());
        loaded_def.roads[0].points.push(Vec2::new(1.0, 1.0));
        overwrite_map(
            &root,
            &mut loaded_def,
            &grid,
            &FlatHeightSource { height: 0.0 },
        )
        .unwrap();
        let (reloaded, _) = crate::maps::load_map(&root, "carved");
        assert_eq!(reloaded.roads, loaded_def.roads);
        loaded_def.roads.clear();
        overwrite_map(
            &root,
            &mut loaded_def,
            &grid,
            &FlatHeightSource { height: 0.0 },
        )
        .unwrap();
        let (reloaded, _) = crate::maps::load_map(&root, "carved");
        assert!(reloaded.roads.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
