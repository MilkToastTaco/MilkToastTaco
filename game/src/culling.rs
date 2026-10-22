//! Distant object culling (`culling`).
//!
//! A big map stamps hundreds of road tiles, props and terrain dabs. Most
//! of them sit far outside the viewport at any moment, and every one of
//! them still costs the renderer a sprite to draw (and the lighting pass
//! a shadow caster to consider).
//!
//! This module hides whatever is past the **view distance** — a radius
//! around the camera — so only what you can actually see gets drawn. The
//! radius follows the camera zoom (a zoomed-out couch view keeps more
//! world in play), and the objects fade back in slightly *before* the
//! edge so a fast drive never flickers at the boundary.
//!
//! Culling never changes the world: collisions, the prop catalog and the
//! map data are untouched, so a hidden tree still blocks the truck. Only
//! the rendering is skipped (plus the shadow occluder, which would
//! otherwise leave a ghost blob floating in the dark).
//!
//! ## The Map Editor
//!
//! The editor draws the **whole map** (thousands of road tiles, terrain
//! dabs and props) at once, so it used to render every single one of them
//! every frame — the game dropped to a few FPS the moment the editor
//! opened. The editor's preview layers are culled too now, against the
//! **visible screen** instead of the view distance: what is on screen is
//! always drawn, what is off screen is not. Zoom out to see the whole map
//! and it slows down again — that is the honest cost of showing 10k
//! sprites at once.

use crate::props::PropTile;
use crate::roads::RoadTile;
use crate::terrain::TerrainTile;
use bevy::prelude::*;
use bevy_firefly::prelude::Occluder2d;

// Default view distance in world units (pixels) at the normal camera zoom.
pub const DEFAULT_LOD_DISTANCE: f32 = 4000.0;
// Shortest view distance the slider allows (still a screen or two wide).
pub const MIN_LOD_DISTANCE: f32 = 800.0;
// Longest view distance (the whole starter map).
pub const MAX_LOD_DISTANCE: f32 = 30000.0;
// Objects are shown again once they are this far inside the radius
// (hysteresis — without it, objects on the boundary flicker on and off).
pub const CULL_HYSTERESIS: f32 = 0.9;
// How much bigger than the visible screen the editor's cull radius is.
// The margin keeps tiles from popping in at the very edge of the view.
pub const EDITOR_CULL_MARGIN: f32 = 1.25;

// The view-distance settings (edited in the `C` menu, saved with the rest
// of the user's setup).
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct CullingSettings {
    // Cull distant objects at all.
    pub enabled: bool,
    // Radius around the camera (world units at zoom 1) where world objects
    // keep rendering.
    pub lod_distance: f32,
}

impl Default for CullingSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            lod_distance: DEFAULT_LOD_DISTANCE,
        }
    }
}

impl CullingSettings {
    // Keep the value sane (a hand-edited file must not cull the whole map).
    pub fn normalize(&mut self) {
        if !self.lod_distance.is_finite() {
            self.lod_distance = DEFAULT_LOD_DISTANCE;
        }
        self.lod_distance = self.lod_distance.clamp(MIN_LOD_DISTANCE, MAX_LOD_DISTANCE);
    }
}

// What counts as a "distant object": the world layers that are stamped
// from the map file. Players, their vehicles, weapons and UI are not in
// here, so they are never culled.
//
// The editor's PREVIEW layers count too — they are the same road tiles /
// dabs / props, just stamped from the working map instead of the file.
// Leaving them out is what made the editor render the whole map at once.
type Cullable = Or<(
    With<RoadTile>,
    With<PropTile>,
    With<TerrainTile>,
    With<crate::map_editor::PreviewRoadTile>,
    With<crate::props::PreviewPropTile>,
    With<crate::terrain::PreviewTerrainTile>,
)>;

// Bevy plugin: owns the view-distance settings + the per-frame cull.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CullingPlugin;

impl Plugin for CullingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CullingSettings>()
            .add_systems(Update, cull_distant_objects_system);
    }
}

// Hide the world objects that are past the view distance, and show the
// ones that came back. The camera position + zoom decide the radius.
//
// The Map Editor is the odd one out: it draws the whole map at once, so
// it culls against the visible SCREEN instead of the view distance (see
// the module docs). Everything on screen stays drawn; everything off
// screen is skipped.
type CullableObjects<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static Transform, Option<&'static mut Visibility>, Option<&'static Occluder2d>),
    Cullable,
>;

