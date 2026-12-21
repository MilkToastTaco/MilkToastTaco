//! In-game Map Editor (`map_editor`).
//!
//! Press `P` (or the top-bar `Editor` button) to pause driving and edit
//! the world directly: `Draw` clicks append road control points to the
//! selected road, `Select` clicks grab a point (or a placed prop) and drag
//! it around — dragging a road END onto another road's line welds the two
//! roads into a real intersection (saved as a [`RoadLink`], which future
//! AI traffic routes over, see [`crate::road_network`]) — `Paint` stamps
//! terrain dabs from the palette with a live brush, `Props` stamps decor
//! sprites, and `Delivery locations` places pickup/dropoff markers for
//! generated jobs. Camera pans with WASD/arrows (or middle/right-drag) and
//! zooms with the wheel about the cursor while editing (in Paint the wheel
//! sizes the brush instead — hold Ctrl to zoom there); Ctrl + `+`/`-`
//! zooms from the keyboard anywhere.
//! Maps save to / load from `data/maps/*.xml` via [`crate::map_data`].
//!
//! The editor coexists with the driving world on purpose: the same spline
//! math ([`crate::roads::sample_spline`]) renders the preview gizmos, and a
//! live preview stamps real road tiles + terrain dabs + props from the
//! working map as you draw. Opening the editor hides the driving layers (so
//! deleted things can't ghost underneath the preview); closing restamps them
//! from `default.xml`. While driving with the editor closed, `default.xml`
//! is hot-reloaded when it changes on disk — no restart needed anywhere.

use crate::delivery_system::{DeliveryLocation, DeliveryLocationKind};
use crate::map_data::{
    default_map_path, list_map_files, shift_links_after_road_removed, shift_point_links, MapData,
    MapProp, MapRoad, RoadKind, RoadLink, TerrainDab, TerrainDef, MAX_DELIVERY_LOCATIONS,
    MAX_PROPS,
};
use crate::props::{
    active_prop_id, stamp_props, PreviewPropTile, PropCatalog, PropLayer, PropTextures, PropTile,
    DEFAULT_PROP_KIND,
};
use crate::roads::{
    sample_spline, splines_from_map, stamp_network, RoadSpline, RoadTextures, RoadTile,
};
use crate::scene::RendererArgs;
use crate::terrain::{
    stamp_dabs, PreviewTerrainTile, TerrainLayer, TerrainRenderCache, TerrainTile,
};
use bevy::camera::Projection;
use bevy::input::mouse::MouseWheel;
use bevy::math::Isometry2d;
use bevy::prelude::*;
use bevy::sprite_render::ColorMaterial;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

// Marker component for live preview road tiles (distinct from final RoadTile)
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewRoadTile;

// Editor on/off. Driving ([`crate::drive`]), camera follow and Escape handling
// ([`crate::scene`]) all yield while this is active.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditorMode {
    pub active: bool,
}

// Pointer behaviour while the editor is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorTool {
    // Click a control point (or a placed prop) to select it, drag to move
    // it. Del deletes the selection.
    #[default]
    Select,
    // Every click appends a control point to the selected road
    // (creating one when none is selected). Right-click drops the last.
    Draw,
    // Drag paints terrain dabs from the active palette entry with a round
    // brush. Wheel sizes the brush (Ctrl+wheel still zooms).
    Paint,
    // Every click stamps a prop of the active kind. Select it again with
    // the Select tool to move / nudge / delete it.
    Props,
    // Every click places a mission pickup/dropoff location. Select it again
    // with the Select tool to move, rename, change kind, or delete it.
    DeliveryLocations,
}

// Brush size limits, px radius (slider + wheel clamp).
pub const MIN_BRUSH_RADIUS: f32 = 8.0;
pub const MAX_BRUSH_RADIUS: f32 = 600.0;
pub const DEFAULT_BRUSH_RADIUS: f32 = 80.0;

// Road-end connection snapping: while dragging a road end, it snaps onto
// another road's line when released within this many grab radii (14 px ×
// 3 ≈ 42 screen px — a deliberate connect, not an accidental nudge).
pub const ENDPOINT_SNAP_FACTOR: f32 = 3.0;
// Junctions welded to a road follow it until they're pulled beyond this
// far from its (moved) line; beyond the leash the link stops following
// (and [`crate::road_network`] ignores drifted links). Repeated small
// tweaks stay welded, because each drag release re-welds within the leash.
pub const LINK_LEASH: f32 = 200.0;

// Which part of the working map a change belongs to. The preview
// re-stamps per layer, so a change only costs what it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapLayer {
    Roads,
    Terrain,
    Props,
    Locations,
}

// All editor working state. `map` starts as `data/maps/default.xml` when it
// exists so the editor opens on the same roads the game is stamping.
#[derive(Resource, Debug, Clone)]
pub struct EditorState {
    pub map: MapData,
    pub file_name: String,
    pub selected_road: Option<usize>,
    pub selected_point: Option<usize>,
    // Selected prop index into `map.props` (mutually exclusive with
    // `selected_point` — one drag moves one thing).
    pub selected_prop: Option<usize>,
    pub selected_delivery_location: Option<usize>,
    pub tool: EditorTool,
    pub status: String,
    // True between press and release of a point drag.
    pub dragging: bool,
    // Track last modification time for hot reload
    pub last_modified: Option<std::time::SystemTime>,
    // Track whether the map has unsaved changes
    pub unsaved_changes: bool,
    // Bumped on every working-map mutation. The live preview restamps only
    // when this changes (not every frame), so big maps don't churn hundreds
    // of sprite spawns per second.
    pub generation: u64,
    // Per-layer revisions. The working map has four independent layers
    // (roads, terrain paint, props, delivery locations) and each one only
    // re-stamps its own preview: dragging a prop must NOT re-stamp the
    // thousands of road tiles (that was the editor lag), and the systems
    // that mirror the map (the delivery markers, the surface map) watch
    // their own layer instead of every change.
    pub roads_revision: u64,
    pub terrain_revision: u64,
    pub props_revision: u64,
    pub locations_revision: u64,
    // The road whose preview is stale (None = every road). A road-point
    // drag sets it, so only THAT road's tiles re-stamp.
    pub dirty_road: Option<usize>,
    // Undo stack: snapshots of `map` taken before each structural change
    // (append/delete/drag-start/new-road/clear/load). Capped to keep memory
    // flat; Ctrl+Z pops one.
    pub history: Vec<MapData>,
    // World-space cursor (updated by the pointer system when the pointer is
    // over the canvas, `None` when it is over egui chrome). Drives the
    // draw-tool ghost preview in [`editor_gizmo_system`].
    pub cursor_world: Option<Vec2>,
    // While dragging a road END point: the road the end would snap onto
    // (index into `map.roads`) + the exact world position on that road's
    // sampled line. Updated every drag frame by the pointer system, drawn
    // as a cyan marker, and APPLIED on release ([`finish_point_drag`]):
    // landing an end on another road connects them, releasing into open
    // air disconnects it.
    pub snap_target: Option<(usize, Vec2)>,
    // World position the grabbed road point sat at when the drag began.
    // A bare click (press + release, the point never moved) connects and
    // disconnects NOTHING — only a real drag gesture does.
    pub drag_origin: Option<Vec2>,
    // Two-step confirm for the destructive `Clear map` button: first click
    // arms it, second click clears.
    pub clear_armed: bool,
    // Paint-tool brush radius, px (wheel or slider; clamped).
    pub brush_radius: f32,
    // Paint-tool palette selection: index into `map.terrains` (falls back
    // to entry 0 when out of range, `None` resolves when empty).
    pub active_terrain: Option<usize>,
    // Props-tool registry selection: id into the live [`PropCatalog`]
    // (from `data/props.xml`; falls back to the default tree when unknown).
    pub active_prop: String,
    pub active_delivery_kind: DeliveryLocationKind,
}

impl Default for EditorState {
    fn default() -> Self {
        EditorState {
            map: MapData::new("untitled"),
            file_name: crate::map_data::DEFAULT_MAP_FILE.to_string(),
            selected_road: None,
            selected_point: None,
            selected_prop: None,
            selected_delivery_location: None,
            tool: EditorTool::Select,
            status: String::new(),
            dragging: false,
            last_modified: None,
            unsaved_changes: false,
            generation: 0,
            roads_revision: 0,
            terrain_revision: 0,
            props_revision: 0,
            locations_revision: 0,
            dirty_road: None,
            history: Vec::new(),
            cursor_world: None,
            snap_target: None,
            drag_origin: None,
            clear_armed: false,
            brush_radius: DEFAULT_BRUSH_RADIUS,
            active_terrain: None,
            active_prop: DEFAULT_PROP_KIND.to_string(),
            active_delivery_kind: DeliveryLocationKind::Pickup,
        }
    }
}

impl EditorState {
    // Hard cap for the undo stack (whole-map clones; 50 hand-drawn maps is
    // still small next to one road texture).
    const HISTORY_CAP: usize = 50;

    // Snapshot `map` for a later Ctrl+Z. Call BEFORE mutating, once per
    // gesture (drag-start, not every drag frame).
    fn begin_change(&mut self) {
        self.history.push(self.map.clone());
        if self.history.len() > Self::HISTORY_CAP {
            let drop = self.history.len() - Self::HISTORY_CAP;
            self.history.drain(..drop);
        }
        self.clear_armed = false;
    }

    // Mark the map mutated (preview refresh + unsaved flag). Call AFTER
    // mutating, including per-frame drag moves (which skip `begin_change`).
    fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.unsaved_changes = true;
        self.clear_armed = false;
    }

    // The map changed in ONE layer. The preview re-stamps only that layer
    // (and the systems mirroring the map only watch their own layer), so
    // moving a prop never re-stamps the road tiles.
    fn touch_layer(&mut self, layer: MapLayer) {
        match layer {
            MapLayer::Roads => self.roads_revision = self.roads_revision.wrapping_add(1),
            MapLayer::Terrain => self.terrain_revision = self.terrain_revision.wrapping_add(1),
            MapLayer::Props => self.props_revision = self.props_revision.wrapping_add(1),
            MapLayer::Locations => {
                self.locations_revision = self.locations_revision.wrapping_add(1)
            }
        }
        self.touch();
    }

    // The roads changed: only the named road's preview is stale (None =
    // every road, for a structural change like adding a road).
    fn touch_road(&mut self, road: Option<usize>) {
        self.dirty_road = road;
        self.touch_layer(MapLayer::Roads);
    }

    // The WHOLE map changed (loaded, cleared, hot-reloaded from disk):
    // every layer re-stamps.
    fn touch_all(&mut self) {
        self.roads_revision = self.roads_revision.wrapping_add(1);
        self.terrain_revision = self.terrain_revision.wrapping_add(1);
        self.props_revision = self.props_revision.wrapping_add(1);
        self.locations_revision = self.locations_revision.wrapping_add(1);
        self.dirty_road = None;
        self.touch();
    }

    // Pop one undo snapshot. Returns false when the stack is empty.
    fn undo(&mut self) -> bool {
        let Some(prev) = self.history.pop() else {
            return false;
        };
        self.map = prev;
        // A half-finished gesture never survives the restore.
        self.snap_target = None;
        self.drag_origin = None;
        // Selections may dangle after a restore — clamp them.
        if let Some(ri) = self.selected_road {
            if ri >= self.map.roads.len() {
                self.selected_road = None;
                self.selected_point = None;
            } else if let Some(pi) = self.selected_point {
                if pi >= self.map.roads[ri].points.len() {
                    self.selected_point = None;
                }
            }
        }
        if self
            .selected_prop
            .is_some_and(|i| i >= self.map.props.len())
        {
            self.selected_prop = None;
        }
        if self
            .selected_delivery_location
            .is_some_and(|i| i >= self.map.delivery_locations.len())
        {
            self.selected_delivery_location = None;
        }
        // An undo swaps the WHOLE map, so every layer's preview is stale —
        // bump them all (the preview only re-stamps a layer whose
        // revision moved).
        self.touch_all();
        true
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
                    editor_transition_system,
                    editor_gizmo_system,
                ),
            )
            .add_systems(Update, hot_reload_system)
            // Pointer + UI live in the egui pass, chained so world clicks are
            // tested against the SAME frame's panel layout: clicking Save
            // (or any panel button) with the Draw tool armed must never stamp
            // a point behind the UI. Running the pointer in `Update` (before
            // egui lays out) left a one-frame gap where `over_ui` was stale.
            .add_systems(
                EguiPrimaryContextPass,
                (
                    editor_ui_system,
                    editor_pointer_system,
                    live_road_preview_system,
                )
                    .chain(),
            );
    }
}

// Startup: honour `--editor` (open straight into the editor) and preload
// `data/maps/default.xml` when it exists (missing file = blank map, never
// an error — decor must not break the game, same rule as roads).
fn setup_editor(
    mut mode: ResMut<EditorMode>,
    mut state: ResMut<EditorState>,
    args: Res<RendererArgs>,
) {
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
                    let dabs = map.dab_count();
                    let props = map.prop_count();
                    state.status = format!(
                        "Loaded {} ({n} roads, {pts} points, {dabs} dabs, {props} props)",
                        path.display()
                    );
                    state.map = map;
                    state.selected_road = None;
                    state.selected_point = None;
                    state.selected_prop = None;
                    state.selected_delivery_location = None;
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

// `P` flips the editor (unless an egui text field owns the keyboard —
// typing a 'p' in the filename box must not yank you out of the editor).
// (`E` used to do this; it now hops in/out of the vehicle — see
// `avatar`.) Input state comes from [`EguiWantsInput`] (updated by
// bevy_egui before `Update`), not the raw context — which may not have
// run yet this frame.
fn toggle_editor_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<EditorMode>,
    mut contexts: EguiContexts,
) {
    if !keys.just_pressed(KeyCode::KeyP) {
        return;
    }
    if crate::input::typing_in_text_field(&mut contexts) {
        return;
    }
    mode.active = !mode.active;
}

