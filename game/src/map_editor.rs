//! In-game Map Editor (`map_editor`).
//!
//! Press `E` (or the top-bar `Editor` button) to pause driving and edit
//! road splines directly in the world: `Draw` clicks append control points
//! to the selected road, `Select` clicks grab a point and drag it around.
//! Camera pans with WASD/arrows and zooms with the wheel while editing.
//! Maps save to / load from `data/maps/*.xml` via [`crate::map_data`].
//!
//! The editor coexists with the driving world on purpose: the same spline
//! math ([`crate::roads::sample_spline`]) renders the preview gizmos, and
//! [`crate::roads::RoadsPlugin`] stamps `data/maps/default.xml` at startup
//! — so what you draw is what you drive as soon as you save as
//! `default.xml` and restart (hot reload comes later).

use crate::map_data::{MapData, MapRoad, default_map_path, list_map_files};
use crate::roads::{RoadSpline, sample_spline, splines_from_map, stamp_network, RoadTile, RoadTexture};
use crate::scene::RendererArgs;
use bevy::camera::Projection;
use bevy::input::mouse::MouseWheel;
use bevy::math::Isometry2d;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

// Marker component for live preview road tiles (distinct from final RoadTile)
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewRoadTile;

// Editor on/off. Driving ([`crate::drive`]), camera follow and Esc-quit
// ([`crate::scene`]) all yield while this is active.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditorMode {
    pub active: bool,
}

// Pointer behaviour while the editor is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorTool {
    // Click a control point to select it, drag to move it.
    #[default]
    Select,
    // Every click appends a control point to the selected road
    // (creating one when none is selected). Right-click drops the last.
    Draw,
}

// All editor working state. `map` starts as `data/maps/default.xml` when it
// exists so the editor opens on the same roads the game is stamping.
#[derive(Resource, Debug, Clone)]
pub struct EditorState {
    pub map: MapData,
    pub file_name: String,
    pub selected_road: Option<usize>,
    pub selected_point: Option<usize>,
    pub tool: EditorTool,
    pub status: String,
    // True between press and release of a point drag.
    pub dragging: bool,
    // Track last modification time for hot reload
    pub last_modified: Option<std::time::SystemTime>,
    // Track whether the map has unsaved changes
    pub unsaved_changes: bool,
}

impl Default for EditorState {
    fn default() -> Self {
        EditorState {
            map: MapData::new("untitled"),
            file_name: crate::map_data::DEFAULT_MAP_FILE.to_string(),
            selected_road: None,
            selected_point: None,
            tool: EditorTool::Select,
            status: String::new(),
            dragging: false,
            last_modified: None,
            unsaved_changes: false,
        }
    }
}

impl EditorState {
    // World-space grab radius from the camera zoom: a constant ~14 screen
    // px so points stay clickable zoomed out and don't eat the map zoomed
    // in. `ortho_scale` is the `OrthographicProjection::scale` (world units
    // per pixel at scale 1... in practice: world = pixels * scale).
    fn grab_radius(ortho_scale: f32) -> f32 {
        14.0 * ortho_scale.max(0.05)
    }
}

// Bevy plugin: owns [`EditorMode`] + [`EditorState`] and every editor
// system. Driving stays registered — it just early-outs while editing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MapEditorPlugin;

impl Plugin for MapEditorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorMode>()
            .init_resource::<EditorState>()
            .add_systems(Startup, setup_editor)
            .add_systems(
                Update,
                (
                    toggle_editor_system,
                    editor_tool_keys_system,
                    editor_camera_system,
                    editor_pointer_system,
                    editor_gizmo_system,
                ),
            )
            .add_systems(Update, live_road_preview_system)
            .add_systems(Update, hot_reload_system)
            .add_systems(EguiPrimaryContextPass, editor_ui_system);
    }
}