fn cull_distant_objects_system(
    mut commands: Commands,
    settings: Res<CullingSettings>,
    camera: Query<(&Transform, &Projection), With<Camera>>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut objects: CullableObjects,
) {
    let Ok((camera, projection)) = camera.single() else {
        return;
    };
    let editor_active = editor.as_ref().is_some_and(|mode| mode.active);
    // The editor always culls (it is a "look at this part of the map"
    // mode); the game follows the view-distance setting.
    if !settings.enabled && !editor_active {
        return;
    }
    // The zoom stretches the visible area, so the radius has to stretch
    // with it (a zoomed-out couch view would otherwise cull the world it
    // is looking at).
    let (zoom, viewport_radius) = match projection {
        Projection::Orthographic(ortho) => (
            ortho.scale.max(0.05),
            // Half the diagonal of the visible world area: the closest a
            // screen corner can be to the camera.
            0.5 * ortho.area.size().length() * ortho.scale,
        ),
        _ => (1.0, 0.0),
    };
    let show_radius = cull_radius(
        settings.lod_distance,
        zoom,
        viewport_radius,
        editor_active,
    );
    let camera_pos = camera.translation.truncate();
    for (entity, transform, visibility, occluder) in &mut objects {
        let distance = transform.translation.truncate().distance(camera_pos);
        let visible = distance <= show_radius;
        let want = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        match visibility {
            Some(mut vis) => {
                if vis.set_if_neq(want) {
                    // A prop that just went out of view must stop casting
                    // shadows (a hidden sprite with a live occluder leaves
                    // a ghost blob in the dark). The lighting tagger puts
                    // the occluder back when the prop returns.
                    if want == Visibility::Hidden && occluder.is_some() {
                        commands.entity(entity).remove::<Occluder2d>();
                    }
                }
            }
            None => {
                // No visibility component yet — add one so the object
                // stops drawing.
                if want == Visibility::Hidden {
                    commands.entity(entity).insert(Visibility::Hidden);
                }
            }
        }
    }
}

/// The radius the culler draws up to.
///
/// - **Driving**: the view distance (scaled by the zoom), but never less
///   than what is on screen — a short view distance must not punch holes
///   in the view.
/// - **Map Editor**: the visible screen plus a margin. The editor draws
///   the whole map at once, so culling it to the screen keeps the frame
///   cheap without changing what the player sees (everything off screen
///   is off screen either way).
pub fn cull_radius(
    lod_distance: f32,
    zoom: f32,
    viewport_radius: f32,
    editor_active: bool,
) -> f32 {
    if editor_active {
        viewport_radius * EDITOR_CULL_MARGIN
    } else {
        (lod_distance * zoom * CULL_HYSTERESIS).max(viewport_radius)
    }
}

#[cfg(test)]
mod culling_tests {
    use super::*;

    #[test]
    fn view_distance_is_clamped_to_a_sane_range() {
        let mut settings = CullingSettings {
            lod_distance: f32::NAN,
            ..default()
        };
        settings.normalize();
        assert_eq!(settings.lod_distance, DEFAULT_LOD_DISTANCE);
        settings.lod_distance = 10.0;
        settings.normalize();
        assert_eq!(settings.lod_distance, MIN_LOD_DISTANCE);
        settings.lod_distance = 1_000_000.0;
        settings.normalize();
        assert_eq!(settings.lod_distance, MAX_LOD_DISTANCE);
    }

    #[test]
    fn defaults_keep_the_world_visible_but_bounded() {
        let settings = CullingSettings::default();
        assert!(settings.enabled);
        assert!(settings.lod_distance > MIN_LOD_DISTANCE);
        assert!(settings.lod_distance < MAX_LOD_DISTANCE);
    }

    #[test]
    fn hysteresis_keeps_the_boundary_stable() {
        // Objects just inside the radius stay visible, so a fast drive
        // never flickers objects in and out at the edge.
        assert!(CULL_HYSTERESIS < 1.0);
        assert!(CULL_HYSTERESIS > 0.5);
    }

    #[test]
    fn driving_culls_to_the_view_distance() {
        let radius = cull_radius(DEFAULT_LOD_DISTANCE, 1.0, 700.0, false);
        assert!((radius - DEFAULT_LOD_DISTANCE * CULL_HYSTERESIS).abs() < 1e-3);
    }

    #[test]
    fn the_view_never_punches_holes_in_the_screen() {
        // A tiny view distance must still leave what is on screen drawn.
        let viewport = 900.0;
        let radius = cull_radius(MIN_LOD_DISTANCE, 1.0, viewport, false);
        assert!(
            radius >= viewport,
            "the visible screen must never be culled: {radius} < {viewport}"
        );
    }

    #[test]
    fn the_editor_culls_to_the_screen() {
        // The editor draws the whole map at once, so it culls against the
        // visible screen (plus a margin) instead of the view distance.
        let viewport = 700.0;
        let radius = cull_radius(DEFAULT_LOD_DISTANCE, 1.0, viewport, true);
        assert!((radius - viewport * EDITOR_CULL_MARGIN).abs() < 1e-3);
        assert!(radius > viewport, "the margin keeps the edge covered");
    }

    #[test]
    fn distant_world_objects_stop_drawing() {
        // Headless round trip: a camera at the origin, one road tile next
        // to it and one far away. The near one stays visible, the far one
        // is hidden.
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_plugins(CullingPlugin);
        app.insert_resource(CullingSettings {
            enabled: true,
            lod_distance: 1000.0,
        });
        app.world_mut()
            .spawn((Camera2d, Transform::from_xyz(0.0, 0.0, 0.0)));
        let near = app
            .world_mut()
            .spawn((
                RoadTile,
                Transform::from_xyz(100.0, 0.0, 0.0),
                Visibility::Visible,
            ))
            .id();
        let far = app
            .world_mut()
            .spawn((
                RoadTile,
                Transform::from_xyz(5000.0, 0.0, 0.0),
                Visibility::Visible,
            ))
            .id();
        app.update();
        let visibility = |app: &mut App, entity: Entity| {
            *app.world()
                .get::<Visibility>(entity)
                .expect("visibility component")
        };
        assert_eq!(visibility(&mut app, near), Visibility::Visible);
        assert_eq!(visibility(&mut app, far), Visibility::Hidden);
    }
}