// Editor camera: WASD/arrows pan, wheel zooms about the cursor (so the
// world point under the mouse stays put), middle-drag or right-drag (in
// Select) pans for mouse-first users. Pan speed scales with zoom so one
// key-tap moves a similar screen distance at any zoom. Entering the editor
// frames the map centroid; leaving restores scale 1 so driving looks
// untouched. Keyboard pan yields while typing in a text field, and the
// wheel yields while the pointer is over egui chrome (so scrolling the
// road list never zooms the world behind it).
#[allow(clippy::too_many_arguments)]
fn editor_camera_system(
    time: Res<Time>,
    mode: Res<EditorMode>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<(&Camera, &GlobalTransform, &mut Transform, &mut Projection), With<Camera>>,
    state: Res<EditorState>,
    players: Query<(
        &crate::players::Player,
        &crate::drive::DriveState,
        &crate::walk::WalkState,
        &crate::avatar::AvatarMode,
    )>,
    wants: Option<Res<EguiWantsInput>>,
    mut contexts: EguiContexts,
    mut was_active: Local<bool>,
) {
    let Ok((_camera, _cam_xform, mut transform, mut projection)) = cameras.single_mut() else {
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
        // Freshly opened: start the editor where the players actually are
        // (the couch's shared centre), not at the map's geometric centroid —
        // opening across the map from where you're standing meant every
        // edit began with a long pan. Falls back to the centroid when
        // nobody is spawned (headless / pre-spawn frames).
        let positions: Vec<Vec2> = players
            .iter()
            .map(|(_, drive, walk, avatar)| {
                if avatar.on_foot() {
                    walk.pos
                } else {
                    drive.pos
                }
            })
            .collect();
        let focus = editor_focus(&positions, &state.map);
        transform.translation.x = focus.x;
        transform.translation.y = focus.y;
        proj.scale = 1.0;
        *was_active = true;
    }
    let down = |c: KeyCode| keys.pressed(c);
    let x = (down(KeyCode::KeyD) || down(KeyCode::ArrowRight)) as i8
        - (down(KeyCode::KeyA) || down(KeyCode::ArrowLeft)) as i8;
    let y = (down(KeyCode::KeyW) || down(KeyCode::ArrowUp)) as i8
        - (down(KeyCode::KeyS) || down(KeyCode::ArrowDown)) as i8;
    // Typing a road name with 'a'/'d' in it must not pan the world.
    // (Text-field focus only — a just-clicked button keeps egui focus and
    // must not freeze panning.)
    let typing = crate::input::typing_in_text_field(&mut contexts);
    if (x != 0 || y != 0) && !typing {
        let speed = 700.0 * proj.scale;
        transform.translation.x += x as f32 * speed * time.delta_secs();
        transform.translation.y += y as f32 * speed * time.delta_secs();
    }
    // Wheel over egui chrome belongs to egui (road-list scrolling) — never
    // the world zoom behind the panel. In Paint the wheel sizes the brush
    // instead (the pointer system owns it) — hold Ctrl to zoom there.
    let over_ui = wants
        .as_ref()
        .is_some_and(|w| w.wants_pointer_input() || w.is_pointer_over_area());
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let brush_mode = state.tool == EditorTool::Paint && !ctrl;
    let mut zoom = 0.0;
    for ev in wheel.read() {
        zoom += ev.y;
    }
    // Keyboard zoom: Ctrl + `+`/`=` zooms in, Ctrl + `-` zooms out
    // (numpad `+`/`-` included). Smooth while held, about the screen center
    // — keys have no cursor to anchor to, so the wheel keeps the fancier
    // zoom-about-cursor above. Typing in a text field wins (same rule as
    // panning above).
    if !typing && ctrl {
        let zoom_in = down(KeyCode::Equal) || down(KeyCode::NumpadAdd);
        let zoom_out = down(KeyCode::Minus) || down(KeyCode::NumpadSubtract);
        if zoom_in != zoom_out {
            proj.scale = keyboard_zoom_step(proj.scale, zoom_in, time.delta_secs());
        }
    }
    if zoom != 0.0 && !over_ui && !brush_mode {
        let old_scale = proj.scale;
        let new_scale = wheel_zoom_step(old_scale, zoom);
        // Zoom about the cursor: keep the world point under the mouse
        // fixed, so drawing stays where you point while zooming in.
        //
        // The ortho camera maps one world unit to one pixel at scale 1
        // (Bevy's WindowSize scaling mode), so the world point under the
        // cursor is `camera + offset / scale`. It is computed by hand
        // because `Camera::viewport_to_world_2d` uses the camera's
        // CACHED matrix (rebuilt once a frame), which would make both
        // reads identical and the anchor a no-op.
        if let Ok(window) = windows.single() {
            if let Some(cursor) = window.cursor_position() {
                let size = Vec2::new(window.width(), window.height());
                let center = size * 0.5;
                // Screen Y runs down, world Y runs up.
                let offset = Vec2::new(cursor.x - center.x, center.y - cursor.y);
                let cam = transform.translation.truncate();
                let before = cam + offset / old_scale;
                let after = cam + offset / new_scale;
                let delta = before - after;
                transform.translation.x += delta.x;
                transform.translation.y += delta.y;
            }
        }
        proj.scale = new_scale;
    }
}

// Keyboard zoom step for Ctrl + `+`/`-`: smooth exponential zoom about the
// screen center (keys have no pointer to anchor to, unlike the wheel).
// `zoom_in` picks the direction; `dt` scales it so holding the keys glides
// instead of jumping. Clamped to the same 0.1..8.0 range as wheel zoom.
// Pure — unit-tested below.
fn keyboard_zoom_step(scale: f32, zoom_in: bool, dt: f32) -> f32 {
    if dt <= 0.0 {
        return scale.clamp(0.1, 8.0);
    }
    let rate = 1.5 * dt;
    let next = if zoom_in {
        scale * (-rate).exp()
    } else {
        scale * rate.exp()
    };
    next.clamp(0.1, 8.0)
}

// Wheel zoom step: `exp(-STEP * wheel)` per notch, clamped to 0.1..8.0.
//
// The exponent is the WHOLE factor. Writing it as
// `(1.0 - 0.12 * wheel).exp()` gives exp(1.12) = 3.06x for a SINGLE
// notch, which slammed the zoom to the 8.0 maximum on the first scroll
// and made zooming back in impossible (every zoom-in clamped at the top
// too). Pure — unit-tested below.
pub fn wheel_zoom_step(scale: f32, wheel: f32) -> f32 {
    const ZOOM_STEP: f32 = 0.12;
    if !wheel.is_finite() || !scale.is_finite() {
        return scale;
    }
    (scale * (-ZOOM_STEP * wheel).exp()).clamp(0.1, 8.0)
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

// Where the editor camera should look the moment it opens: the couch's
// shared centre (where the players are standing) with the map centroid as
// the fallback for a world with nobody in it yet. Pure — unit-tested.
fn editor_focus(players: &[Vec2], map: &MapData) -> Vec2 {
    if players.is_empty() {
        map_centroid(map)
    } else {
        crate::players::shared_center(players)
    }
}

// Mouse interaction on the world canvas. Runs in `EguiPrimaryContextPass`
// AFTER [`editor_ui_system`] (see the plugin chain) and tests the pointer
// against the SAME frame's egui layout via the live context — clicking
// panel buttons with the Draw tool armed must never stamp points behind
// the UI. (The old `Update`-schedule version read the previous frame's
// `EguiWantsInput`, leaving a one-frame gap exactly where button clicks
// land.)
#[allow(clippy::too_many_arguments)]
fn editor_pointer_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, &Projection)>,
    mut camera_moves: Query<&mut Transform, With<Camera>>,
    mut contexts: EguiContexts,
    catalog: Option<Res<PropCatalog>>,
    mut pan_anchor: Local<Option<Vec2>>,
    mut paint_last: Local<Option<Vec2>>,
) {
    if !mode.active {
        state.dragging = false;
        state.cursor_world = None;
        state.snap_target = None;
        state.drag_origin = None;
        *paint_last = None;
        return;
    }
    // Same-frame egui truth (headless = no context = canvas owns input).
    // NOTE: egui 0.36 method names carry the `egui_` prefix on `Context`.
    // `typing` is text-field focus only: a just-clicked button keeps egui
    // focus and must not eat Ctrl+Z/S or Delete.
    let (over_ui, typing) = match contexts.ctx_mut() {
        Ok(ctx) => {
            let over = ctx.is_pointer_over_egui()
                || ctx.egui_is_using_pointer()
                || ctx.egui_wants_pointer_input();
            (over, ctx.text_edit_focused())
        }
        Err(_) => (false, false),
    };
    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor) = window.cursor_position() else {
        state.cursor_world = None;
        return;
    };
    let Some((camera, cam_xform, projection)) = cameras.iter().next() else {
        return;
    };
    let Ok(world) = camera.viewport_to_world_2d(cam_xform, cursor) else {
        state.cursor_world = None;
        return;
    };
    let ortho_scale = match projection {
        Projection::Orthographic(p) => p.scale,
        _ => 1.0,
    };

    // --- global shortcuts (need the typing guard from the live context) ---
    if !typing {
        let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
        if ctrl && keys.just_pressed(KeyCode::KeyZ) {
            if state.undo() {
                state.status = format!(
                    "Undone ({} roads, {} points, {} dabs, {} props)",
                    state.map.roads.len(),
                    state.map.point_count(),
                    state.map.dab_count(),
                    state.map.prop_count(),
                );
            } else {
                state.status = "Nothing to undo.".to_string();
            }
            return;
        }
        if ctrl && keys.just_pressed(KeyCode::KeyS) {
            state.status = save_map(&mut state);
            return;
        }
    }

    // `Delete`/`Backspace` drops the selection: the selected prop first
    // (props and points are mutually exclusive), else the selected road
    // point. Never while naming.
    if !typing && (keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::Backspace)) {
        if let Some(pi) = state.selected_prop {
            state.begin_change();
            if pi < state.map.props.len() {
                let kind = state.map.props[pi].kind.clone();
                state.map.props.remove(pi);
                state.status = format!("Deleted prop '{kind}' ({})", state.map.props.len());
                state.touch_layer(MapLayer::Props);
            } else {
                // Nothing removed — drop the spare snapshot again.
                state.history.pop();
            }
            state.selected_prop = None;
            state.selected_delivery_location = None;
        } else if let Some(li) = state.selected_delivery_location {
            state.begin_change();
            if li < state.map.delivery_locations.len() {
                let name = state.map.delivery_locations[li].name.clone();
                state.map.delivery_locations.remove(li);
                state.status = format!("Deleted delivery location '{name}'");
                state.touch_layer(MapLayer::Locations);
            } else {
                state.history.pop();
            }
            state.selected_delivery_location = None;
        } else if let (Some(ri), Some(pt)) = (state.selected_road, state.selected_point) {
            state.begin_change();
            let removed = state.map.roads.get_mut(ri).and_then(|road| {
                if pt < road.points.len() {
                    let name = road.name.clone();
                    road.points.remove(pt);
                    Some((name, road.points.len()))
                } else {
                    None
                }
            });
            if let Some((name, len)) = removed {
                state.selected_point = None;
                state.status = format!("Deleted point {pt} of '{name}' ({len} left)");
                // Point indexes shifted: renumber any connections that
                // pointed past the deleted one, and keep foreign junctions
                // on this road welded to its changed line.
                if let Some(road) = state.map.roads.get_mut(ri) {
                    shift_point_links(road, pt);
                }
                resnap_after_edit(&mut state, ri);
                state.touch_road(None);
            } else {
                // Nothing removed — drop the spare snapshot again.
                state.history.pop();
            }
        }
    }

    // Track the canvas cursor for the tool ghost previews. Over UI the
    // stored value freezes (gizmos hide behind the panel anyway).
    if !over_ui {
        state.cursor_world = Some(world);
    }

    // --- Paint brush sizing: wheel in Paint mode (Ctrl+wheel still zooms
    // via the camera system, which yields the wheel here in that case).
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    if state.tool == EditorTool::Paint && !ctrl {
        let mut wheel_delta = 0.0;
        for ev in wheel.read() {
            wheel_delta += ev.y;
        }
        if wheel_delta != 0.0 && !over_ui {
            state.brush_radius =
                clamp_brush_radius(state.brush_radius * (1.0 + 0.12 * wheel_delta));
        }
    } else {
        // Not our wheel to own — drain nothing; the camera reads its own
        // cursor over the same broadcast events.
        wheel.clear();
    }

    // --- camera pan by mouse drag: middle button always, right button
    // everywhere except Draw (right there undoes the last point). Screen
    // deltas scale back to world units so the ground sticks to the cursor.
    let pan_button = mouse.pressed(MouseButton::Middle)
        || (state.tool != EditorTool::Draw && mouse.pressed(MouseButton::Right));
    if pan_button && !over_ui {
        if let Some(prev) = *pan_anchor {
            let dx = (cursor.x - prev.x) * ortho_scale;
            // Screen Y runs down, world Y runs up.
            let dy = (cursor.y - prev.y) * ortho_scale;
            if let Ok(mut t) = camera_moves.single_mut() {
                t.translation.x -= dx;
                t.translation.y += dy;
            }
        }
        *pan_anchor = Some(cursor);
        // While panning, world clicks stay out (no accidental selects).
        return;
    }
    *pan_anchor = None;

    if over_ui {
        // Releasing over a panel still ends a drag (no stuck points) —
        // and applies any pending road-end snap first, so finishing a
        // connection gesture over the panel behaves like finishing it on
        // the canvas. Presses that START over chrome never reach the match
        // below, so a Save click with Draw armed stamps nothing behind
        // the button.
        if !mouse.pressed(MouseButton::Left) {
            if let Some(message) = finish_point_drag(&mut state) {
                state.status = message;
            }
            state.dragging = false;
            state.snap_target = None;
            state.drag_origin = None;
        }
        return;
    }

    match state.tool {
        EditorTool::Select => {
            if mouse.just_pressed(MouseButton::Left) {
                // Points and props share the click: nearest wins (props get
                // a fatter grab radius — a 150 px tree shouldn't need
                // pixel-hunting).
                let grab = EditorState::grab_radius(ortho_scale);
                let point = nearest_point(&state.map, world, grab);
                let prop = nearest_prop(&state.map, world, grab * 3.0);
                let point_d = point
                    .and_then(|(ri, pi)| {
                        state
                            .map
                            .roads
                            .get(ri)
                            .and_then(|r| r.points.get(pi))
                            .map(|p| p.distance(world))
                    })
                    .unwrap_or(f32::MAX);
                let prop_d = prop
                    .and_then(|i| state.map.props.get(i))
                    .map(|p| p.pos.distance(world))
                    .unwrap_or(f32::MAX);
                let location = nearest_delivery_location(&state.map, world, grab * 3.0);
                let location_d = location
                    .and_then(|i| state.map.delivery_locations.get(i))
                    .map(|p| p.pos.distance(world))
                    .unwrap_or(f32::MAX);
                if location.is_some() && location_d <= point_d && location_d <= prop_d {
                    state.begin_change();
                    state.selected_delivery_location = location;
                    state.selected_prop = None;
                    state.selected_point = None;
                    state.dragging = true;
                    state.drag_origin = None;
                } else if prop.is_some() && prop_d <= point_d {
                    state.begin_change();
                    state.selected_prop = prop;
                    state.selected_delivery_location = None;
                    state.selected_point = None;
                    state.dragging = true;
                    state.drag_origin = None;
                    // Grabbing a prop re-stamps the prop layer once (so the
                    // preview is in sync before the drag starts); during
                    // the drag the prop's own sprite is moved in place
                    // instead, which keeps dragging smooth.
                    state.touch_layer(MapLayer::Props);
                } else {
                    match point {
                        Some((ri, pi)) => {
                            state.begin_change();
                            state.selected_road = Some(ri);
                            state.selected_point = Some(pi);
                            state.selected_prop = None;
                            state.selected_delivery_location = None;
                            state.dragging = true;
                            // Fresh grab: no stale snap marker from an
                            // earlier gesture, and the point starts moving
                            // FROM where it sits.
                            state.snap_target = None;
                            state.drag_origin = state
                                .map
                                .roads
                                .get(ri)
                                .and_then(|r| r.points.get(pi))
                                .copied();
                        }
                        None => {
                            state.selected_point = None;
                            state.selected_prop = None;
                            state.selected_delivery_location = None;
                            state.dragging = false;
                        }
                    }
                }
            } else if state.dragging && mouse.pressed(MouseButton::Left) {
                // One drag moves one thing (props and points never share).
                if let Some(i) = state.selected_prop {
                    if let Some(prop) = state.map.props.get_mut(i) {
                        prop.pos = world;
                        // Drag moves refresh the preview + unsaved flag
                        // without pushing an undo snapshot per frame
                        // (the snapshot was taken on grab above).
                        //
                        // The prop's own preview sprite is moved in place
                        // by the preview system (see there) instead of
                        // re-stamping the whole prop layer every frame,
                        // which is what made dragging lag.
                        state.unsaved_changes = true;
                        state.clear_armed = false;
                    }
                } else if let Some(i) = state.selected_delivery_location {
                    if let Some(location) = state.map.delivery_locations.get_mut(i) {
                        location.pos = world;
                        state.touch_layer(MapLayer::Locations);
                    }
                } else if let (Some(ri), Some(pi)) = (state.selected_road, state.selected_point) {
                    // Edition 2021 has no let-chains: nest instead.
                    if let Some(road) = state.map.roads.get_mut(ri) {
                        if let Some(pt) = road.points.get_mut(pi) {
                            *pt = world;
                            // Drag moves refresh the preview + unsaved flag
                            // without pushing an undo snapshot per frame
                            // (the snapshot was taken on grab above).
                            // Only THIS road's tiles re-stamp.
                            state.touch_road(Some(ri));
                        }
                    }
                    // Endpoint connection snapping: while dragging an END
                    // point, look for another road's line under the
                    // cursor. Hit = the end will weld there on release
                    // (cyan marker via the gizmo system); miss on a
                    // CONNECTED end means releasing will detach it.
                    let is_endpoint = state
                        .map
                        .roads
                        .get(ri)
                        .is_some_and(|road| road.is_endpoint(pi));
                    state.snap_target = if is_endpoint {
                        nearest_spline_point(
                            &state.map,
                            world,
                            EditorState::grab_radius(ortho_scale) * ENDPOINT_SNAP_FACTOR,
                            ri,
                        )
                    } else {
                        None
                    };
                }
            }
            if !mouse.pressed(MouseButton::Left) {
                // Drag finished: apply the pending road-end snap (or
                // detach), then hand back the gesture state.
                if let Some(message) = finish_point_drag(&mut state) {
                    state.status = message;
                }
                state.dragging = false;
                state.snap_target = None;
                state.drag_origin = None;
            }
        }
        EditorTool::Draw => {
            state.dragging = false;
            if mouse.just_pressed(MouseButton::Left) {
                state.begin_change();
                let ri = match state.selected_road {
                    Some(i) if i < state.map.roads.len() => i,
                    _ => {
                        let i = state.map.roads.len();
                        state
                            .map
                            .roads
                            .push(MapRoad::new(format!("road_{}", i + 1)));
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
                    state.touch_road(None);
                } else {
                    state.history.pop();
                }
            }
            // Right-click undoes the last point of the selected road.
            if mouse.just_pressed(MouseButton::Right) {
                if let Some(ri) = state.selected_road {
                    state.begin_change();
                    let undone = state.map.roads.get_mut(ri).and_then(|road| {
                        road.points
                            .pop()
                            .map(|_| (road.name.clone(), road.points.len()))
                    });
                    if let Some((name, len)) = undone {
                        state.selected_point = len.checked_sub(1);
                        state.status = format!("'{name}': {len} points");
                        // The popped point carried a connection (and the
                        // line changed): drop + re-weld foreign junctions.
                        if let Some(road) = state.map.roads.get_mut(ri) {
                            shift_point_links(road, len);
                        }
                        resnap_after_edit(&mut state, ri);
                        state.touch_road(None);
                    } else {
                        state.history.pop();
                    }
                }
            }
        }
        EditorTool::Paint => {
            state.dragging = false;
            // Release ends the stroke (next press snapshots again).
            if !mouse.pressed(MouseButton::Left) {
                *paint_last = None;
                return;
            }
            let Some(entry) = active_terrain_def(&state.map, state.active_terrain) else {
                if mouse.just_pressed(MouseButton::Left) {
                    state.status = "No terrain in the palette — add one below first.".to_string();
                }
                *paint_last = None;
                return;
            };
            let terrain_name = entry.name.clone();
            let radius = clamp_brush_radius(state.brush_radius);
            // One undo snapshot per stroke (press), flag-only dabs after.
            let stroke_start = mouse.just_pressed(MouseButton::Left);
            if stroke_start {
                if state.map.dabs.len() >= crate::map_data::MAX_DABS {
                    state.status = format!(
                        "Dab limit reached ({}). Delete some paint or raise it in code.",
                        crate::map_data::MAX_DABS
                    );
                    return;
                }
                state.begin_change();
            }
            let anchor = (*paint_last).unwrap_or(world);
            let mut targets = vec![world];
            if !stroke_start {
                // Interpolate from the last STAMPED dab so slow drags still
                // accumulate into a solid trail.
                let trail = stroke_points(anchor, world, (radius * 0.35).max(4.0));
                if trail.is_empty() {
                    return;
                }
                targets = trail;
            }
            let mut stamped = 0;
            for pos in targets {
                if state.map.dabs.len() >= crate::map_data::MAX_DABS {
                    state.status = format!(
                        "Dab limit reached ({}). Stopping this stroke.",
                        crate::map_data::MAX_DABS
                    );
                    break;
                }
                state.map.dabs.push(TerrainDab {
                    terrain: terrain_name.clone(),
                    pos,
                    radius,
                });
                *paint_last = Some(pos);
                stamped += 1;
            }
            if stamped > 0 {
                // Dabs refresh the preview + unsaved flag without an undo
                // snapshot per dab (taken once at stroke start above).
                // Only the paint layer re-stamps.
                state.touch_layer(MapLayer::Terrain);
            } else if stroke_start {
                // Press stamped nothing (cap hit mid-check) — drop the spare.
                state.history.pop();
            }
        }
        EditorTool::Props => {
            state.dragging = false;
            if !mouse.just_pressed(MouseButton::Left) {
                return;
            }
            if state.map.props.len() >= MAX_PROPS {
                state.status = format!(
                    "Prop limit reached ({}). Delete some props or raise it in code.",
                    MAX_PROPS
                );
                return;
            }
            // Resolve against the live catalog (headless tests have none —
            // fall back to the default tree rather than stamping dead).
            let kind = catalog
                .as_ref()
                .map(|c| active_prop_id(c, &state.active_prop).to_string())
                .unwrap_or_else(|| DEFAULT_PROP_KIND.to_string());
            state.begin_change();
            state.map.props.push(MapProp::new(kind.clone(), world));
            state.selected_prop = Some(state.map.props.len() - 1);
            state.selected_delivery_location = None;
            state.selected_point = None;
            state.status = format!("Placed '{kind}' ({})", state.map.props.len());
            state.touch_layer(MapLayer::Props);
        }
        EditorTool::DeliveryLocations => {
            state.dragging = false;
            if !mouse.just_pressed(MouseButton::Left) {
                return;
            }
            if state.map.delivery_locations.len() >= MAX_DELIVERY_LOCATIONS {
                state.status =
                    format!("Delivery location limit reached ({MAX_DELIVERY_LOCATIONS}).");
                return;
            }
            let index = state.map.delivery_locations.len() + 1;
            let kind = state.active_delivery_kind;
            let label = kind.label();
            let mut suffix = index;
            let id = loop {
                let candidate = format!("location_{suffix}");
                if !state
                    .map
                    .delivery_locations
                    .iter()
                    .any(|location| location.id == candidate)
                {
                    break candidate;
                }
                suffix += 1;
            };
            state.begin_change();
            state.map.delivery_locations.push(DeliveryLocation::new(
                id,
                format!("{label} {index}"),
                kind,
                world,
            ));
            state.selected_delivery_location = Some(state.map.delivery_locations.len() - 1);
            state.selected_prop = None;
            state.selected_point = None;
            state.status = format!("Placed {label} {index}");
            state.touch_layer(MapLayer::Locations);
        }
    }
}