// Startup: honour `--editor` (open straight into the editor) and preload
// `data/maps/default.xml` when it exists (missing file = blank map, never
// an error — decor must not break the game, same rule as roads).
fn setup_editor(mut mode: ResMut<EditorMode>, mut state: ResMut<EditorState>, args: Res<RendererArgs>) {
    if args.editor {
        mode.active = true;
    }
    if let Some(path) = default_map_path() {
        if path.is_file() {
            // Store initial modification time for hot reload
            if let Ok(metadata) = std::fs::metadata(&path) {
                if let Ok(modified) = metadata.modified() {
                    state.last_modified = Some(modified);
                }
            }
            match MapData::load_from_file(&path) {
                Ok(map) => {
                    let n = map.roads.len();
                    let pts = map.point_count();
                    state.status = format!("Loaded {} ({} roads, {} points)", path.display(), n, pts);
                    state.map = map;
                    state.selected_road = None;
                    state.selected_point = None;
                    state.unsaved_changes = false;
                }
                Err(e) => {
                    state.status = format!("Could not load default map: {e}");
                    bevy::log::warn!("map editor: {e}");
                }
            }
        }
    }
}

// `E` flips the editor (unless an egui text field owns the keyboard —
// typing an 'e' in the filename box must not yank you out of the editor).
// Input state comes from [`EguiWantsInput`] (updated by bevy_egui before
// `Update`), not the raw context — which may not have run yet this frame.
fn toggle_editor_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<EditorMode>,
    wants: Option<Res<EguiWantsInput>>,
) {
    if !keys.just_pressed(KeyCode::KeyE) {
        return;
    }
    if wants.as_ref().is_some_and(|w| w.wants_keyboard_input()) {
        return;
    }
    mode.active = !mode.active;
}

// Editor camera: WASD/arrows pan, wheel zooms (about the screen center —
// cheap and predictable). Pan speed scales with zoom so one key-tap moves
// a similar screen distance at any zoom. Entering the editor frames the
// map centroid; leaving restores scale 1 so driving looks untouched.
fn editor_camera_system(
    time: Res<Time>,
    mode: Res<EditorMode>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<Camera>>,
    state: Res<EditorState>,
    mut was_active: Local<bool>,
) {
    let Ok((mut transform, mut projection)) = cameras.single_mut() else {
        return;
    };
    let Projection::Orthographic(proj) = projection.as_mut() else {
        return;
    };
    if !mode.active {
        // Leaving the editor (or never entered): put the zoom back for the
        // driving camera. Follow resumes on its own (see scene).
        if *was_active && (proj.scale - 1.0).abs() > 1e-6 {
            proj.scale = 1.0;
        }
        *was_active = false;
        return;
    }
    if !*was_active {
        // Freshly opened: frame the map (centroid of all points, or the
        // origin for a blank map) at a comfortable zoom.
        transform.translation.x = map_centroid(&state.map).x;
        transform.translation.y = map_centroid(&state.map).y;
        proj.scale = 1.0;
        *was_active = true;
    }
    let down = |c: KeyCode| keys.pressed(c);
    let x = (down(KeyCode::KeyD) || down(KeyCode::ArrowRight)) as i8
        - (down(KeyCode::KeyA) || down(KeyCode::ArrowLeft)) as i8;
    let y = (down(KeyCode::KeyW) || down(KeyCode::ArrowUp)) as i8
        - (down(KeyCode::KeyS) || down(KeyCode::ArrowDown)) as i8;
    if x != 0 || y != 0 {
        let speed = 700.0 * proj.scale;
        transform.translation.x += x as f32 * speed * time.delta_secs();
        transform.translation.y += y as f32 * speed * time.delta_secs();
    }
    let mut zoom = 0.0;
    for ev in wheel.read() {
        zoom += ev.y;
    }
    if zoom != 0.0 {
        proj.scale = (proj.scale * (1.0 - 0.12 * zoom).exp()).clamp(0.1, 8.0);
    }
}

// Average of every control point (origin when the map is empty).
fn map_centroid(map: &MapData) -> Vec2 {
    let mut sum = Vec2::ZERO;
    let mut n = 0;
    for road in &map.roads {
        for p in &road.points {
            sum += *p;
            n += 1;
        }
    }
    if n == 0 {
        Vec2::ZERO
    } else {
        sum / n as f32
    }
}

// Mouse interaction on the world canvas. Skipped while egui owns the
// pointer (clicking panel buttons must not stamp points underneath).
#[allow(clippy::too_many_arguments)]
fn editor_pointer_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, &Projection)>,
    wants: Option<Res<EguiWantsInput>>,
) {
    if !mode.active {
        state.dragging = false;
        return;
    }
    let over_ui = wants.as_ref().is_some_and(|w| {
        // Either hovering egui chrome or mid-drag on a widget (slider,
        // text field): world clicks stay out of both.
        w.wants_pointer_input() || w.is_pointer_over_area() || w.is_using_pointer()
    });
    let typing = wants
        .as_ref()
        .is_some_and(|w| w.wants_keyboard_input());
    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let Some((camera, cam_xform, projection)) = cameras.iter().next() else {
        return;
    };
    let Ok(world) = camera.viewport_to_world_2d(cam_xform, cursor) else {
        return;
    };
    let ortho_scale = match projection {
        Projection::Orthographic(p) => p.scale,
        _ => 1.0,
    };

    // `Delete` drops the selected point (never while naming a road).
    // Values are pulled out of the road borrow before touching the rest
    // of `state` (one `ResMut`, one mutable borrow at a time).
    if !typing && keys.just_pressed(KeyCode::Delete) {
        if let (Some(ri), Some(pi)) = (state.selected_road, state.selected_point) {
            let removed = state.map.roads.get_mut(ri).and_then(|road| {
                if pi < road.points.len() {
                    let name = road.name.clone();
                    road.points.remove(pi);
                    Some((name, road.points.len()))
                } else {
                    None
                }
            });
            if let Some((name, len)) = removed {
                state.selected_point = None;
                state.status = format!("Deleted point {pi} of '{name}' ({len} left)");
                state.unsaved_changes = true;
            }
        }
    }
    if over_ui {
        // Releasing over a panel still ends a drag (no stuck points).
        if !mouse.pressed(MouseButton::Left) {
            state.dragging = false;
        }
        return;
    }

    match state.tool {
        EditorTool::Select => {
            if mouse.just_pressed(MouseButton::Left) {
                match nearest_point(&state.map, world, EditorState::grab_radius(ortho_scale)) {
                    Some((ri, pi)) => {
                        state.selected_road = Some(ri);
                        state.selected_point = Some(pi);
                        state.dragging = true;
                    }
                    None => {
                        state.selected_point = None;
                        state.dragging = false;
                    }
                }
            } else if state.dragging && mouse.pressed(MouseButton::Left) {
                // Edition 2021 has no let-chains: nest instead.
                if let (Some(ri), Some(pi)) = (state.selected_road, state.selected_point) {
                    if let Some(road) = state.map.roads.get_mut(ri) {
                        if let Some(pt) = road.points.get_mut(pi) {
                            *pt = world;
                            state.unsaved_changes = true;
                        }
                    }
                }
            }
            if !mouse.pressed(MouseButton::Left) {
                state.dragging = false;
            }
        }
        EditorTool::Draw => {
            state.dragging = false;
            if mouse.just_pressed(MouseButton::Left) {
                let ri = match state.selected_road {
                    Some(i) if i < state.map.roads.len() => i,
                    _ => {
                        let i = state.map.roads.len();
                        state.map.roads.push(MapRoad::new(format!("road_{}", i + 1)));
                        state.selected_road = Some(i);
                        i
                    }
                };
                // Borrow ends before the status/selection writes below.
                let appended = state.map.roads.get_mut(ri).map(|road| {
                    road.points.push(world);
                    (road.name.clone(), road.points.len())
                });
                if let Some((name, len)) = appended {
                    state.selected_point = Some(len - 1);
                    state.status = format!("'{name}': {len} points");
                    state.unsaved_changes = true;
                }
            }
            // Right-click undoes the last point of the selected road.
            if mouse.just_pressed(MouseButton::Right) {
                if let Some(ri) = state.selected_road {
                    let undone = state.map.roads.get_mut(ri).and_then(|road| {
                        road.points
                            .pop()
                            .map(|_| (road.name.clone(), road.points.len()))
                    });
                    if let Some((name, len)) = undone {
                        state.selected_point = len.checked_sub(1);
                        state.status = format!("'{name}': {len} points");
                        state.unsaved_changes = true;
                    }
                }
            }
        }
    }
}