fn nearest_delivery_location(map: &MapData, world: Vec2, radius: f32) -> Option<usize> {
    map.delivery_locations
        .iter()
        .enumerate()
        .filter_map(|(index, location)| {
            let distance = location.pos.distance(world);
            (distance <= radius).then_some((index, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

// Nearest placed prop within `radius` world units (screen-constant via
// the caller). Pure — unit-tested below.
fn nearest_prop(map: &MapData, world: Vec2, radius: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, prop) in map.props.iter().enumerate() {
        let d = prop.pos.distance(world);
        if d <= radius && best.map(|b| d < b.1).unwrap_or(true) {
            best = Some((i, d));
        }
    }
    best.map(|b| b.0)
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

// Nearest point ON another road's sampled spline (anywhere along it, not
// just at control points), within `radius` world units. `skip` is the road
// being dragged — you connect to ANOTHER road (making a road meet itself
// is the Closed loop checkbox instead). Pure — unit-tested below.
//
// This is the heart of the road-connection gesture: drag a road's end
// near any section of another road and this finds the exact point on that
// other road's line where an intersection will form.
fn nearest_spline_point(
    map: &MapData,
    world: Vec2,
    radius: f32,
    skip: usize,
) -> Option<(usize, Vec2)> {
    let mut best: Option<(usize, Vec2, f32)> = None;
    for (ri, road) in map.roads.iter().enumerate() {
        if ri == skip || road.points.len() < 2 {
            continue;
        }
        let spline = RoadSpline {
            points: road.points.clone(),
            closed: road.closed,
            kind: road.kind,
        };
        for segment in sample_spline(&spline).windows(2) {
            let dir = segment[1] - segment[0];
            let t = if dir.length_squared() <= f32::EPSILON {
                0.0
            } else {
                ((world - segment[0]).dot(dir) / dir.length_squared()).clamp(0.0, 1.0)
            };
            let candidate = segment[0] + dir * t;
            let d = candidate.distance(world);
            if d <= radius && best.map(|b| d < b.2).unwrap_or(true) {
                best = Some((ri, candidate, d));
            }
        }
    }
    best.map(|(ri, pos, _)| (ri, pos))
}

// Weld `road`'s control point `point` onto the `target` road at `pos`: the
// point MOVES to `pos` and exactly one connection records it (re-targeting
// replaces the old link — the end sits in one place, so the last road you
// aimed at is the connection). Only road ENDS connect, and only onto real
// roads (2+ points — a one-point stub drives nowhere). Pure — unit-tested
// below.
fn connect_road_point(
    map: &mut MapData,
    road: usize,
    point: usize,
    target: usize,
    pos: Vec2,
) -> bool {
    if road == target {
        return false;
    }
    // The host must be a real road (a one-point stub drives nowhere).
    let Some(target_road) = map.roads.get(target) else {
        return false;
    };
    if target_road.points.len() < 2 {
        return false;
    }
    let Some(road) = map.roads.get_mut(road) else {
        return false;
    };
    // Only road ENDS connect.
    if !road.is_endpoint(point) {
        return false;
    }
    // Re-welding to the same host at the same spot (e.g. a held click) is
    // a no-op — the status line stays quiet.
    let already = road
        .links
        .iter()
        .any(|l| l.point == point && l.other == target);
    let moved = road
        .points
        .get(point)
        .map(|p| p.distance(pos) > 0.01)
        .unwrap_or(true);
    if already && !moved {
        return false;
    }
    let Some(pt) = road.points.get_mut(point) else {
        return false;
    };
    *pt = pos;
    road.links.retain(|l| l.point != point);
    road.links.push(RoadLink {
        point,
        other: target,
    });
    true
}

// Drop the connection attached to `road`'s control point `point`. True
// when a connection was removed. Pure — unit-tested below.
fn detach_road_point(map: &mut MapData, road: usize, point: usize) -> bool {
    map.roads
        .get_mut(road)
        .map(|r| r.detach(point))
        .unwrap_or(false)
}

// Re-weld the junctions pointing at `host` road onto its (possibly moved)
// line, so tweaking a road keeps its intersections attached. Endpoints
// beyond [`LINK_LEASH`] from the new line stop following (never yanked
// across the map). Returns how many endpoints moved. Pure — unit-tested
// below.
fn resnap_road_links(map: &mut MapData, host: usize) -> usize {
    let Some(host_road) = map.roads.get(host) else {
        return 0;
    };
    if host_road.points.len() < 2 {
        return 0;
    }
    let host_line = sample_spline(&RoadSpline {
        points: host_road.points.clone(),
        closed: host_road.closed,
        kind: host_road.kind,
    });
    // Collect first, mutate second (the borrow checker wins either way).
    let mut edits: Vec<(usize, usize, Vec2)> = Vec::new();
    for (ri, road) in map.roads.iter().enumerate() {
        if ri == host {
            continue;
        }
        for link in &road.links {
            if link.other != host || !road.is_endpoint(link.point) {
                continue;
            }
            let Some(pt) = road.points.get(link.point) else {
                continue;
            };
            // Project onto the host's new line.
            let mut want: Option<Vec2> = None;
            for segment in host_line.windows(2) {
                let dir = segment[1] - segment[0];
                let t = if dir.length_squared() <= f32::EPSILON {
                    0.0
                } else {
                    ((pt - segment[0]).dot(dir) / dir.length_squared()).clamp(0.0, 1.0)
                };
                let candidate = segment[0] + dir * t;
                if want
                    .map(|w| candidate.distance(*pt) < w.distance(*pt))
                    .unwrap_or(true)
                {
                    want = Some(candidate);
                }
            }
            if let Some(want) = want {
                if want.distance(*pt) <= LINK_LEASH && (want - *pt).length() > 0.05 {
                    edits.push((ri, link.point, want));
                }
            }
        }
    }
    let moved = edits.len();
    for (ri, point, pos) in edits {
        if let Some(road) = map.roads.get_mut(ri) {
            if let Some(pt) = road.points.get_mut(point) {
                *pt = pos;
            }
        }
    }
    moved
}

// Apply the pending road-end snap of the just-released drag: land the end
// on the target road (welding the connection), or — released into open
// air — drop the connection. Also re-welds foreign junctions onto this
// road if IT moved. Returns a status message when the map changed.
//
// Undo is already covered: the snapshot was taken when the pointer
// grabbed the point (drag start), not here.
fn finish_point_drag(state: &mut EditorState) -> Option<String> {
    let (Some(ri), Some(pi), target) =
        (state.selected_road, state.selected_point, state.snap_target)
    else {
        state.drag_origin = None;
        return None;
    };
    let origin = state.drag_origin.take();
    // A bare click (press + release, the point never moved) touches
    // nothing: no accidental disconnects on a connected end, no noise on
    // an unconnected one.
    let pos_now = state
        .map
        .roads
        .get(ri)
        .and_then(|r| r.points.get(pi))
        .copied();
    let moved = match (origin, pos_now) {
        (None, _) => true, // safety net: unknown origin behaves as moved
        (Some(origin), Some(pos_now)) => origin.distance(pos_now) > 0.01,
        (Some(_), None) => true,
    };
    if !moved {
        return None;
    }
    let road_name = state.map.roads.get(ri)?.name.clone();
    let mut messages: Vec<String> = Vec::new();
    match target {
        Some((host, pos)) => {
            let host_name = state.map.roads.get(host).map(|r| r.name.clone());
            if let Some(host_name) = host_name {
                if connect_road_point(&mut state.map, ri, pi, host, pos) {
                    state.touch_road(Some(ri));
                    messages.push(format!(
                        "'{road_name}' connected to '{host_name}' — drag the point away to disconnect."
                    ));
                }
            }
        }
        None => {
            if detach_road_point(&mut state.map, ri, pi) {
                state.unsaved_changes = true;
                state.clear_armed = false;
                messages.push(format!("'{road_name}' disconnected."));
            }
        }
    }
    // This road's geometry may have moved (snap) — keep foreign junctions
    // on it welded.
    if resnap_road_links(&mut state.map, ri) > 0 {
        state.touch_road(None);
        messages.push("(junctions re-welded to its new line)".to_string());
    }
    if messages.is_empty() {
        None
    } else {
        Some(messages.join(" "))
    }
}

// Keep inbound junctions welded after `road`'s points changed outside a
// drag (point delete, Draw-tool undo of the last point). Restamps all road
// tiles when junctions moved (their endpoints live on other roads'
// preview layers).
fn resnap_after_edit(state: &mut EditorState, road: usize) {
    if resnap_road_links(&mut state.map, road) > 0 {
        let name = state
            .map
            .roads
            .get(road)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        state.touch_road(None);
        state.status = format!("'{name}' changed: junctions re-welded to it.");
    }
}

// Clamp a brush radius to the slider/wheel range. Pure — unit-tested.
fn clamp_brush_radius(r: f32) -> f32 {
    if !r.is_finite() {
        return DEFAULT_BRUSH_RADIUS;
    }
    r.clamp(MIN_BRUSH_RADIUS, MAX_BRUSH_RADIUS)
}

// Resolve the paint-tool palette entry: explicit selection, else entry 0,
// else `None` (empty palette — the pointer tells the user to add one).
// Pure — unit-tested.
fn active_terrain_def(map: &MapData, active: Option<usize>) -> Option<&TerrainDef> {
    if let Some(i) = active {
        if let Some(t) = map.terrains.get(i) {
            return Some(t);
        }
    }
    map.terrains.first()
}

// Dab centers for a brush stroke segment: `from` (last stamped, exclusive)
// toward `to` (inclusive), spaced ~`spacing` apart so dragging paints a
// solid trail instead of dotted hops. Pure — unit-tested.
fn stroke_points(from: Vec2, to: Vec2, spacing: f32) -> Vec<Vec2> {
    let spacing = spacing.max(1.0);
    let dist = from.distance(to);
    if dist <= f32::EPSILON {
        return Vec::new();
    }
    let n = (dist / spacing).floor() as usize;
    (1..=n)
        .map(|k| from.lerp(to, k as f32 * spacing / dist))
        .collect()
}

// Preview rendering: every road's sampled spline as gizmo lines (selected
// road glows orange, gravel reads brown), control points as circles
// (selected point green), placed props as rings (selected prop green).
// In Draw mode a ghost segment runs from the last point to the cursor so
// you can see the next segment before committing it; in Props mode a ghost
// ring previews the active prop's footprint. Only while editing —
// the driving view stays exactly as it was.
fn editor_gizmo_system(mode: Res<EditorMode>, state: Res<EditorState>, mut gizmos: Gizmos) {
    if !mode.active {
        return;
    }
    for (ri, road) in state.map.roads.iter().enumerate() {
        let selected = Some(ri) == state.selected_road;
        // While a road end hovers this road as a snap target, the whole
        // line glows cyan — that's where the intersection will land.
        let snap_host = state.snap_target.is_some_and(|(target, _)| target == ri);
        let line_color = if snap_host {
            Color::srgb_u8(0, 230, 255)
        } else if selected {
            Color::srgb_u8(255, 180, 50)
        } else if road.kind == RoadKind::Gravel {
            Color::srgb_u8(170, 140, 100)
        } else if road.kind == RoadKind::Dirt {
            Color::srgb_u8(139, 105, 72)
        } else {
            Color::srgb_u8(200, 190, 120)
        };
        if road.points.len() >= 2 {
            let spline = RoadSpline {
                points: road.points.clone(),
                closed: road.closed,
                kind: road.kind,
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
        // Connection markers: connected ends get a cyan double ring, so
        // intersections are visible at a glance while editing.
        let (marker, marker_inner) = if selected {
            (Color::srgb_u8(120, 230, 255), 5.0)
        } else {
            (Color::srgba_u8(120, 230, 255, 160), 4.0)
        };
        for link in &road.links {
            if !road.is_endpoint(link.point) {
                continue;
            }
            let p = road.points[link.point];
            gizmos.circle_2d(Isometry2d::from_translation(p), 11.0, marker);
            gizmos.circle_2d(Isometry2d::from_translation(p), marker_inner, marker);
        }
        // Draw-tool ghost: dashed-feel segment from the last placed point
        // to the live cursor, plus a cursor dot.
        if selected && state.tool == EditorTool::Draw {
            if let (Some(cursor), Some(last)) = (state.cursor_world, road.points.last()) {
                gizmos.line_2d(*last, cursor, Color::srgba_u8(255, 180, 50, 160));
                gizmos.circle_2d(
                    Isometry2d::from_translation(cursor),
                    8.0,
                    Color::srgba_u8(255, 180, 50, 200),
                );
            }
        }
    }
    // Road-end snap preview: while dragging an end over another road's
    // line, the exact landing spot glows cyan with a guide line from the
    // dragged point.
    if let (Some((_, pos)), Some(ri), Some(pi)) =
        (state.snap_target, state.selected_road, state.selected_point)
    {
        if let Some(p) = state.map.roads.get(ri).and_then(|r| r.points.get(pi)) {
            gizmos.line_2d(*p, pos, Color::srgba_u8(0, 230, 255, 160));
        }
        gizmos.circle_2d(
            Isometry2d::from_translation(pos),
            16.0,
            Color::srgb_u8(0, 230, 255),
        );
        gizmos.circle_2d(
            Isometry2d::from_translation(pos),
            6.0,
            Color::srgb_u8(0, 230, 255),
        );
    }
    // Paint-tool brush ghost: a see-through ring at the cursor sized to the
    // live brush radius, tinted with the active palette color — what you see
    // is where (and how big) the next stroke lands.
    if state.tool == EditorTool::Paint {
        if let Some(cursor) = state.cursor_world {
            let radius = clamp_brush_radius(state.brush_radius);
            let tint = active_terrain_def(&state.map, state.active_terrain)
                .map(|t| t.color)
                .unwrap_or([255, 180, 50]);
            gizmos.circle_2d(
                Isometry2d::from_translation(cursor),
                radius,
                Color::srgba_u8(tint[0], tint[1], tint[2], 220),
            );
            gizmos.circle_2d(
                Isometry2d::from_translation(cursor),
                6.0,
                Color::srgba_u8(tint[0], tint[1], tint[2], 220),
            );
        }
    }
    // Placed props: teal rings sized to the prop footprint (selected glows
    // green, same language as points).
    for (i, prop) in state.map.props.iter().enumerate() {
        let is_sel = Some(i) == state.selected_prop;
        let (color, radius) = if is_sel {
            (Color::srgb_u8(120, 220, 130), 26.0 * prop.scale.max(0.2))
        } else {
            (Color::srgb_u8(90, 200, 190), 18.0 * prop.scale.max(0.2))
        };
        gizmos.circle_2d(Isometry2d::from_translation(prop.pos), radius, color);
    }
    for (i, location) in state.map.delivery_locations.iter().enumerate() {
        let selected = Some(i) == state.selected_delivery_location;
        let color = if selected {
            Color::srgb_u8(120, 220, 130)
        } else {
            match location.kind {
                DeliveryLocationKind::Pickup => Color::srgb_u8(255, 190, 65),
                DeliveryLocationKind::Dropoff => Color::srgb_u8(80, 200, 235),
            }
        };
        gizmos.circle_2d(
            Isometry2d::from_translation(location.pos),
            if selected { 36.0 } else { 28.0 },
            color,
        );
        gizmos.line_2d(
            location.pos + Vec2::new(-12.0, 0.0),
            location.pos + Vec2::new(12.0, 0.0),
            color,
        );
        gizmos.line_2d(
            location.pos + Vec2::new(0.0, -12.0),
            location.pos + Vec2::new(0.0, 12.0),
            color,
        );
    }
    // Props-tool ghost: ring at the cursor sized to the active prop.
    if state.tool == EditorTool::Props {
        if let Some(cursor) = state.cursor_world {
            gizmos.circle_2d(
                Isometry2d::from_translation(cursor),
                22.0,
                Color::srgba_u8(90, 200, 190, 220),
            );
            gizmos.circle_2d(
                Isometry2d::from_translation(cursor),
                6.0,
                Color::srgba_u8(90, 200, 190, 220),
            );
        }
    }
    if state.tool == EditorTool::DeliveryLocations {
        if let Some(cursor) = state.cursor_world {
            let color = match state.active_delivery_kind {
                DeliveryLocationKind::Pickup => Color::srgba_u8(255, 190, 65, 220),
                DeliveryLocationKind::Dropoff => Color::srgba_u8(80, 200, 235, 220),
            };
            gizmos.circle_2d(Isometry2d::from_translation(cursor), 28.0, color);
            gizmos.circle_2d(Isometry2d::from_translation(cursor), 7.0, color);
        }
    }
}

// Bundled prop-stamp params (textures + catalog + collision world). One
// `SystemParam` so the fat restamp systems stay under Bevy's per-system
// parameter limit — the three always travel together (stamp art + rebuild
// obstacles from the same file).
#[derive(bevy::ecs::system::SystemParam)]
struct PropStamp<'w> {
    textures: Option<Res<'w, PropTextures>>,
    catalog: Option<Res<'w, PropCatalog>>,
    collision: Option<ResMut<'w, crate::collision::CollisionWorld>>,
}

// Editor open/close edges: the base layers ([`RoadTile`] roads +
// [`TerrainTile`](crate::terrain::TerrainTile) dabs +
// [`PropTile`](crate::props::PropTile) props, stamped at startup from
// `default.xml`) and the live preview layers (stamped from the working
// map) are NEVER visible together — that overlap is what left "deleted"
// things visibly sticking around (the preview updated, the stale base layer
// underneath did not).
//
// - Opening: despawn the base layers, work purely on the preview.
// - Closing: despawn the previews, restamp the base from disk
//   (`default.xml` or the fallbacks) so driving matches the last save.
//   Unsaved work stays in `EditorState.map` for the next open.
#[allow(clippy::too_many_arguments)]
fn editor_transition_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut commands: Commands,
    road_tiles: Query<Entity, With<RoadTile>>,
    preview_tiles: Query<Entity, With<PreviewRoadTile>>,
    terrain_tiles: Query<Entity, With<TerrainTile>>,
    preview_terrain: Query<Entity, With<PreviewTerrainTile>>,
    base_props: Query<Entity, With<PropTile>>,
    preview_props: Query<Entity, With<PreviewPropTile>>,
    road_textures: Option<Res<RoadTextures>>,
    mut prop_stamp: PropStamp,
    mut terrain_cache: ResMut<TerrainRenderCache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut clear: ResMut<ClearColor>,
    mut was_active: Local<bool>,
) {
    if mode.active == *was_active {
        return;
    }
    if mode.active {
        // Entering: hide the driving layers, the preview takes over.
        for entity in road_tiles.iter() {
            commands.entity(entity).despawn();
        }
        for entity in base_props.iter() {
            commands.entity(entity).despawn();
        }
        crate::terrain::despawn_base_terrain(
            &mut commands,
            terrain_tiles.iter().collect::<Vec<_>>(),
        );
        state.clear_armed = false;
        state.dragging = false;
        state.status = format!(
            "Editing {} ({} roads, {} points, {} dabs, {} props, {} delivery locations) — driving layers hidden, preview live.",
            state.file_name,
            state.map.roads.len(),
            state.map.point_count(),
            state.map.dab_count(),
            state.map.prop_count(),
            state.map.delivery_location_count(),
        );
    } else {
        // Leaving: drop the previews, bring the saved world back.
        for entity in preview_tiles.iter() {
            commands.entity(entity).despawn();
        }
        for entity in preview_props.iter() {
            commands.entity(entity).despawn();
        }
        crate::terrain::despawn_preview_terrain(
            &mut commands,
            preview_terrain.iter().collect::<Vec<_>>(),
        );
        if let Some(rt) = road_textures.as_ref() {
            let roads = crate::roads::active_roads();
            let tiles = crate::roads::stamp_network(&mut commands, rt, &roads);
            bevy::log::info!(
                "editor closed: restamped {tiles} tiles across {} roads",
                roads.len()
            );
        }
        if let (Some(pt), Some(catalog)) =
            (prop_stamp.textures.as_ref(), prop_stamp.catalog.as_ref())
        {
            let props = crate::props::active_props();
            let n = crate::props::stamp_props(&mut commands, catalog, pt, &props, PropLayer::Base);
            bevy::log::info!("editor closed: restamped {n} props");
            // Driving collides with what it sees: rebuild the obstacles
            // from the same file just stamped.
            if let Some(world) = prop_stamp.collision.as_mut() {
                **world = crate::collision::rebuild_world(catalog, &props);
            }
        }
        // Restamp the painted terrain + ground color from disk (unsaved
        // paint is kept in memory for the next open, like unsaved roads).
        let ground = crate::map_data::active_ground_color();
        *clear = ClearColor(Color::srgb_u8(ground[0], ground[1], ground[2]));
        if let Some(path) = default_map_path() {
            if path.is_file() {
                match MapData::load_from_file(&path) {
                    Ok(map) => {
                        let n = stamp_dabs(
                            &mut commands,
                            &mut terrain_cache,
                            &mut meshes,
                            &mut materials,
                            &map,
                            TerrainLayer::Base,
                        );
                        bevy::log::info!("editor closed: restamped {n} terrain dabs");
                    }
                    Err(e) => bevy::log::warn!("editor closed: terrain restamp failed: {e}"),
                }
            }
        }
        state.dragging = false;
        state.cursor_world = None;
        state.clear_armed = false;
        state.selected_prop = None;
        state.selected_delivery_location = None;
        // Park on Select so a stale Draw/Paint tool can't surprise the next open.
        state.tool = EditorTool::Select;
    }
    *was_active = mode.active;
}

// Live preview: stamp actual road tiles + terrain dabs + props while editing
// so you see the rendered world as you draw/paint/place, not just gizmos.
// Restamps ONLY when the working map changed (`generation`) or the editor
// toggled — the old every-frame despawn/respawn churned hundreds of sprite
// spawns per second and flickered on big maps.
// The live preview restamps PER LAYER: only the layer whose data changed
// is re-stamped (a road tile is a sprite, and a full restamp of every
// layer is thousands of spawns). A road-point drag re-stamps only the
// road being dragged; a prop drag moves the prop's own sprite in place
// (see the pointer system). Doing a full restamp on every drag frame is
// what made the editor lag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreviewStamps {
    active: bool,
    roads: u64,
    terrain: u64,
    props: u64,
}

impl Default for PreviewStamps {
    fn default() -> Self {
        PreviewStamps {
            active: false,
            roads: u64::MAX,
            terrain: u64::MAX,
            props: u64::MAX,
        }
    }
}

impl PreviewStamps {
    /// Does this preview layer need re-stamping?
    ///
    /// `active` flips on the first stamp: before that every layer is
    /// stamped (the editor just opened), after that only a layer whose
    /// revision changed is re-stamped. The flag is the whole point — when
    /// it stayed `false`, the preview re-stamped EVERY frame (thousands of
    /// entity spawns per frame, which is what dropped the game to 4 FPS
    /// in the editor).
    fn needs_restamp(active: bool, last: u64, revision: u64) -> bool {
        !active || last != revision
    }

    /// Road layer: re-stamp when the road revision moved.
    fn roads_need_restamp(&self, revision: u64) -> bool {
        Self::needs_restamp(self.active, self.roads, revision)
    }

    /// Terrain layer: re-stamp when the terrain revision moved.
    fn terrain_need_restamp(&self, revision: u64) -> bool {
        Self::needs_restamp(self.active, self.terrain, revision)
    }

    /// Prop layer: re-stamp when the prop revision moved.
    fn props_need_restamp(&self, revision: u64) -> bool {
        Self::needs_restamp(self.active, self.props, revision)
    }
}

// Which road a preview tile belongs to (the index into the map's road
// list), so a road drag can re-stamp just that road.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PreviewRoadIndex(pub usize);

#[allow(clippy::too_many_arguments)]
fn live_road_preview_system(
    mode: Res<EditorMode>,
    state: Res<EditorState>,
    road_textures: Option<Res<RoadTextures>>,
    prop_stamp: PropStamp,
    mut commands: Commands,
    preview_tiles: Query<(Entity, &PreviewRoadIndex), With<PreviewRoadTile>>,
    preview_terrain: Query<Entity, With<PreviewTerrainTile>>,
    mut preview_props: Query<
        (Entity, &crate::props::PreviewPropIndex, &mut Transform),
        With<crate::props::PreviewPropTile>,
    >,
    mut terrain_cache: ResMut<TerrainRenderCache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut last: Local<PreviewStamps>,
) {
    if !mode.active {
        // Closing the editor: drop the previews (the close-transition
        // restamps the base layers from disk).
        if last.active {
            for (entity, _) in preview_tiles.iter() {
                commands.entity(entity).despawn();
            }
            crate::terrain::despawn_preview_terrain(
                &mut commands,
                preview_terrain.iter().collect::<Vec<_>>(),
            );
            for (entity, _, _) in preview_props.iter() {
                commands.entity(entity).despawn();
            }
        }
        *last = PreviewStamps::default();
        return;
    }
    // The editor owns the preview from here on: the layers below are
    // stamped once and then only when their own revision changes.
    // (Without this flag the preview re-stamped EVERY frame — ~10k entity
    // spawns per frame, which dropped the game to 4 FPS in the editor.)
    last.active = true;

    // --- terrain paint ---
    if last.terrain_need_restamp(state.terrain_revision) {
        for entity in preview_terrain.iter() {
            commands.entity(entity).despawn();
        }
        stamp_dabs(
            &mut commands,
            &mut terrain_cache,
            &mut meshes,
            &mut materials,
            &state.map,
            TerrainLayer::Preview,
        );
        last.terrain = state.terrain_revision;
    }

    // --- roads ---
    // Textures load async, so do not record the revision until the pack
    // resolved, or the preview would never appear once it arrives.
    if last.roads_need_restamp(state.roads_revision) {
        let Some(rt) = road_textures.as_ref() else {
            return;
        };
        let splines = splines_from_map(&state.map);
        match state.dirty_road {
            // Only this road changed: re-stamp just its tiles.
            Some(index) => {
                for (entity, road) in preview_tiles.iter() {
                    if road.0 == index {
                        commands.entity(entity).despawn();
                    }
                }
                if let Some(road) = splines.get(index) {
                    stamp_road_preview(&mut commands, rt, road, index);
                }
            }
            // Every road changed (added, deleted, reloaded).
            None => {
                for (entity, _) in preview_tiles.iter() {
                    commands.entity(entity).despawn();
                }
                for (index, road) in splines.iter().enumerate() {
                    stamp_road_preview(&mut commands, rt, road, index);
                }
            }
        }
        last.roads = state.roads_revision;
    }

    // --- props ---
    // Missing art means a skipped prop. Preview only: collisions rebuild
    // from the base layer on close, never here.
    if last.props_need_restamp(state.props_revision) {
        let (Some(pt), Some(catalog)) = (prop_stamp.textures.as_ref(), prop_stamp.catalog.as_ref())
        else {
            return;
        };
        for (entity, _, _) in preview_props.iter() {
            commands.entity(entity).despawn();
        }
        stamp_props(
            &mut commands,
            catalog,
            pt,
            &state.map.props,
            PropLayer::Preview,
        );
        last.props = state.props_revision;
    }
    // The prop being dragged: move its preview sprite in place. A drag
    // does NOT re-stamp the prop layer (that is the editor lag), so the
    // sprite follows the cursor here instead.
    if state.dragging {
        if let Some(index) = state.selected_prop {
            if let Some(pos) = state.map.props.get(index).map(|prop| prop.pos) {
                for (_, prop_index, mut transform) in preview_props.iter_mut() {
                    if prop_index.0 == index {
                        transform.translation.x = pos.x;
                        transform.translation.y = pos.y;
                    }
                }
            }
        }
    }
}

// Stamp one road's preview tiles.
fn stamp_road_preview(
    commands: &mut Commands,
    textures: &RoadTextures,
    road: &RoadSpline,
    index: usize,
) {
    let Some(handle) = textures.handle_for(road.kind) else {
        return;
    };
    let line = sample_spline(road);
    for frame in crate::roads::tile_frames(&line, road.closed) {
        let (center, rotation) = crate::roads::sprite_placement(&frame, road.kind);
        commands.spawn((
            PreviewRoadTile,
            PreviewRoadIndex(index),
            Sprite {
                image: handle.clone(),
                custom_size: Some(
                    crate::roads::texture_size_for(road.kind) * crate::roads::ROAD_SCALE,
                ),
                ..default()
            },
            Transform::from_xyz(center.x, center.y, crate::roads::ROAD_Z).with_rotation(rotation),
        ));
    }
}

// Hot reload: while driving (editor closed), watch `default.xml` and
// restamp the base layers (roads + terrain + props + ground color) when it
// changes — external edits, or a save from another session, show up without
// a restart. While editing, the live preview owns the view and this stays
// out.
#[allow(clippy::too_many_arguments)]
fn hot_reload_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut commands: Commands,
    road_tiles: Query<Entity, With<RoadTile>>,
    preview_tiles: Query<Entity, With<PreviewRoadTile>>,
    terrain_tiles: Query<Entity, With<TerrainTile>>,
    preview_terrain: Query<Entity, With<PreviewTerrainTile>>,
    base_props: Query<Entity, With<PropTile>>,
    preview_props: Query<Entity, With<PreviewPropTile>>,
    road_textures: Option<Res<RoadTextures>>,
    mut prop_stamp: PropStamp,
    mut terrain_cache: ResMut<TerrainRenderCache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut clear: ResMut<ClearColor>,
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
    let current_modified = match std::fs::metadata(&path).and_then(|m| m.modified()) {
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
            // Clear existing base + preview tiles (stale previews must
            // never survive a restamp — that was the "deleted roads stick
            // around" ghost; same rule for paint and props).
            for entity in road_tiles.iter() {
                commands.entity(entity).despawn();
            }
            for entity in preview_tiles.iter() {
                commands.entity(entity).despawn();
            }
            for entity in base_props.iter() {
                commands.entity(entity).despawn();
            }
            for entity in preview_props.iter() {
                commands.entity(entity).despawn();
            }
            crate::terrain::despawn_base_terrain(
                &mut commands,
                terrain_tiles.iter().collect::<Vec<_>>(),
            );
            crate::terrain::despawn_preview_terrain(
                &mut commands,
                preview_terrain.iter().collect::<Vec<_>>(),
            );

            // Stamp new roads if textures are available
            if let Some(rt) = road_textures.as_ref() {
                let splines = splines_from_map(&map);
                let tiles = stamp_network(&mut commands, rt, &splines);
                bevy::log::info!(
                    "Hot reload: restamped {} tiles from {}",
                    tiles,
                    path.display()
                );
            }

            // Stamp new props if art is loaded (and keep collisions in
            // step — the driven world restamps obstacles with the art).
            if let (Some(pt), Some(catalog)) =
                (prop_stamp.textures.as_ref(), prop_stamp.catalog.as_ref())
            {
                let n = stamp_props(&mut commands, catalog, pt, &map.props, PropLayer::Base);
                bevy::log::info!("Hot reload: restamped {n} props");
                if let Some(world) = prop_stamp.collision.as_mut() {
                    **world = crate::collision::rebuild_world(catalog, &map.props);
                }
            }

            // Ground base color + painted terrain from the reloaded file.
            let g = map.ground_color;
            *clear = ClearColor(Color::srgb_u8(g[0], g[1], g[2]));
            let n = stamp_dabs(
                &mut commands,
                &mut terrain_cache,
                &mut meshes,
                &mut materials,
                &map,
                TerrainLayer::Base,
            );
            bevy::log::info!("Hot reload: restamped {n} terrain dabs");

            // Update editor state (in case user opens editor later).
            // The generation bump forces the preview to restamp on next
            // open even though the map was replaced under it.
            state.map = map;
            state.selected_road = None;
            state.selected_point = None;
            state.selected_prop = None;
            state.selected_delivery_location = None;
            state.selected_delivery_location = None;
            if state
                .active_terrain
                .is_some_and(|i| i >= state.map.terrains.len())
            {
                state.active_terrain = None;
            }
            state.history.clear();
            state.touch_all();
            state.unsaved_changes = false;
        }
        Err(e) => {
            bevy::log::warn!("Hot reload failed: {e}");
        }
    }
}

// Left panel: shared tool/save controls and settings for the active tool.
// Hidden unless editing (the
// overlay owns the always-visible `Editor` entry button).
//
// NOTE: panels hang off a root `Ui` on the background layer (egui 0.36
// `Panel::show` takes `&mut Ui`, not the context — same trick as the
// overlay). The pointer system runs chained AFTER this in the same
// `EguiPrimaryContextPass` and reads the live context
// (`is_pointer_over_egui` et al.), so clicks on these panels never leak
// through to the world canvas. Don't move the pointer back to `Update`
// without retesting click-through with the Draw tool armed.
#[allow(clippy::too_many_arguments)]
fn editor_ui_system(
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut contexts: EguiContexts,
    catalog: Option<Res<PropCatalog>>,
    mut nudge_active: Local<bool>,
    mut nudge_pre: Local<Option<(usize, usize, Vec2)>>,
    mut prop_nudge_active: Local<bool>,
    mut prop_nudge_pre: Local<Option<(usize, MapProp)>>,
) {
    if !mode.active {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let is_default_file =
        sanitized_file_name(&state.file_name) == crate::map_data::DEFAULT_MAP_FILE;
    // Root `Ui` on the background layer (see NOTE above): panels anchor to
    // it and the 2D scene shows through everywhere else.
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
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut state.tool, EditorTool::Select, "Select · 1");
                ui.selectable_value(&mut state.tool, EditorTool::Draw, "Draw · 2");
                ui.selectable_value(&mut state.tool, EditorTool::Paint, "Paint · 3");
                ui.selectable_value(&mut state.tool, EditorTool::Props, "Props · 4");
                ui.selectable_value(
                    &mut state.tool,
                    EditorTool::DeliveryLocations,
                    "Jobs · 5",
                );
            });
            ui.horizontal(|ui| {
                let can_undo = !state.history.is_empty();
                if ui
                    .add_enabled(can_undo, egui::Button::new("↩ Undo"))
                    .on_hover_text("Undo last change (Ctrl+Z)")
                    .clicked()
                    && state.undo()
                {
                    state.status = format!(
                        "Undone ({} roads, {} points, {} dabs, {} props)",
                        state.map.roads.len(),
                        state.map.point_count(),
                        state.map.dab_count(),
                        state.map.prop_count(),
                    );
                }
                if state.unsaved_changes {
                    ui.label(egui::RichText::new("⚠ Unsaved").color(egui::Color32::YELLOW));
                }
            });
            ui.small(match state.tool {
                EditorTool::Select => "Drag a point to move it; drag a road END onto another road's line to connect them (drag it away to disconnect). Del deletes. Right/middle-drag pans.",
                EditorTool::Draw => "Click the map to append points. Right-click undoes one. Middle-drag pans.",
                EditorTool::Paint => "Drag to paint the active terrain. Wheel sizes the brush (Ctrl+wheel zooms).",
                EditorTool::Props => "Click the map to stamp the active prop. Select the placed prop to edit it.",
                EditorTool::DeliveryLocations => "Click to place pickup/dropoff locations. Select a marker to move or edit it.",
            });
            ui.separator();
            // Brush size lives under the tools so it is one glance away
            // while painting (wheel works too, same clamp).
            if state.tool == EditorTool::Paint {
                ui.horizontal(|ui| {
                    ui.label("Brush");
                    let mut r = clamp_brush_radius(state.brush_radius);
                    if ui
                        .add(
                            egui::Slider::new(&mut r, MIN_BRUSH_RADIUS..=MAX_BRUSH_RADIUS)
                                .logarithmic(true)
                                .show_value(true),
                        )
                        .changed()
                    {
                        // Slider drags are continuous: flag-only, no undo
                        // spam (the stroke snapshots when it starts).
                        state.brush_radius = r;
                    }
                    ui.small(format!("{:.0}px", state.brush_radius));
                });
            }

            if matches!(
                state.tool,
                EditorTool::Select | EditorTool::DeliveryLocations
            ) {
                ui.heading(format!(
                    "Locations ({})",
                    state.map.delivery_location_count()
                ));
                if state.tool == EditorTool::DeliveryLocations {
                    ui.horizontal(|ui| {
                        ui.label("Place");
                        ui.selectable_value(
                            &mut state.active_delivery_kind,
                            DeliveryLocationKind::Pickup,
                            "Pickup",
                        );
                        ui.selectable_value(
                            &mut state.active_delivery_kind,
                            DeliveryLocationKind::Dropoff,
                            "Dropoff",
                        );
                    });
                }
                egui::ScrollArea::vertical()
                    .id_salt("mtt_editor_delivery_locations")
                    .max_height(110.0)
                    .show(ui, |ui| {
                    let mut selected = None;
                    for (index, location) in state.map.delivery_locations.iter().enumerate() {
                        let label = format!("{} · {}", location.kind.label(), location.name);
                        if ui
                            .selectable_label(
                                state.selected_delivery_location == Some(index),
                                label,
                            )
                            .clicked()
                        {
                            selected = Some(index);
                        }
                    }
                    if let Some(index) = selected {
                        state.selected_delivery_location = Some(index);
                        state.selected_prop = None;
                        state.selected_point = None;
                    }
                    });
                if let Some(index) = state.selected_delivery_location {
                    if let Some(location) = state.map.delivery_locations.get(index).cloned() {
                    let mut name = location.name.clone();
                    let mut kind = location.kind;
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut name);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Type");
                        ui.selectable_value(&mut kind, DeliveryLocationKind::Pickup, "Pickup");
                        ui.selectable_value(&mut kind, DeliveryLocationKind::Dropoff, "Dropoff");
                    });
                    if name != location.name || kind != location.kind {
                        state.begin_change();
                        if let Some(snapshot) = state.history.last_mut() {
                            if let Some(previous) =
                                snapshot.delivery_locations.get_mut(index)
                            {
                                *previous = location;
                            }
                        }
                        if let Some(current) = state.map.delivery_locations.get_mut(index) {
                            current.name = name;
                            current.kind = kind;
                        }
                        state.touch_layer(MapLayer::Locations);
                    }
                    }
                }
                ui.separator();
            }

            // --- roads ---
            if matches!(state.tool, EditorTool::Select | EditorTool::Draw) {
                ui.horizontal(|ui| {
                ui.heading(format!("Roads ({})", state.map.roads.len()));
                if ui.small_button("+ New road").clicked() {
                    state.begin_change();
                    let i = state.map.roads.len();
                    state.map.roads.push(MapRoad::new(format!("road_{}", i + 1)));
                    state.selected_road = Some(i);
                    state.selected_point = None;
                    state.touch_road(None);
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
                    let mut break_connection: Option<(usize, usize)> = None;
                    // Road names for the connection list (hoisted: the
                    // per-road loop below already holds a mutable borrow).
                    let road_names: Vec<String> = state
                        .map
                        .roads
                        .iter()
                        .map(|r| r.name.clone())
                        .collect();
                    // `touched` = geometry-affecting change (restamp the
                    // preview); renames only flag unsaved, never restamp.
                    let mut touched = false;
                    let mut renamed = false;
                    for (ri, road) in state.map.roads.iter_mut().enumerate() {
                        let selected = selected_id == Some(ri);
                        let mut suffix = if road.closed { " ⟳" } else { "" }.to_string();
                        if !road.links.is_empty() {
                            suffix.push_str(&format!(" ↔{}", road.links.len()));
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(selected, format!("{} ({} pts){}", road.name, road.points.len(), suffix))
                                .on_hover_text(if road.links.is_empty() {
                                    "Drag this road's end point onto another road to connect it".to_string()
                                } else {
                                    format!(
                                        "{} connection{} (break them from the panel below)",
                                        road.links.len(),
                                        if road.links.len() == 1 { "" } else { "s" },
                                    )
                                })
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
                                    renamed = true;
                                }
                            });
                            if ui.checkbox(&mut road.closed, "Closed loop ⟳").changed() {
                                touched = true;
                            }
                            ui.horizontal(|ui| {
                                ui.label("surface");
                                if ui.selectable_value(&mut road.kind, RoadKind::Sealed, "Sealed").changed() {
                                    touched = true;
                                }
                                if ui.selectable_value(&mut road.kind, RoadKind::Gravel, "Gravel").changed() {
                                    touched = true;
                                }
                                if ui.selectable_value(&mut road.kind, RoadKind::Dirt, "Dirty").changed() {
                                    touched = true;
                                }
                            });
                            // Connections: where this road's ends are
                            // welded, one ✂ click to detach.
                            if !road.links.is_empty() {
                                ui.small("connections:");
                                let names = road_names.clone();
                                for link in &road.links {
                                    let (Some(end), Some(host)) = (
                                        road.points.len().checked_sub(1).and_then(|last| {
                                            (link.point == 0)
                                                .then_some("start")
                                                .or((link.point == last).then_some("end"))
                                        }),
                                        names.get(link.other),
                                    ) else {
                                        continue;
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(format!("  {end} ↔ {}", *host));
                                        if ui
                                            .small_button("✂")
                                            .on_hover_text("Break this connection")
                                            .clicked()
                                        {
                                            break_connection = Some((ri, link.point));
                                        }
                                    });
                                }
                            }
                            ui.small(
                                "Make an intersection: drag an end point onto another road's line and let go.",
                            );
                        }
                    }
                    if let Some(ri) = pick {
                        state.selected_road = Some(ri);
                        state.selected_point = None;
                    }
                    if let Some((ri, point)) = break_connection {
                        state.begin_change();
                        if detach_road_point(&mut state.map, ri, point) {
                            // No geometry moved (pure metadata): flag
                            // unsaved only, no road restamp.
                            state.selected_point = None;
                            state.unsaved_changes = true;
                            state.status = "Connection broken (drag ends onto roads to reconnect).".to_string();
                        } else {
                            state.history.pop();
                        }
                    }
                    if let Some(ri) = delete_road {
                        state.begin_change();
                        state.map.roads.remove(ri);
                        // Every link pointing at `ri` (or past it) would
                        // now dangle on the wrong road: drop + renumber.
                        shift_links_after_road_removed(&mut state.map.roads, ri);
                        state.selected_road = None;
                        state.selected_point = None;
                        state.snap_target = None;
                        state.status = format!("Deleted road {ri} (connections remapped)");
                        state.touch_road(None);
                    } else if touched {
                        state.touch_road(None);
                    } else if renamed {
                        state.unsaved_changes = true;
                    }
                    });
                ui.separator();
            }

            // --- props: placed decor sprites ---
            if state.tool == EditorTool::Props {
                ui.horizontal(|ui| {
                ui.heading(format!("Props ({})", state.map.props.len()));
                ui.small("New props stamp here · edit the selected prop below");
                });
            // Prop picker straight from the catalog (`data/props.xml` — new
            // rows show up here with zero code changes). Each row names its
            // collision so mappers see what blocks before stamping.
            ui.horizontal_wrapped(|ui| {
                ui.label("Kind:");
                match catalog.as_ref() {
                    Some(catalog) if !catalog.is_empty() => {
                        for def in &catalog.entries {
                            let blocks = match (def.blocks_vehicle, def.blocks_walk) {
                                (true, true) => "blocks car+foot",
                                (true, false) => "blocks car",
                                (false, true) => "blocks foot",
                                _ => "decor",
                            };
                            if ui
                                .selectable_label(
                                    state.active_prop == def.id,
                                    &def.label,
                                )
                                .on_hover_text(format!(
                                    "Stamp '{}' with the Props tool (4) — {}",
                                    def.id, blocks
                                ))
                                .clicked()
                            {
                                state.active_prop = def.id.clone();
                            }
                        }
                    }
                    _ => {
                        ui.small("(prop catalog loading…)");
                    }
                }
                });
                ui.separator();
            }

            // --- terrain: ground base + paint palette ---
            if state.tool == EditorTool::Paint {
                ui.horizontal(|ui| {
                ui.heading(format!("Terrain ({})", state.map.terrains.len()));
                if ui.small_button("+ New terrain").clicked() {
                    state.begin_change();
                    let i = state.map.terrains.len();
                    // New entries copy the ground color at the road layer:
                    // visible immediately, never a surprise.
                    let ground = state.map.ground_color;
                    state.map.terrains.push(TerrainDef::new(
                        format!("terrain_{}", i + 1),
                        ground,
                        crate::map_data::DEFAULT_TERRAIN_LAYER,
                    ));
                    state.active_terrain = Some(i);
                    state.touch_layer(MapLayer::Terrain);
                }
                });
            ui.horizontal(|ui| {
                ui.label("Ground");
                let mut g = state.map.ground_color;
                // Reborrow dance: the picker mutates a copy, the map updates
                // only on real change (one generation bump per edit step,
                // not per frame).
                if ui.color_edit_button_srgb(&mut g).changed() {
                    state.map.ground_color = g;
                    state.touch();
                }
                ui.small("(base color under everything)");
                });
            egui::ScrollArea::vertical()
                .id_salt("mtt_editor_terrains")
                .max_height(180.0)
                .show(ui, |ui| {
                    let active_id = active_terrain_def(&state.map, state.active_terrain)
                        .map(|t| t.name.clone());
                    let mut pick: Option<usize> = None;
                    let mut delete_terrain: Option<usize> = None;
                    // Dab counts up front: the loop below holds a mutable
                    // terrain borrow, so it can't query `state` per row.
                    let dab_counts: Vec<usize> = state
                        .map
                        .terrains
                        .iter()
                        .map(|t| state.map.terrain_dab_count(&t.name))
                        .collect();
                    // Renames re-link dabs by name (applied after the loop —
                    // the loop already holds a terrain borrow).
                    let mut rename: Option<(String, String)> = None;
                    let mut touched = false;
                    for (ti, terrain) in state.map.terrains.iter_mut().enumerate() {
                        let active = active_id.as_deref() == Some(terrain.name.as_str());
                        ui.horizontal(|ui| {
                            // Swatch doubles as the click target: painting
                            // uses the active entry, so picking must be one
                            // obvious click.
                            let mut sw = terrain.color;
                            if ui.color_edit_button_srgb(&mut sw).changed() {
                                terrain.color = sw;
                                touched = true;
                            }
                            if ui
                                .selectable_label(
                                    active,
                                    format!(
                                        "{} ({} dabs){}",
                                        terrain.name,
                                        dab_counts.get(ti).copied().unwrap_or(0),
                                        if active { " ●" } else { "" },
                                    ),
                                )
                                .on_hover_text("Click to paint with this terrain")
                                .clicked()
                            {
                                pick = Some(ti);
                            }
                            if ui
                                .small_button("🗑")
                                .on_hover_text("Delete this terrain (its dabs hide until the name returns)")
                                .clicked()
                            {
                                delete_terrain = Some(ti);
                            }
                        });
                        if active {
                            ui.horizontal(|ui| {
                                ui.label("name");
                                let old_name = terrain.name.clone();
                                if ui.text_edit_singleline(&mut terrain.name).changed() {
                                    // Keep the paint linked: dabs follow the
                                    // rename instead of orphaning mid-typing.
                                    rename = Some((old_name, terrain.name.clone()));
                                    touched = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("layer")
                                    .on_hover_text("Sprite Z of the paint. Below roads (~0.25) tints the ground; above paints over them.");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut terrain.layer)
                                            .speed(0.05)
                                            .range(-1.0..=5.0),
                                    )
                                    .changed()
                                {
                                    touched = true;
                                }
                                ui.small(format!("(roads ~{:.2})", crate::roads::ROAD_Z));
                            });
                        }
                    }
                    if let Some(ti) = pick {
                        state.active_terrain = Some(ti);
                    }
                    if let Some((old, new)) = rename {
                        for dab in state.map.dabs.iter_mut() {
                            if dab.terrain == old {
                                dab.terrain = new.clone();
                            }
                        }
                    }
                    if let Some(ti) = delete_terrain {
                        state.begin_change();
                        state.map.terrains.remove(ti);
                        state.active_terrain = None;
                        state.status = format!("Deleted terrain {ti} (its dabs are hidden, not lost)");
                        state.touch_layer(MapLayer::Terrain);
                    } else if touched {
                        // Palette color/layer/name edits refresh the preview
                        // + unsaved flag without an undo snapshot per tick
                        // (structural ops snapshot; continuous drags don't).
                        state.touch_layer(MapLayer::Terrain);
                    }
                    });
                ui.separator();
            }

            // --- selected point: precise numeric nudge ---
            if state.tool == EditorTool::Select {
                if let (Some(ri), Some(pi)) = (state.selected_road, state.selected_point) {
                let point_ok = state
                    .map
                    .roads
                    .get(ri)
                    .and_then(|r| r.points.get(pi))
                    .is_some();
                if point_ok {
                    // Deferred like the road list: borrow the point for the
                    // widgets, apply structural ops afterwards.
                    let mut nudge_touched = false;
                    let mut delete_point = false;
                    let road_name = state.map.roads[ri].name.clone();
                    // Stash the pre-gesture value while idle so the first
                    // changed frame can snapshot a true "before" for undo
                    // (egui mutates in place — snapshotting after `changed`
                    // would store the already-moved point).
                    if !*nudge_active {
                        *nudge_pre = Some((ri, pi, state.map.roads[ri].points[pi]));
                    }
                    ui.horizontal(|ui| {
                        ui.label(format!("Point {pi} of '{road_name}'"));
                        let pt = &mut state.map.roads[ri].points[pi];
                        if ui.add(egui::DragValue::new(&mut pt.x).speed(5.0).prefix("x ")).changed() {
                            nudge_touched = true;
                        }
                        if ui.add(egui::DragValue::new(&mut pt.y).speed(5.0).prefix("y ")).changed() {
                            nudge_touched = true;
                        }
                        if ui.small_button("Delete (Del)").clicked() {
                            delete_point = true;
                        }
                    });
                    // One undo snapshot per nudge gesture (first changed
                    // frame), then flag-only updates while it keeps moving.
                    if nudge_touched {
                        if !*nudge_active {
                            // Repair the snapshot: begin_change clones the
                            // already-mutated map, so restore the stashed
                            // pre-drag point inside it.
                            if let Some((sri, spi, old)) = *nudge_pre {
                                state.begin_change();
                                if let Some(snap) = state.history.last_mut() {
                                    if let Some(r) = snap.roads.get_mut(sri) {
                                        if let Some(p) = r.points.get_mut(spi) {
                                            *p = old;
                                        }
                                    }
                                }
                            } else {
                                state.begin_change();
                            }
                            *nudge_active = true;
                        }
                        state.touch_layer(MapLayer::Terrain);
                    } else {
                        *nudge_active = false;
                    }
                    if delete_point {
                        state.begin_change();
                        state.map.roads[ri].points.remove(pi);
                        state.selected_point = None;
                        state.touch_road(None);
                    }
                    ui.separator();
                }
                }
            }

            // --- selected prop: precise transform nudge ---
            if matches!(state.tool, EditorTool::Select | EditorTool::Props) {
                if let Some(pi) = state.selected_prop {
                if state.map.props.get(pi).is_some() {
                    // Deferred like the point nudge: borrow the prop for the
                    // widgets, apply structural ops afterwards.
                    let mut prop_touched = false;
                    let mut delete_prop = false;
                    let prop_kind = state.map.props[pi].kind.clone();
                    // Stash the pre-gesture value while idle so the first
                    // changed frame can snapshot a true "before" for undo.
                    if !*prop_nudge_active {
                        *prop_nudge_pre =
                            state.map.props.get(pi).map(|p| (pi, p.clone()));
                    }
                    ui.horizontal(|ui| {
                        ui.label(format!("Prop '{prop_kind}'"));
                        let prop = &mut state.map.props[pi];
                        if ui.add(egui::DragValue::new(&mut prop.pos.x).speed(5.0).prefix("x ")).changed() {
                            prop_touched = true;
                        }
                        if ui.add(egui::DragValue::new(&mut prop.pos.y).speed(5.0).prefix("y ")).changed() {
                            prop_touched = true;
                        }
                        if ui.small_button("Delete (Del)").clicked() {
                            delete_prop = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        let prop = &mut state.map.props[pi];
                        ui.label("size");
                        if ui.add(egui::Slider::new(&mut prop.scale, 0.2..=4.0).show_value(true)).changed() {
                            prop.scale = prop.scale.clamp(0.2, 4.0);
                            prop_touched = true;
                        }
                        let mut deg = prop.rotation.to_degrees();
                        ui.label("angle");
                        if ui.add(egui::Slider::new(&mut deg, -180.0..=180.0).suffix("°")).changed() {
                            prop.rotation = deg.to_radians();
                            prop_touched = true;
                        }
                    });
                    // One undo snapshot per nudge gesture (first changed
                    // frame), then flag-only updates while it keeps moving.
                    if prop_touched {
                        if !*prop_nudge_active {
                            // Repair the snapshot: begin_change clones the
                            // already-mutated map, so restore the stashed
                            // pre-drag prop inside it.
                            if let Some((spi, old)) = prop_nudge_pre.clone() {
                                state.begin_change();
                                if let Some(snap) = state.history.last_mut() {
                                    if let Some(p) = snap.props.get_mut(spi) {
                                        *p = old;
                                    }
                                }
                            } else {
                                state.begin_change();
                            }
                            *prop_nudge_active = true;
                        }
                        state.touch_layer(MapLayer::Props);
                    } else {
                        *prop_nudge_active = false;
                    }
                    if delete_prop {
                        state.begin_change();
                        state.map.props.remove(pi);
                        state.selected_prop = None;
                        state.touch_layer(MapLayer::Props);
                    }
                    ui.separator();
                }
            }
            }

            // --- save / load ---
            egui::CollapsingHeader::new("Map file & save")
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("data/maps/");
                        ui.text_edit_singleline(&mut state.file_name);
                    });
                    ui.horizontal(|ui| {
                        if ui.button("💾 Save").on_hover_text("Save (Ctrl+S)").clicked() {
                            state.status = save_map(&mut state);
                        }
                        if ui.button("📂 Load").clicked() {
                            load_map(&mut state);
                        }
                        // Saving under another name keeps the map but does
                        // not change the driven world until set active.
                        if !is_default_file
                            && ui
                                .small_button("Set active")
                                .on_hover_text(
                                    "Copy this map to default.xml so it is driven next time",
                                )
                                .clicked()
                        {
                            state.status = save_copy_as_default(&mut state);
                        }
                        if state.clear_armed {
                            if ui
                                .small_button(
                                    egui::RichText::new("Sure? Clear map")
                                        .color(egui::Color32::RED),
                                )
                                .clicked()
                            {
                                state.begin_change();
                                state.map = MapData::new(sanitized_stem(&state.file_name));
                                state.selected_road = None;
                                state.selected_point = None;
                                state.selected_prop = None;
                                state.selected_delivery_location = None;
                                state.status =
                                    "Cleared (unsaved — Save to keep it).".to_string();
                                state.touch_all();
                            }
                        } else if ui.small_button("Clear map").clicked() {
                            state.clear_armed = true;
                            state.status =
                                "Clear the whole map? Click \"Sure?\" to confirm.".to_string();
                        }
                    });
                    if !is_default_file {
                        ui.small(
                            egui::RichText::new(
                                "Only default.xml is driven + hot-reloaded; use Set active.",
                            )
                            .weak(),
                        );
                    }
                    let files = list_map_files();
                    if !files.is_empty() {
                        ui.small("Saved maps:");
                        egui::ScrollArea::vertical()
                            .id_salt("mtt_editor_maps")
                            .max_height(90.0)
                            .show(ui, |ui| {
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
                });
            if !state.status.is_empty() {
                ui.small(egui::RichText::new(&state.status).weak());
            }
            ui.small(format!(
                "{} roads · {} terrains · {} props · {} locations",
                state.map.roads.len(),
                state.map.terrains.len(),
                state.map.prop_count(),
                state.map.delivery_location_count(),
            ));
            match state.cursor_world {
                Some(c) => {
                    ui.small(format!("cursor x {:+.0} y {:+.0}", c.x, c.y));
                }
                None => {
                    ui.small("cursor —");
                }
            }
            egui::CollapsingHeader::new("Controls")
                .default_open(false)
                .show(ui, |ui| {
                    ui.small("WASD/arrows pan · wheel zooms at cursor (sizes brush in Paint; Ctrl+wheel zooms) · middle/right-drag pans");
                    ui.small("Ctrl+S save · Ctrl+Z undo · Del deletes · 1 Select · 2 Draw · 3 Paint · 4 Props · 5 Jobs · P closes");
                });
        });
}