// Nearest control point within `radius` world units (screen-constant via
// the caller). Pure — unit-tested below.
fn nearest_point(map: &MapData, world: Vec2, radius: f32) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize, f32)> = None;
    for (ri, road) in map.roads.iter().enumerate() {
        for (pi, p) in road.points.iter().enumerate() {
            let d = p.distance(world);
            if d <= radius && best.map(|b| d < b.2).unwrap_or(true) {
                best = Some((ri, pi, d));
            }
        }
    }
    best.map(|(ri, pi, _)| (ri, pi))
}

// Preview rendering: every road's sampled spline as gizmo lines (selected
// road glows orange), control points as circles (selected point green).
// Only while editing — the driving view stays exactly as it was.
fn editor_gizmo_system(mode: Res<EditorMode>, state: Res<EditorState>, mut gizmos: Gizmos) {
    if !mode.active {
        return;
    }
    for (ri, road) in state.map.roads.iter().enumerate() {
        let selected = Some(ri) == state.selected_road;
        let line_color = if selected {
            Color::srgb_u8(255, 180, 50)
        } else {
            Color::srgb_u8(200, 190, 120)
        };
        if road.points.len() >= 2 {
            let spline = RoadSpline {
                points: road.points.clone(),
                closed: road.closed,
            };
            let line = sample_spline(&spline);
            for w in line.windows(2) {
                gizmos.line_2d(w[0], w[1], line_color);
            }
        }
        for (pi, p) in road.points.iter().enumerate() {
            let is_sel = selected && Some(pi) == state.selected_point;
            let (color, radius) = if is_sel {
                (Color::srgb_u8(120, 220, 130), 14.0)
            } else if selected {
                (Color::srgb_u8(255, 220, 150), 10.0)
            } else {
                (Color::srgb_u8(160, 150, 110), 8.0)
            };
            gizmos.circle_2d(Isometry2d::from_translation(*p), radius, color);
        }
    }
}

// Live road preview: stamp actual road tiles while editing so you can see
// the rendered road as you draw, not just the spline gizmos.
fn live_road_preview_system(
    mode: Res<EditorMode>,
    state: Res<EditorState>,
    road_texture: Option<Res<RoadTexture>>,
    mut commands: Commands,
    preview_tiles: Query<Entity, With<PreviewRoadTile>>,
) {
    // Clear preview tiles when editor is closed
    if !mode.active {
        for entity in preview_tiles.iter() {
            commands.entity(entity).despawn();
        }
        return;
    }

    // Get the road texture handle
    let handle = match road_texture {
        Some(rt) => rt.handle.clone(),
        None => return, // No texture loaded, can't preview
    };

    // Convert editor map to splines (only roads with 2+ points)
    let splines = splines_from_map(&state.map);
    if splines.is_empty() {
        // No renderable roads, clear any existing preview tiles
        for entity in preview_tiles.iter() {
            commands.entity(entity).despawn();
        }
        return;
    }

    // Clear old preview tiles every frame to keep preview in sync with editor state
    for entity in preview_tiles.iter() {
        commands.entity(entity).despawn();
    }

    // Stamp new preview tiles with the PreviewRoadTile marker
    for road in &splines {
        let line = sample_spline(road);
        for frame in crate::roads::tile_frames(&line, road.closed) {
            let (center, rotation) = crate::roads::sprite_placement(&frame);
            commands.spawn((
                PreviewRoadTile,
                Sprite {
                    image: handle.clone(),
                    custom_size: Some(crate::roads::TEXTURE_SIZE * crate::roads::ROAD_SCALE),
                    ..default()
                },
                Transform::from_xyz(center.x, center.y, crate::roads::ROAD_Z).with_rotation(rotation),
            ));
        }
    }
}

// Hot reload: watch for changes to the loaded map file and reload roads
// when the file is modified (e.g., saved from the editor or external editor).
fn hot_reload_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut commands: Commands,
    road_tiles: Query<Entity, With<RoadTile>>,
    preview_tiles: Query<Entity, With<PreviewRoadTile>>,
    road_texture: Option<Res<RoadTexture>>,
) {
    // Skip hot reload while editor is open (live preview handles that)
    if mode.active {
        return;
    }

    // Only check the default map file
    let Some(path) = default_map_path() else {
        return;
    };

    if !path.is_file() {
        return;
    }

    // Check file modification time
    let current_modified = match std::fs::metadata(&path)
        .and_then(|m| m.modified())
    {
        Ok(time) => time,
        Err(_) => return,
    };

    // Compare with last known modification time
    let should_reload = match state.last_modified {
        Some(last) => current_modified != last,
        None => true, // First time seeing the file
    };

    if !should_reload {
        return;
    }

    // Update modification time
    state.last_modified = Some(current_modified);

    // Reload the map
    match MapData::load_from_file(&path) {
        Ok(map) => {
            // Clear existing road tiles and preview tiles
            for entity in road_tiles.iter() {
                commands.entity(entity).despawn();
            }
            for entity in preview_tiles.iter() {
                commands.entity(entity).despawn();
            }

            // Stamp new roads if texture is available
            if let Some(rt) = road_texture.as_ref() {
                let splines = splines_from_map(&map);
                let tiles = stamp_network(&mut commands, &rt.handle, &splines);
                bevy::log::info!("Hot reload: restamped {} tiles from {}", tiles, path.display());
            }

            // Update editor state (in case user opens editor later)
            state.map = map;
            state.unsaved_changes = false;
        }
        Err(e) => {
            bevy::log::warn!("Hot reload failed: {e}");
        }
    }
}