// Number-key tool shortcuts (`1` select, `2` draw, `3` paint, `4` props).
// Typing in a text field wins over shortcuts, same rule as the `P` toggle
// above.
fn editor_tool_keys_system(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<EditorMode>,
    mut state: ResMut<EditorState>,
    mut contexts: EguiContexts,
) {
    if !mode.active {
        return;
    }
    if !keys.just_pressed(KeyCode::Digit1)
        && !keys.just_pressed(KeyCode::Digit2)
        && !keys.just_pressed(KeyCode::Digit3)
        && !keys.just_pressed(KeyCode::Digit4)
        && !keys.just_pressed(KeyCode::Digit5)
    {
        return;
    }
    if crate::input::typing_in_text_field(&mut contexts) {
        return;
    }
    if keys.just_pressed(KeyCode::Digit1) {
        state.tool = EditorTool::Select;
    } else if keys.just_pressed(KeyCode::Digit2) {
        state.tool = EditorTool::Draw;
    } else if keys.just_pressed(KeyCode::Digit3) {
        state.tool = EditorTool::Paint;
    } else if keys.just_pressed(KeyCode::Digit4) {
        state.tool = EditorTool::Props;
    } else {
        state.tool = EditorTool::DeliveryLocations;
    }
}

// Save the working map under `data/maps/<file_name>` (sanitized to a bare
// file name so the editor can never write outside the maps dir). The live
// preview already shows the working map, so no restamp is needed — but the
// modification time is recorded so hot reload doesn't redundantly restamp
// on close.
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
            state.clear_armed = false;
            let live = if sanitized_file_name(&state.file_name) == crate::map_data::DEFAULT_MAP_FILE
            {
                "Live on close: driving restamps default.xml when you leave the editor."
            } else {
                "Tip: only default.xml is driven — use Set active to drive this map."
            };
            format!(
                "Saved {} ({} roads, {} points, {} dabs, {} props, {} delivery locations). {live}",
                path.display(),
                map.roads.len(),
                map.point_count(),
                map.dab_count(),
                map.prop_count(),
                map.delivery_location_count(),
            )
        }
        Err(e) => format!("Save failed: {e}"),
    }
}