// Left panel: tools, road list + per-road settings, selected-point nudging,
// save/load, and the controls cheat-sheet. Hidden unless editing (the
// overlay owns the always-visible `Editor` entry button).
fn editor_ui_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut contexts: EguiContexts,
) {
    if !mode.active {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    // Same root-Ui trick as the overlay: egui 0.36 panels hang off a
    // parent `Ui` (background layer), not the raw context — the 2D scene
    // shows through everywhere the panel doesn't cover.
    let mut root_ui = egui::Ui::new(
        ctx.clone(),
        "mtt_editor_root".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    egui::Panel::left("mtt_map_editor")
        .default_size(300.0)
        .show(&mut root_ui, |ui| {
            ui.heading("Map Editor");
            ui.small("Draw roads as splines — what you save as default.xml is what you drive next launch.");
            ui.separator();

            // --- tools ---
            ui.horizontal(|ui| {
                ui.label("Tool:");
                ui.selectable_value(&mut state.tool, EditorTool::Select, "Select/move (1)");
                ui.selectable_value(&mut state.tool, EditorTool::Draw, "Draw (2)");
            });
            ui.small(match state.tool {
                EditorTool::Select => "Click a point to grab it, drag to move. Del deletes it.",
                EditorTool::Draw => "Click the map to append points. Right-click undoes one.",
            });
            ui.separator();

            // --- roads ---
            ui.horizontal(|ui| {
                ui.heading(format!("Roads ({})", state.map.roads.len()));
                if ui.small_button("+ New road").clicked() {
                    let i = state.map.roads.len();
                    state.map.roads.push(MapRoad::new(format!("road_{}", i + 1)));
                    state.selected_road = Some(i);
                    state.selected_point = None;
                    state.unsaved_changes = true;
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("mtt_editor_roads")
                .max_height(220.0)
                .show(ui, |ui| {
                    // Deferred like the overlay menu: the loop borrows the
                    // roads, so selection/deletion applies afterwards.
                    // (`selected_id` is hoisted so the loop holds no second
                    // borrow of `state` while iterating.)
                    let selected_id = state.selected_road;
                    let mut pick: Option<usize> = None;
                    let mut delete_road: Option<usize> = None;
                    let mut changed = false;
                    for (ri, road) in state.map.roads.iter_mut().enumerate() {
                        let selected = selected_id == Some(ri);
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(selected, format!("{} ({} pts){}", road.name, road.points.len(), if road.closed { " ⟳" } else { "" }))
                                .clicked()
                            {
                                pick = Some(ri);
                            }
                            if ui.small_button("🗑").on_hover_text("Delete this road").clicked() {
                                delete_road = Some(ri);
                            }
                        });
                        if selected {
                            ui.horizontal(|ui| {
                                ui.label("name");
                                if ui.text_edit_singleline(&mut road.name).changed() {
                                    changed = true;
                                }
                            });
                            if ui.checkbox(&mut road.closed, "Closed loop ⟳").changed() {
                                changed = true;
                            }
                        }
                    }
                    if let Some(ri) = pick {
                        state.selected_road = Some(ri);
                        state.selected_point = None;
                    }
                    if let Some(ri) = delete_road {
                        state.map.roads.remove(ri);
                        state.selected_road = None;
                        state.selected_point = None;
                        state.status = format!("Deleted road {ri}");
                        state.unsaved_changes = true;
                    }
                    if changed {
                        state.unsaved_changes = true;
                    }
                });
            ui.separator();

            // --- unsaved changes indicator ---
            if state.unsaved_changes {
                ui.small(egui::RichText::new("⚠ Unsaved changes").color(egui::Color32::YELLOW));
            }

            // --- selected point: precise numeric nudge ---
            if let (Some(ri), Some(pi)) = (state.selected_road, state.selected_point) {
                let point_ok = state
                    .map
                    .roads
                    .get(ri)
                    .and_then(|r| r.points.get(pi))
                    .is_some();
                if point_ok {
                    ui.horizontal(|ui| {
                        ui.label(format!("Point {pi} of '{}'", state.map.roads[ri].name));
                        let pt = &mut state.map.roads[ri].points[pi];
                        let mut changed = false;
                        if ui.add(egui::DragValue::new(&mut pt.x).speed(5.0).prefix("x ")).changed() {
                            changed = true;
                        }
                        if ui.add(egui::DragValue::new(&mut pt.y).speed(5.0).prefix("y ")).changed() {
                            changed = true;
                        }
                        if ui.small_button("Delete (Del)").clicked() {
                            state.map.roads[ri].points.remove(pi);
                            state.selected_point = None;
                            state.unsaved_changes = true;
                        }
                        if changed {
                            state.unsaved_changes = true;
                        }
                    });
                    ui.separator();
                }
            }

            // --- save / load ---
            ui.heading("Map file");
            ui.horizontal(|ui| {
                ui.label("data/maps/");
                ui.text_edit_singleline(&mut state.file_name);
            });
            ui.horizontal(|ui| {
                if ui.button("💾 Save").clicked() {
                    state.status = save_map(&mut state);
                }
                if ui.button("📂 Load").clicked() {
                    load_map(&mut state);
                }
                if ui.small_button("Clear map").clicked() {
                    state.map = MapData::new(sanitized_stem(&state.file_name));
                    state.selected_road = None;
                    state.selected_point = None;
                    state.status = "Cleared (unsaved — Save to keep it).".to_string();
                }
            });
            // Existing maps, one click to load.
            let files = list_map_files();
            if !files.is_empty() {
                ui.small("Saved maps:");
                egui::ScrollArea::vertical().id_salt("mtt_editor_maps").max_height(90.0).show(ui, |ui| {
                    for f in files {
                        let label = f
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| f.display().to_string());
                        if ui.small_button(&label).clicked() {
                            state.file_name = label;
                            load_map(&mut state);
                        }
                    }
                });
            }
            if !state.status.is_empty() {
                ui.small(egui::RichText::new(&state.status).weak());
            }
            ui.separator();
            ui.small("WASD/arrows pan · wheel zoom · E closes editor · Esc quits editor first");
            ui.small(format!(
                "{} roads · {} points",
                state.map.roads.len(),
                state.map.point_count()
            ));
        });
}

// Number-key tool shortcuts (`1` select, `2` draw). Typing in a text
// field wins over shortcuts, same rule as the `E` toggle above.
fn editor_tool_keys_system(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    wants: Option<Res<EguiWantsInput>>,
) {
    if !mode.active {
        return;
    }
    if !keys.just_pressed(KeyCode::Digit1) && !keys.just_pressed(KeyCode::Digit2) {
        return;
    }
    if wants.as_ref().is_some_and(|w| w.wants_keyboard_input()) {
        return;
    }
    if keys.just_pressed(KeyCode::Digit1) {
        state.tool = EditorTool::Select;
    } else {
        state.tool = EditorTool::Draw;
    }
}

// Save the working map under `data/maps/<file_name>` (sanitized to a bare
// file name so the editor can never write outside the maps dir).
fn save_map(state: &mut EditorState) -> String {
    let Some(dir) = crate::map_data::discover_maps_dir() else {
        return "No data/maps/ dir found — is the checkout intact?".to_string();
    };
    // Keep the map's display name in sync with the file being written.
    let mut map = state.map.clone();
    map.name = sanitized_stem(&state.file_name).to_string();
    let path = dir.join(sanitized_file_name(&state.file_name));
    match map.save_to_file(&path) {
        Ok(()) => {
            // Update modification time for hot reload
            if let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                state.last_modified = Some(modified);
            }
            state.unsaved_changes = false;
            format!(
                "Saved {} ({} roads, {} points). Changes will be hot-reloaded when you close the editor.",
                path.display(),
                map.roads.len(),
                map.point_count()
            )
        }
        Err(e) => format!("Save failed: {e}"),
    }
}

// Load `data/maps/<file_name>` into the working map (missing/corrupt file
// = status message, never a wiped workspace — the current map is kept).
fn load_map(state: &mut EditorState) {
    let Some(dir) = crate::map_data::discover_maps_dir() else {
        state.status = "No data/maps/ dir found.".to_string();
        return;
    };
    let path = dir.join(sanitized_file_name(&state.file_name));
    match MapData::load_from_file(&path) {
        Ok(map) => {
            state.status = format!(
                "Loaded {} ({} roads, {} points)",
                path.display(),
                map.roads.len(),
                map.point_count()
            );
            state.map = map;
            state.selected_road = None;
            state.selected_point = None;
        }
        Err(e) => {
            state.status = format!("Load failed: {e}");
        }
    }
}

// Bare file name only (letters, digits, `_`, `-`, one `.xml` suffix) — the
// editor must never escape `data/maps/` no matter what is typed.
fn sanitized_file_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim();
    let base = base.strip_suffix(".xml").unwrap_or(base);
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let stem = if clean.is_empty() { "map".to_string() } else { clean };
    format!("{stem}.xml")
}

// Stem twin of [`sanitized_file_name`] for the `<map name="...">` attr.
fn sanitized_stem(raw: &str) -> String {
    sanitized_file_name(raw)
        .strip_suffix(".xml")
        .unwrap_or("map")
        .to_string()
}

// Resolve a maps-dir-joined path for tests (str version of the sanitizer).
#[cfg(test)]
pub(crate) fn sanitize_for_test(raw: &str) -> String {
    sanitized_file_name(raw)
}

#[cfg(test)]
mod map_editor_tests {
    use super::*;

    fn two_road_map() -> MapData {
        MapData {
            name: "m".to_string(),
            roads: vec![
                MapRoad {
                    name: "a".to_string(),
                    closed: false,
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)],
                },
                MapRoad {
                    name: "b".to_string(),
                    closed: true,
                    points: vec![Vec2::new(500.0, 500.0)],
                },
            ],
        }
    }

    #[test]
    fn nearest_point_picks_within_radius() {
        let map = two_road_map();
        assert_eq!(nearest_point(&map, Vec2::new(3.0, 4.0), 10.0), Some((0, 0)));
        assert_eq!(nearest_point(&map, Vec2::new(500.0, 505.0), 10.0), Some((1, 0)));
        // Too far away grabs nothing.
        assert_eq!(nearest_point(&map, Vec2::new(300.0, 300.0), 10.0), None);
    }

    #[test]
    fn grab_radius_tracks_zoom() {
        assert!((EditorState::grab_radius(1.0) - 14.0).abs() < 1e-6);
        assert!((EditorState::grab_radius(0.5) - 7.0).abs() < 1e-6);
        // Degenerate zoom never yields a zero (unclickable) radius.
        assert!(EditorState::grab_radius(0.0) > 0.0);
    }

    #[test]
    fn centroid_averages_all_points() {
        assert_eq!(map_centroid(&two_road_map()), Vec2::new(200.0, 500.0 / 3.0));
        assert_eq!(map_centroid(&MapData::new("blank")), Vec2::ZERO);
    }

    #[test]
    fn file_names_cannot_escape_maps_dir() {
        assert_eq!(sanitize_for_test("../../secret"), "secret.xml");
        assert_eq!(sanitize_for_test("C:\\evil\\x.xml"), "x.xml");
        assert_eq!(sanitize_for_test("my town!"), "mytown.xml");
        assert_eq!(sanitize_for_test(""), "map.xml");
        assert_eq!(sanitize_for_test("ring.xml"), "ring.xml");
    }
}