// Copy the working map over `data/maps/default.xml` so it becomes the
// driven + hot-reloaded world (and what loads next launch). The edited
// file stays selected — default.xml is just the published copy.
fn save_copy_as_default(state: &mut EditorState) -> String {
    let Some(dir) = crate::map_data::discover_maps_dir() else {
        return "No data/maps/ dir found.".to_string();
    };
    let mut map = state.map.clone();
    map.name = "default".to_string();
    let path = dir.join(crate::map_data::DEFAULT_MAP_FILE);
    match map.save_to_file(&path) {
        Ok(()) => {
            if let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                state.last_modified = Some(modified);
            }
            state.unsaved_changes = false;
            state.clear_armed = false;
            format!(
                "Set active: copied {} roads + {} dabs + {} props + {} delivery locations to default.xml — driving restamps it on close.",
                map.roads.len(),
                map.dab_count(),
                map.prop_count(),
                map.delivery_location_count(),
            )
        }
        Err(e) => format!("Set active failed: {e}"),
    }
}

// Load `data/maps/<file_name>` into the working map (missing/corrupt file
// = status message, never a wiped workspace — the current map is kept).
// Undoable: the replaced map is pushed to history first.
fn load_map(state: &mut EditorState) {
    let Some(dir) = crate::map_data::discover_maps_dir() else {
        state.status = "No data/maps/ dir found.".to_string();
        return;
    };
    let path = dir.join(sanitized_file_name(&state.file_name));
    match MapData::load_from_file(&path) {
        Ok(map) => {
            state.begin_change();
            state.status = format!(
                "Loaded {} ({} roads, {} points, {} dabs, {} props, {} delivery locations)",
                path.display(),
                map.roads.len(),
                map.point_count(),
                map.dab_count(),
                map.prop_count(),
                map.delivery_location_count(),
            );
            state.map = map;
            state.selected_road = None;
            state.selected_point = None;
            state.selected_prop = None;
            state.selected_delivery_location = None;
            state.active_terrain = None;
            state.snap_target = None;
            state.drag_origin = None;
            // Undo restores the pre-load work (the snapshot pushed above is
            // kept on purpose).
            if let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                state.last_modified = Some(modified);
            }
            state.unsaved_changes = false;
            state.clear_armed = false;
            state.touch_all();
        }
        Err(e) => {
            state.status = format!("Load failed: {e}");
        }
    }
}

// Bare file name only (letters, digits, `_`, `-`, one `.xml` suffix) — the
// editor must never escape `data/maps/` no matter what is typed.
fn sanitized_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let base = base.strip_suffix(".xml").unwrap_or(base);
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let stem = if clean.is_empty() {
        "map".to_string()
    } else {
        clean
    };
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
        let mut map = MapData::new("m");
        map.roads = vec![
            MapRoad {
                name: "a".to_string(),
                closed: false,
                kind: RoadKind::Sealed,
                points: vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)],
                links: Vec::new(),
            },
            MapRoad {
                name: "b".to_string(),
                closed: true,
                kind: RoadKind::Gravel,
                points: vec![Vec2::new(500.0, 500.0)],
                links: Vec::new(),
            },
        ];
        map
    }

    #[test]
    fn nearest_point_picks_within_radius() {
        let map = two_road_map();
        assert_eq!(nearest_point(&map, Vec2::new(3.0, 4.0), 10.0), Some((0, 0)));
        assert_eq!(
            nearest_point(&map, Vec2::new(500.0, 505.0), 10.0),
            Some((1, 0))
        );
        // Too far away grabs nothing.
        assert_eq!(nearest_point(&map, Vec2::new(300.0, 300.0), 10.0), None);
    }

    // Two stampable roads, far enough apart to never interfere.
    fn connectable_map() -> MapData {
        let mut map = MapData::new("m");
        // Road "a": horizontal, ends at (0, 0) and (200, 0).
        map.roads.push(MapRoad {
            name: "a".to_string(),
            closed: false,
            kind: RoadKind::Sealed,
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(200.0, 0.0)],
            links: Vec::new(),
        });
        // Road "b": vertical at x=300, spanning y −100..100.
        map.roads.push(MapRoad {
            name: "b".to_string(),
            closed: false,
            kind: RoadKind::Gravel,
            points: vec![Vec2::new(300.0, -100.0), Vec2::new(300.0, 100.0)],
            links: Vec::new(),
        });
        map
    }

    #[test]
    fn nearest_spline_point_finds_the_line_not_just_points() {
        let map = connectable_map();
        // Half-way along road b's line (a real intersection position — no
        // control point lives here).
        let hit = nearest_spline_point(&map, Vec2::new(312.0, 0.0), 20.0, 0);
        assert_eq!(hit, Some((1, Vec2::new(300.0, 0.0))));
        // The dragged road itself is skipped: road a's own line near itself
        // never returns road 0.
        assert_eq!(
            nearest_spline_point(&map, Vec2::new(312.0, 0.0), 20.0, 1),
            None
        );
        // Too far from every line: nothing.
        assert_eq!(
            nearest_spline_point(&map, Vec2::new(312.0, 900.0), 20.0, 0),
            None
        );
    }

    #[test]
    fn connecting_welds_the_end_and_records_one_link() {
        let mut map = connectable_map();
        // Drag road a's end onto b's line at (300, 0).
        assert!(connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0)));
        assert_eq!(map.roads[0].points[1], Vec2::new(300.0, 0.0));
        assert_eq!(map.roads[0].links, vec![RoadLink { point: 1, other: 1 }]);
        // Re-targeting the same end replaces the link (one end connects to
        // the road it last landed on).
        let mut map2 = map.clone();
        map2.roads.push(MapRoad {
            name: "c".to_string(),
            closed: false,
            kind: RoadKind::Dirt,
            points: vec![Vec2::new(300.0, 400.0), Vec2::new(300.0, 300.0)],
            links: Vec::new(),
        });
        // Snap road a's end onto road c's end+2 region… c runs (300,400)→(300,300).
        assert!(connect_road_point(
            &mut map2,
            0,
            1,
            2,
            Vec2::new(300.0, 300.0)
        ));
        assert_eq!(map2.roads[0].links, vec![RoadLink { point: 1, other: 2 }]);
    }

    #[test]
    fn only_real_road_ends_connect() {
        let mut map = connectable_map();
        // Interior point of road a: no linker (index 1 is the end here, use
        // a three-point road to prove the rule).
        map.roads[0].points.push(Vec2::new(200.0, 200.0));
        map.roads[0].points.push(Vec2::new(200.0, 300.0));
        let grabbed = nearest_point(&map, Vec2::new(200.0, 200.0), 30.0);
        assert_eq!(grabbed, Some((0, 2))); // an interior point (not an end)
                                           // …so connecting via it must fail (only ends weld).
        assert!(!connect_road_point(
            &mut map,
            0,
            2,
            1,
            Vec2::new(300.0, 0.0)
        ));
        assert!(map.roads[0].links.is_empty());
        // A stub host (single point) refuses junctions.
        map.roads[1].points.remove(1);
        assert_eq!(map.roads[1].points.len(), 1);
        assert!(!connect_road_point(
            &mut map,
            0,
            0,
            1,
            Vec2::new(300.0, -100.0)
        ));
        // Self-connections are the Closed loop checkbox, never a link.
        assert!(!connect_road_point(&mut map, 0, 0, 0, Vec2::ZERO));
    }

    #[test]
    fn detaching_drops_exactly_that_ends_link() {
        let mut map = connectable_map();
        connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0));
        connect_road_point(&mut map, 0, 0, 1, Vec2::new(300.0, -100.0));
        assert!(detach_road_point(&mut map, 0, 1));
        assert_eq!(map.roads[0].links, vec![RoadLink { point: 0, other: 1 }]);
        // Detaching a bare end (no link) changes nothing.
        assert!(!detach_road_point(&mut map, 1, 0));
    }

    #[test]
    fn dragging_the_host_moves_welded_ends_to_it() {
        let mut map = connectable_map();
        connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0));
        // The user drags road b (the host) far to the right, then lets go.
        map.roads[1].points[0] = Vec2::new(420.0, -100.0);
        map.roads[1].points[1] = Vec2::new(420.0, 100.0);
        let moved = resnap_road_links(&mut map, 1);
        assert_eq!(moved, 1);
        // Road a's end re-welded onto b's new line (jumped +120 x).
        assert_eq!(map.roads[0].points[1], Vec2::new(420.0, 0.0));
        // The link itself is unchanged.
        assert_eq!(map.roads[0].links[0].other, 1);
    }

    #[test]
    fn ends_beyond_the_leash_stop_following() {
        let mut map = connectable_map();
        connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0));
        // User teleports road b far off across the map in one drag.
        map.roads[1].points[0] = Vec2::new(3000.0, -100.0);
        map.roads[1].points[1] = Vec2::new(3000.0, 100.0);
        assert_eq!(resnap_road_links(&mut map, 1), 0);
        // Nothing was yanked: road a's end stays where it was.
        assert_eq!(map.roads[0].points[1], Vec2::new(300.0, 0.0));
        // The link stays too (the graph builder ignores drifted links).
        assert_eq!(map.roads[0].links[0].other, 1);
    }

    #[test]
    fn releasing_a_dragged_end_applies_the_snap_or_breaks_it() {
        // Snap: finish with a target → welded + status.
        let mut state = EditorState::default();
        state.map = connectable_map();
        state.selected_road = Some(0);
        state.selected_point = Some(1);
        state.snap_target = Some((1, Vec2::new(300.0, 0.0)));
        let msg = finish_point_drag(&mut state).expect("connects");
        assert!(msg.contains("'a' connected to 'b'"), "msg: {msg}");
        assert_eq!(state.map.roads[0].points[1], Vec2::new(300.0, 0.0));

        // Detach: the SAME end released into open air breaks the link.
        state.snap_target = None;
        let msg = finish_point_drag(&mut state).expect("detaches");
        assert!(msg.contains("disconnected"), "msg: {msg}");
        assert!(state.map.roads[0].links.is_empty());

        // Nothing happened: bare drag of an unconnected end is silent.
        state.snap_target = None;
        assert_eq!(finish_point_drag(&mut state), None);
    }

    #[test]
    fn deleting_a_point_drops_its_link_and_shifts_later_ones() {
        let mut map = connectable_map();
        // Grow road "a" and weld BOTH its ends onto road "b".
        map.roads[0].points.push(Vec2::new(200.0, 200.0)); // new end at index 2
        connect_road_point(&mut map, 0, 0, 1, Vec2::new(300.0, -100.0));
        connect_road_point(&mut map, 0, 2, 1, Vec2::new(300.0, 100.0));
        assert_eq!(
            map.roads[0].links,
            vec![
                RoadLink { point: 0, other: 1 },
                RoadLink { point: 2, other: 1 },
            ]
        );
        // The user Del-etes the middle point (index 1): the editor then
        // shifts the road's links — the end link renumbers 2 → 1, which is
        // the new last index.
        map.roads[0].points.remove(1);
        shift_point_links(&mut map.roads[0], 1);
        assert_eq!(
            map.roads[0].links,
            vec![
                RoadLink { point: 0, other: 1 },
                RoadLink { point: 1, other: 1 },
            ]
        );
    }

    #[test]
    fn a_bare_click_on_a_road_end_changes_nothing() {
        let mut state = EditorState::default();
        let mut map = connectable_map();
        connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0));
        state.map = map;
        state.selected_road = Some(0);
        state.selected_point = Some(1);
        // The end was grabbed and released where it already sat: no disconnect.
        state.drag_origin = Some(Vec2::new(300.0, 0.0));
        state.snap_target = None;
        assert_eq!(finish_point_drag(&mut state), None);
        assert_eq!(
            state.map.roads[0].links,
            vec![RoadLink { point: 1, other: 1 }]
        );

        // ...but the SAME end, actually dragged away into open air (origin
        // differs), releases the connection.
        state.map.roads[0].points[1] = Vec2::new(320.0, 40.0);
        state.drag_origin = Some(Vec2::new(300.0, 0.0));
        let msg = finish_point_drag(&mut state).expect("detaches");
        assert!(msg.contains("disconnected"), "msg: {msg}");
        assert!(state.map.roads[0].links.is_empty());
    }

    #[test]
    fn reconnecting_the_same_host_at_the_same_spot_is_a_noop() {
        let mut map = connectable_map();
        assert!(connect_road_point(&mut map, 0, 1, 1, Vec2::new(300.0, 0.0)));
        // Held click, same weld again: false (nothing changed), no dupes.
        assert!(!connect_road_point(
            &mut map,
            0,
            1,
            1,
            Vec2::new(300.0, 0.0)
        ));
        assert_eq!(map.roads[0].links.iter().count(), 1);
    }

    #[test]
    fn the_preview_only_restamps_when_its_layer_changed() {
        // Regression: the preview used to re-stamp EVERY frame (the
        // `active` flag was never set), which spawned ~10k entities per
        // frame and dropped the game to 4 FPS in the editor.
        let mut stamps = PreviewStamps::default();
        // The editor just opened: every layer is stamped.
        assert!(stamps.roads_need_restamp(0));
        assert!(stamps.terrain_need_restamp(0));
        assert!(stamps.props_need_restamp(0));

        // First stamp done — the preview owns the layers now.
        stamps.active = true;
        stamps.roads = 0;
        stamps.terrain = 0;
        stamps.props = 0;
        assert!(!stamps.roads_need_restamp(0));
        assert!(!stamps.terrain_need_restamp(0));
        assert!(!stamps.props_need_restamp(0));

        // A changed revision re-stamps that layer only.
        assert!(stamps.roads_need_restamp(1));
        assert!(!stamps.terrain_need_restamp(0));
        assert!(!stamps.props_need_restamp(0));
    }

    #[test]
    fn keyboard_zoom_steps_in_and_out() {
        // One frame at 60 Hz each way: in shrinks the scale (closer), out
        // grows it, by the same exponential bite.
        let dt = 1.0 / 60.0;
        let closer = keyboard_zoom_step(1.0, true, dt);
        let farther = keyboard_zoom_step(1.0, false, dt);
        assert!(closer < 1.0, "never zoomed in: {closer}");
        assert!(farther > 1.0, "never zoomed out: {farther}");
        assert!(
            (closer * farther - 1.0).abs() < 1e-5,
            "in/out should mirror: {closer} vs {farther}"
        );
        // Holding the keys glides: a full second moves a lot further than
        // one frame.
        let held = keyboard_zoom_step(1.0, true, 1.0);
        assert!(held < closer, "holding should keep zooming: {held}");
    }

    #[test]
    fn keyboard_zoom_clamps_and_noops() {
        // Same walls as the wheel (0.1..8.0) — keys can never lose the map.
        assert_eq!(keyboard_zoom_step(0.05, true, 1.0), 0.1);
        assert_eq!(keyboard_zoom_step(50.0, false, 1.0), 8.0);
        // Zero dt still clamps a stray scale instead of passing it through.
        assert_eq!(keyboard_zoom_step(50.0, true, 0.0), 8.0);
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
    fn editor_opens_where_the_players_are() {
        // The editor must start at the couch's shared centre, not at the
        // map's geometric centroid (which is usually far away).
        let players = vec![Vec2::new(100.0, 200.0), Vec2::new(300.0, 200.0)];
        assert_eq!(
            editor_focus(&players, &two_road_map()),
            Vec2::new(200.0, 200.0)
        );
    }

    #[test]
    fn wheel_zoom_steps_gently_in_both_directions() {
        // One notch out is a gentle ~13% wider view (the old formula
        // jumped 3x and slammed the zoom to its maximum).
        let out = wheel_zoom_step(1.0, -1.0);
        assert!((out - 1.1275).abs() < 0.001, "one notch out: {out}");
        let inward = wheel_zoom_step(1.0, 1.0);
        assert!((inward - 0.8869).abs() < 0.001, "one notch in: {inward}");
    }

    #[test]
    fn zooming_out_and_back_returns_to_the_start() {
        // The regression: zoom out, then zoom back in, and the scale must
        // come back (it used to clamp at the maximum and stay there).
        let mut scale = 1.0;
        for _ in 0..5 {
            scale = wheel_zoom_step(scale, -1.0);
        }
        assert!(scale > 1.5, "should have zoomed out: {scale}");
        for _ in 0..5 {
            scale = wheel_zoom_step(scale, 1.0);
        }
        assert!((scale - 1.0).abs() < 0.001, "did not come back: {scale}");
    }

    #[test]
    fn wheel_zoom_stays_inside_its_limits() {
        assert!(wheel_zoom_step(8.0, -1.0) <= 8.0);
        assert!(wheel_zoom_step(0.1, 1.0) >= 0.1);
        // A garbage wheel delta must not produce a broken scale.
        assert!(wheel_zoom_step(1.0, 0.0).is_finite());
        assert!(wheel_zoom_step(1.0, f32::NAN).is_finite());
    }

    #[test]
    fn editor_falls_back_to_the_map_when_nobody_is_around() {
        assert_eq!(
            editor_focus(&[], &two_road_map()),
            map_centroid(&two_road_map())
        );
    }

    #[test]
    fn file_names_cannot_escape_maps_dir() {
        assert_eq!(sanitize_for_test("../../secret"), "secret.xml");
        assert_eq!(sanitize_for_test("C:\\evil\\x.xml"), "x.xml");
        assert_eq!(sanitize_for_test("my town!"), "mytown.xml");
        assert_eq!(sanitize_for_test(""), "map.xml");
        assert_eq!(sanitize_for_test("ring.xml"), "ring.xml");
    }

    #[test]
    fn touch_bumps_generation_and_flags_unsaved() {
        let mut s = EditorState::default();
        assert_eq!(s.generation, 0);
        assert!(!s.unsaved_changes);
        s.touch();
        assert_eq!(s.generation, 1);
        assert!(s.unsaved_changes);
    }

    #[test]
    fn touching_one_layer_leaves_the_others_alone() {
        // The editor lag fix: a prop change must NOT re-stamp the road
        // tiles (thousands of sprites) — each layer has its own revision.
        let mut s = EditorState::default();
        s.touch_layer(MapLayer::Props);
        assert_eq!(s.props_revision, 1);
        assert_eq!(s.roads_revision, 0);
        assert_eq!(s.terrain_revision, 0);
        assert_eq!(s.locations_revision, 0);
        assert_eq!(s.generation, 1);

        // A road drag marks only that road as stale.
        s.touch_road(Some(2));
        assert_eq!(s.roads_revision, 1);
        assert_eq!(s.dirty_road, Some(2));
        assert_eq!(s.props_revision, 1, "props must stay untouched");

        // Everything changed (a map load) re-stamps every layer.
        s.touch_all();
        assert_eq!(s.roads_revision, 2);
        assert_eq!(s.terrain_revision, 1);
        assert_eq!(s.props_revision, 2);
        assert_eq!(s.locations_revision, 1);
        assert_eq!(s.dirty_road, None);
    }

    #[test]
    fn undo_restores_pre_change_map() {
        let mut s = EditorState::default();
        s.map = two_road_map();
        s.begin_change();
        s.map.roads.pop();
        s.touch();
        assert_eq!(s.map.roads.len(), 1);
        assert!(s.undo());
        assert_eq!(s.map, two_road_map());
        // Empty stack: nothing left to undo.
        assert!(!s.undo());
    }

    #[test]
    fn undo_clamps_dangling_selection() {
        let mut s = EditorState::default();
        s.map = two_road_map();
        // Select a road that only exists AFTER the change, then undo:
        // the restored map is shorter, so the selection must drop.
        s.begin_change();
        s.map.roads.push(MapRoad::new("c"));
        s.selected_road = Some(2);
        s.selected_point = Some(0);
        s.touch();
        assert!(s.undo());
        assert_eq!(s.map, two_road_map());
        assert_eq!(s.selected_road, None);
        assert_eq!(s.selected_point, None);
    }

    #[test]
    fn undo_of_empty_map_clears_selection() {
        let mut s = EditorState::default();
        s.map = two_road_map();
        s.selected_road = Some(5); // already dangling
        s.selected_point = Some(0);
        s.begin_change();
        s.touch();
        assert!(s.undo());
        assert_eq!(s.selected_road, None);
        assert_eq!(s.selected_point, None);
    }

    #[test]
    fn history_is_capped() {
        let mut s = EditorState::default();
        for _ in 0..(EditorState::HISTORY_CAP + 10) {
            s.begin_change();
        }
        assert_eq!(s.history.len(), EditorState::HISTORY_CAP);
    }

    #[test]
    fn brush_radius_clamps_and_rejects_garbage() {
        assert_eq!(clamp_brush_radius(80.0), 80.0);
        assert_eq!(clamp_brush_radius(1.0), MIN_BRUSH_RADIUS);
        assert_eq!(clamp_brush_radius(5000.0), MAX_BRUSH_RADIUS);
        assert_eq!(clamp_brush_radius(f32::NAN), DEFAULT_BRUSH_RADIUS);
        assert_eq!(clamp_brush_radius(f32::INFINITY), DEFAULT_BRUSH_RADIUS);
    }

    #[test]
    fn palette_resolves_explicit_then_first_then_none() {
        let map = MapData::new("m");
        assert_eq!(map.terrains.len(), 2);
        // Explicit hit.
        assert_eq!(
            active_terrain_def(&map, Some(1)).map(|t| t.name.as_str()),
            Some("dirt")
        );
        // Out-of-range falls back to entry 0 (never a dead brush).
        assert_eq!(
            active_terrain_def(&map, Some(99)).map(|t| t.name.as_str()),
            Some("grass")
        );
        assert_eq!(
            active_terrain_def(&map, None).map(|t| t.name.as_str()),
            Some("grass")
        );
        // Empty palette: no brush.
        let mut empty = MapData::new("e");
        empty.terrains.clear();
        assert!(active_terrain_def(&empty, None).is_none());
        assert!(active_terrain_def(&empty, Some(0)).is_none());
    }

    #[test]
    fn stroke_points_space_a_solid_trail() {
        // 100 px drag at ~30 px spacing: dabs at 30/60/90 (+100 endpoint
        // only when it lands on the grid — here 100/30 floors to 3).
        let pts = stroke_points(Vec2::ZERO, Vec2::new(100.0, 0.0), 30.0);
        assert_eq!(pts.len(), 3);
        assert!((pts[0].x - 30.0).abs() < 1e-4);
        assert!((pts[2].x - 90.0).abs() < 1e-4);
        // Zero-length drag stamps nothing (the press already stamped one).
        assert!(stroke_points(Vec2::ZERO, Vec2::ZERO, 30.0).is_empty());
        // Short hop below one spacing: nothing yet (accumulates).
        assert!(stroke_points(Vec2::ZERO, Vec2::new(5.0, 0.0), 30.0).is_empty());
    }

    #[test]
    fn nearest_prop_picks_within_radius() {
        let mut map = MapData::new("m");
        map.props = vec![
            MapProp::new("tree_medium_1", Vec2::new(0.0, 0.0)),
            MapProp::new("bush_medium_1", Vec2::new(500.0, 500.0)),
        ];
        assert_eq!(nearest_prop(&map, Vec2::new(3.0, 4.0), 10.0), Some(0));
        assert_eq!(nearest_prop(&map, Vec2::new(500.0, 505.0), 10.0), Some(1));
        // Too far away grabs nothing.
        assert_eq!(nearest_prop(&map, Vec2::new(300.0, 300.0), 10.0), None);
        // Nearest wins when several are in range.
        assert_eq!(nearest_prop(&map, Vec2::new(260.0, 260.0), 400.0), Some(1));
    }

    #[test]
    fn nearest_delivery_location_picks_within_radius() {
        let mut map = two_road_map();
        map.delivery_locations.push(DeliveryLocation::new(
            "yard",
            "Yard",
            DeliveryLocationKind::Pickup,
            Vec2::new(10.0, 10.0),
        ));
        map.delivery_locations.push(DeliveryLocation::new(
            "shop",
            "Shop",
            DeliveryLocationKind::Dropoff,
            Vec2::new(100.0, 100.0),
        ));
        assert_eq!(
            nearest_delivery_location(&map, Vec2::new(9.0, 12.0), 10.0),
            Some(0)
        );
        assert_eq!(
            nearest_delivery_location(&map, Vec2::new(500.0, 500.0), 10.0),
            None
        );
    }

    #[test]
    fn active_prop_falls_back_to_default_tree() {
        // Catalog-backed picker: known ids stick, unknown ones fall back to
        // the default tree (the stamp never lands dead).
        let catalog = crate::props::load_props_catalog();
        assert_eq!(active_prop_id(&catalog, "tree_medium_1"), "tree_medium_1");
        assert_eq!(
            active_prop_id(&catalog, "traffic_cone_small1"),
            "traffic_cone_small1"
        );
        assert_eq!(
            active_prop_id(&catalog, "mega_tree_9000"),
            DEFAULT_PROP_KIND
        );
        assert_eq!(active_prop_id(&catalog, ""), DEFAULT_PROP_KIND);
    }

    #[test]
    fn undo_clamps_dangling_prop_selection() {
        let mut s = EditorState::default();
        s.map.props.push(MapProp::new("tree_medium_1", Vec2::ZERO));
        s.begin_change();
        s.map.props.push(MapProp::new("bush_medium_1", Vec2::ONE));
        s.selected_prop = Some(1);
        s.touch();
        assert!(s.undo());
        assert_eq!(s.map.props.len(), 1);
        assert_eq!(s.selected_prop, None);
    }
}
