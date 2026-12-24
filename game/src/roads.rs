//! Placeholder spline roads (`roads`).
//!
//! Tiles the 2-lane road texture along Catmull-Rom splines: the spline is
//! sampled into a dense polyline, walked by arc length, and one sprite is
//! stamped per tile length, rotated so the texture's road axis follows the
//! tangent.
//!
//! DELIBERATELY minimal — predefined roads will replace all of this, so:
//! - the splines are hardcoded below ([`demo_roads`]: one oval loop);
//! - no banking, no LOD, no culling;
//! - butt joints show a faint seam (the tile's top/bottom asphalt noise is
//!   not matched, and nothing blends it).
//!
//! Road-to-road intersections DO exist now, as editor metadata
//! ([`crate::map_data::RoadLink`], welded endpoints) used for future AI
//! traffic routing ([`crate::road_network`]) — the tiles themselves still
//! just stamp along each spline.
//!
//! Texture facts (`2D/world/textures/road/`
//! `2lane_narrow_sealed_road1_double_lines.png`, 1105×1461): the road band
//! is 201 px wide at x 608–808 (band center +155.5 px from image center),
//! runs the full tile height along image +Y, and sits on transparency — so
//! sprites load the whole file and are shifted so the *band*, not the image
//! center, sits on the spline. 201 px fits two ~80 px-wide vehicles.

use crate::map_data::RoadKind;
use crate::scene::resolve_assets_dir;
use bevy::prelude::*;
use std::f32::consts::PI;
use std::path::PathBuf;

// Road tile art (under the root `assets/` dir): sealed asphalt + gravel +
// dirt. All run the road band along image +Y; the sealed band sits
// off-center (see `BAND_OFFSET_X`), gravel and dirt fill their (narrower)
// images edge to edge.
pub const ROAD_TEXTURE: &str = "2D/world/textures/road/2lane_narrow_sealed_road1_double_lines.png";
pub const GRAVEL_ROAD_TEXTURE: &str =
    "2D/world/textures/road/2lane_narrow_gravel_road_good_condition_double_lines1.png";
pub const DIRT_ROAD_TEXTURE: &str =
    "2D/world/textures/road/2lane_narrow_dirty_road1_no_center_lines.png";
// Tile length along the spline, px (= texture height at scale 1).
pub const TILE_LEN: f32 = 1461.0;
// Native texture size, px (1105×1461 per the PNG header).
pub const TEXTURE_SIZE: Vec2 = Vec2::new(1105.0, 1461.0);
// Gravel native size, px (210×1462 per the PNG header).
pub const GRAVEL_TEXTURE_SIZE: Vec2 = Vec2::new(210.0, 1462.0);
// Dirt native size, px (201×1460 per the PNG header — same narrow
// full-bleed shape as gravel).
pub const DIRT_TEXTURE_SIZE: Vec2 = Vec2::new(201.0, 1460.0);
// Band center relative to image center, px (band x 608–808 of 1105 wide).
pub const BAND_OFFSET_X: f32 = 155.5;
// Gravel band fills its image: no offset.
pub const GRAVEL_BAND_OFFSET_X: f32 = 0.0;
// Dirt band fills its image like gravel: no offset. (If a wider dirt sheet
// lands later with the band off-center, give it a measured constant here.)
pub const DIRT_BAND_OFFSET_X: f32 = 0.0;
// Presentation tuning (user eyeball, Oct 2026): tiles render at 20% —
// the 1461 px stamps dwarfed the 180 px trucks. NOTE: this shrinks the
// road band to ~40 px too, so two 80 px-wide vehicles no longer fit side
// by side; if the road reads as a footpath, raise toward 0.85 (band
// ~171 px, still snug for two lanes) and say the word.
// Extra roll applied after the tangent alignment below (+90°): tiles were
// reading lengthways on screen. If the road now reads as ladder-rungs,
// the original tangent math was right — set back to 0.0 and the real fix
// is shorter tiles hugging the curve, not rotation.
pub const ROAD_SCALE: f32 = 0.2;
pub const TILE_ROTATION_OFFSET: f32 = PI / 2.0;

// Effective tile length after presentation scale.+
pub fn scaled_tile_len() -> f32 {
    TILE_LEN * ROAD_SCALE
}
// Stamping density: tiles are stamped every `scaled_tile_len() /
// TILE_DENSITY` px, so neighbours overlap. Straight stamps on a curving
// spline leave wedge gaps on the outside of each bend — overlapping ~6
// deep buries those wedges (overdraw is cheap, gaps are ugly).
pub const TILE_DENSITY: usize = 12;
// Road sprites sit above the ground dots (z 0.0) and below the truck (2.0).
pub const ROAD_Z: f32 = 0.25;
// Dense samples per spline segment for the arc-length walk.
const SAMPLES_PER_SEGMENT: usize = 48;

// One road: control points + whether it loops back on itself + surface.
#[derive(Debug, Clone)]
pub struct RoadSpline {
    pub points: Vec<Vec2>,
    pub closed: bool,
    pub kind: RoadKind,
}

// Native sprite size for a road kind (scaled by [`ROAD_SCALE`] at stamp
// time, same presentation scale for both surfaces).
pub fn texture_size_for(kind: RoadKind) -> Vec2 {
    match kind {
        RoadKind::Sealed => TEXTURE_SIZE,
        RoadKind::Gravel => GRAVEL_TEXTURE_SIZE,
        RoadKind::Dirt => DIRT_TEXTURE_SIZE,
    }
}

// Band-center offset (image +X, pre-scale px) for a road kind.
pub fn band_offset_for(kind: RoadKind) -> f32 {
    match kind {
        RoadKind::Sealed => BAND_OFFSET_X,
        RoadKind::Gravel => GRAVEL_BAND_OFFSET_X,
        RoadKind::Dirt => DIRT_BAND_OFFSET_X,
    }
}

// Asset path for a road kind (under the root `assets/` dir).
pub fn texture_path_for(kind: RoadKind) -> &'static str {
    match kind {
        RoadKind::Sealed => ROAD_TEXTURE,
        RoadKind::Gravel => GRAVEL_ROAD_TEXTURE,
        RoadKind::Dirt => DIRT_ROAD_TEXTURE,
    }
}

// Marker on every stamped road sprite, so hot reload / live preview can
// despawn exactly the road layer (ground dots, truck, markers untouched).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RoadTile;

// Shared handles for the road textures (one per surface), inserted at
// startup for whichever files exist. The editor's live preview reuses them
// (no reload from disk). A road whose texture is missing stamps nothing —
// decor must never break the game.
#[derive(Resource, Debug, Clone, Default)]
pub struct RoadTextures {
    pub sealed: Option<Handle<Image>>,
    pub gravel: Option<Handle<Image>>,
    pub dirt: Option<Handle<Image>>,
}

impl RoadTextures {
    // Handle for a road kind, when its file loaded.
    pub fn handle_for(&self, kind: RoadKind) -> Option<Handle<Image>> {
        match kind {
            RoadKind::Sealed => self.sealed.clone(),
            RoadKind::Gravel => self.gravel.clone(),
            RoadKind::Dirt => self.dirt.clone(),
        }
    }
}

// One stamped tile: spline position + tangent angle (`atan2`, world XY).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileFrame {
    pub pos: Vec2,
    pub angle: f32,
}

// Placeholder network until predefined roads land: a single oval loop
// around the spawn marker worth driving to.
fn demo_roads() -> Vec<RoadSpline> {
    let (rx, rz) = (1500.0, 1100.0);
    let points = (0..8)
        .map(|i| {
            let a = i as f32 / 8.0 * 2.0 * PI;
            Vec2::new(a.cos() * rx, a.sin() * rz)
        })
        .collect();
    vec![RoadSpline {
        points,
        closed: true,
        kind: RoadKind::Sealed,
    }]
}

// The roads the game actually stamps: `data/maps/default.xml` when it
// loads and holds stampable roads (2+ points each), else the demo oval.
// The Map Editor writes that file — and its live preview restamps the
// working map directly, so no restart is needed to drive what you draw.
pub fn active_roads() -> Vec<RoadSpline> {
    if let Some(path) = crate::map_data::default_map_path() {
        if path.is_file() {
            match crate::map_data::MapData::load_from_file(&path) {
                Ok(map) => {
                    let roads = splines_from_map(&map);
                    if !roads.is_empty() {
                        bevy::log::info!(
                            "roads: loaded {} roads from {}",
                            roads.len(),
                            path.display()
                        );
                        return roads;
                    }
                    bevy::log::warn!(
                        "roads: {} has no stampable roads, using demo oval",
                        path.display()
                    );
                }
                Err(e) => {
                    bevy::log::warn!("roads: {e}, using demo oval");
                }
            }
        }
    }
    demo_roads()
}

// Editor working map → stampable splines: roads with fewer than 2 points
// are work-in-progress (shown as gizmos, never stamped).
pub fn splines_from_map(map: &crate::map_data::MapData) -> Vec<RoadSpline> {
    map.roads
        .iter()
        .filter(|r| r.points.len() >= 2)
        .map(|r| RoadSpline {
            points: r.points.clone(),
            closed: r.closed,
            kind: r.kind,
        })
        .collect()
}

// Bevy plugin: stamps the demo network once at startup. Missing texture
// file = warn + no roads (decor must never break the game).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RoadsPlugin;

impl Plugin for RoadsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_roads);
    }
}

fn active_assets_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    resolve_assets_dir(
        &cwd,
        &exe_dir,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
}

fn spawn_roads(mut commands: Commands, asset_server: Res<AssetServer>) {
    let assets_dir = active_assets_dir();
    let mut textures = RoadTextures::default();
    for kind in [RoadKind::Sealed, RoadKind::Gravel, RoadKind::Dirt] {
        let path = texture_path_for(kind);
        let probe = assets_dir.join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !probe.is_file() {
            bevy::log::warn!(
                "roads: texture missing at {}, skipping {kind:?} roads",
                probe.display()
            );
            continue;
        }
        let handle: Handle<Image> = asset_server.load(path);
        match kind {
            RoadKind::Sealed => textures.sealed = Some(handle),
            RoadKind::Gravel => textures.gravel = Some(handle),
            RoadKind::Dirt => textures.dirt = Some(handle),
        }
    }
    if textures.sealed.is_none() && textures.gravel.is_none() && textures.dirt.is_none() {
        bevy::log::warn!("roads: no road textures found, skipping roads");
        return;
    }
    commands.insert_resource(textures.clone());
    let roads = active_roads();
    let tiles = stamp_network(&mut commands, &textures, &roads);
    bevy::log::info!("roads: stamped {tiles} tiles across {} roads", roads.len());
}

// Stamp tile sprites for `roads` (each tagged [`RoadTile`]), picking the
// texture per road surface. Roads whose texture is missing stamp nothing
// (a half-loaded pack still shows the roads it has). Pure spawning —
// callers own when (startup, hot reload, live preview).
// Returns the tile count for logging / tests.
pub fn stamp_network(
    commands: &mut Commands,
    textures: &RoadTextures,
    roads: &[RoadSpline],
) -> usize {
    let mut count = 0;
    for road in roads {
        let Some(handle) = textures.handle_for(road.kind) else {
            continue;
        };
        let line = sample_spline(road);
        for frame in tile_frames(&line, road.closed) {
            let (center, rotation) = sprite_placement(&frame, road.kind);
            commands.spawn((
                RoadTile,
                Sprite {
                    image: handle.clone(),
                    custom_size: Some(texture_size_for(road.kind) * ROAD_SCALE),
                    ..default()
                },
                Transform::from_xyz(center.x, center.y, ROAD_Z).with_rotation(rotation),
            ));
            count += 1;
        }
    }
    count
}

/// Despawn every [`RoadTile`] entity. The editor's live preview and hot
/// reload call this before [`stamp_network`] to clear the old road layer
/// without touching ground dots, the truck, or any other entity.
pub fn despawn_road_tiles(commands: &mut Commands, tiles: impl IntoIterator<Item = Entity>) {
    for entity in tiles {
        commands.entity(entity).despawn();
    }
}

// --- pure spline math (unit-tested, no window needed) ------------------------

// Standard Catmull-Rom through p1→p2, shaped by p0/p3, t in 0..1.
pub fn catmull_rom(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, t: f32) -> Vec2 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

// Dense polyline through the spline (endpoints included). Too few points
// for a segment count yields just the control polygon back.
pub fn sample_spline(road: &RoadSpline) -> Vec<Vec2> {
    let n = road.points.len();
    if n < 2 {
        return road.points.clone();
    }
    let segments: Vec<(Vec2, Vec2, Vec2, Vec2)> = if road.closed {
        (0..n)
            .map(|i| {
                (
                    road.points[(i + n - 1) % n],
                    road.points[i],
                    road.points[(i + 1) % n],
                    road.points[(i + 2) % n],
                )
            })
            .collect()
    } else {
        (0..n - 1)
            .map(|i| {
                (
                    road.points[i.saturating_sub(1)],
                    road.points[i],
                    road.points[i + 1],
                    road.points[usize::min(i + 2, n - 1)],
                )
            })
            .collect()
    };
    let mut out = Vec::with_capacity(segments.len() * SAMPLES_PER_SEGMENT + 1);
    for (p0, p1, p2, p3) in &segments {
        for k in 0..SAMPLES_PER_SEGMENT {
            out.push(catmull_rom(
                *p0,
                *p1,
                *p2,
                *p3,
                k as f32 / SAMPLES_PER_SEGMENT as f32,
            ));
        }
    }
    out.push(if road.closed {
        road.points[0]
    } else {
        road.points[n - 1]
    });
    out
}

// Walk the polyline by arc length, emitting frames every tile length /
// TILE_DENSITY (neighbours overlap to hide curve wedges). Closed loops
// distribute whole steps evenly so the spacing stays uniform around the
// loop; open roads stamp from the start.
pub fn tile_frames(line: &[Vec2], closed: bool) -> Vec<TileFrame> {
    if line.len() < 2 {
        return Vec::new();
    }
    let mut cum = vec![0.0f32];
    for w in line.windows(2) {
        cum.push(cum.last().expect("non-empty") + w[0].distance(w[1]));
    }
    let total = *cum.last().expect("non-empty");
    if total <= 0.0 {
        return Vec::new();
    }
    let step = scaled_tile_len() / TILE_DENSITY.max(1) as f32;
    let distances: Vec<f32> = if closed {
        let n = usize::max(1, (total / step).round() as usize);
        (0..n).map(|k| k as f32 * total / n as f32).collect()
    } else {
        let n = usize::max(1, (total / step).floor() as usize);
        (0..n).map(|k| (k as f32 + 0.5) * step).collect()
    };
    distances
        .into_iter()
        .filter_map(|d| frame_at(line, &cum, total, d, closed))
        .collect()
}

// Interpolate position + tangent at arc distance `d`.
fn frame_at(line: &[Vec2], cum: &[f32], total: f32, d: f32, closed: bool) -> Option<TileFrame> {
    let d = if closed {
        d.rem_euclid(total)
    } else {
        d.clamp(0.0, total)
    };
    let i = cum
        .partition_point(|c| *c <= d)
        .saturating_sub(1)
        .min(line.len() - 2);
    let span = (cum[i + 1] - cum[i]).max(1e-6);
    let t = ((d - cum[i]) / span).clamp(0.0, 1.0);
    let pos = line[i].lerp(line[i + 1], t);
    let dir = (line[i + 1] - line[i]).normalize_or_zero();
    if dir == Vec2::ZERO {
        return None;
    }
    Some(TileFrame {
        pos,
        angle: dir.y.atan2(dir.x),
    })
}

// Sprite center + rotation for a frame: rotate so image +Y (the road axis)
// follows the tangent (plus [`TILE_ROTATION_OFFSET`]), then shift so the
// road *band* (offset +X in image space, scaled with the sprite) sits on
// the spline point. The band offset is per surface (gravel fills its image).
pub fn sprite_placement(frame: &TileFrame, kind: RoadKind) -> (Vec2, Quat) {
    let rotation = Quat::from_rotation_z(frame.angle - PI / 2.0 + TILE_ROTATION_OFFSET);
    let offset = rotation * Vec3::new(band_offset_for(kind) * ROAD_SCALE, 0.0, 0.0);
    (frame.pos - Vec2::new(offset.x, offset.y), rotation)
}

#[cfg(test)]
mod roads_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn catmull_hits_its_endpoints() {
        let (p0, p1, p2, p3) = (
            Vec2::new(-1.0, 0.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(2.0, 0.0),
        );
        assert!((catmull_rom(p0, p1, p2, p3, 0.0) - p1).length() < 1e-5);
        assert!((catmull_rom(p0, p1, p2, p3, 1.0) - p2).length() < 1e-5);
    }

    #[test]
    fn straight_control_line_stays_straight() {
        let road = RoadSpline {
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(1000.0, 0.0)],
            closed: false,
            kind: RoadKind::Sealed,
        };
        for p in sample_spline(&road) {
            assert!(p.y.abs() < 1e-3, "y: {}", p.y);
        }
    }

    #[test]
    fn scaled_tile_len_matches_user_scale() {
        assert!((scaled_tile_len() - TILE_LEN * ROAD_SCALE).abs() < 1e-4);
    }

    #[test]
    fn open_road_tiles_stamp_evenly_from_the_start() {
        // 3000 px straight at the dense step (~48.7 px): ~61 overlapping
        // tiles, evenly spaced, all pointing +X.
        let line = vec![Vec2::new(0.0, 0.0), Vec2::new(3000.0, 0.0)];
        let frames = tile_frames(&line, false);
        let step = scaled_tile_len() / TILE_DENSITY as f32;
        assert_eq!(frames.len(), (3000.0 / step).floor() as usize);
        assert!((frames[0].pos.x - step * 0.5).abs() < 1.0);
        for w in frames.windows(2) {
            assert!((w[1].pos.x - w[0].pos.x - step).abs() < 1.0);
        }
        assert!(frames[0].angle.abs() < 1e-4);
    }

    #[test]
    fn short_stub_gets_covering_tiles() {
        // 100 px stub: the tiles cover it at the dense step (~24 px), and
        // every one of them sits inside the stub (never stamped past the
        // ends). The count follows the step, so a density change does not
        // make this stale.
        let line = vec![Vec2::new(0.0, 5.0), Vec2::new(100.0, 5.0)];
        let frames = tile_frames(&line, false);
        let step = scaled_tile_len() / TILE_DENSITY as f32;
        assert_eq!(frames.len(), (100.0 / step).floor() as usize);
        assert!(frames.len() >= 2, "a stub still needs covering tiles");
        for f in &frames {
            assert!((0.0..=100.0).contains(&f.pos.x), "x: {}", f.pos.x);
            assert!((f.pos.y - 5.0).abs() < 1e-3);
        }
    }

    #[test]
    fn closed_square_loops_whole_tiles() {
        // Loop tiles = round(measured loop length / step): Catmull-Rom
        // rounds the square's corners, so derive the count from the
        // sampled polyline instead of the 4000 px control perimeter.
        let road = RoadSpline {
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(1000.0, 0.0),
                Vec2::new(1000.0, 1000.0),
                Vec2::new(0.0, 1000.0),
            ],
            closed: true,
            kind: RoadKind::Sealed,
        };
        let line = sample_spline(&road);
        assert!((line.first().expect("sampled") - line.last().expect("sampled")).length() < 1e-3);
        let total: f32 = line.windows(2).map(|w| w[0].distance(w[1])).sum();
        let step = scaled_tile_len() / TILE_DENSITY as f32;
        assert_eq!(
            tile_frames(&line, true).len(),
            (total / step).round() as usize
        );
    }

    #[test]
    fn sprite_centers_the_band_on_eastbound_road() {
        // Tangent +X with the +90° presentation roll: identity rotation
        // (image up stays up), sprite center shifted −X by the *scaled*
        // band offset so the band sits on the point.
        let frame = TileFrame {
            pos: Vec2::new(100.0, 50.0),
            angle: 0.0,
        };
        let (center, rotation) = sprite_placement(&frame, RoadKind::Sealed);
        let want = BAND_OFFSET_X * ROAD_SCALE;
        assert!((center.x - (100.0 - want)).abs() < 1e-3);
        assert!((center.y - 50.0).abs() < 1e-3);
        assert!((rotation * Vec3::Y - Vec3::Y).length() < 1e-5);
    }

    #[test]
    fn sprite_points_image_up_along_northbound_road() {
        // Tangent +Y with the +90° roll: quarter-turn rotation, image up
        // maps to world −X, band offset swings onto −Y.
        let frame = TileFrame {
            pos: Vec2::ZERO,
            angle: PI / 2.0,
        };
        let (center, rotation) = sprite_placement(&frame, RoadKind::Sealed);
        let want = BAND_OFFSET_X * ROAD_SCALE;
        assert!(center.x.abs() < 1e-3);
        assert!((center.y + want).abs() < 1e-3);
        let up = rotation * Vec3::Y;
        assert!((up.x + 1.0).abs() < 1e-5 && up.y.abs() < 1e-5);
    }

    #[test]
    fn demo_loop_is_sane() {
        let roads = demo_roads();
        assert_eq!(roads.len(), 1);
        let line = sample_spline(&roads[0]);
        let frames = tile_frames(&line, roads[0].closed);
        // The demo oval is a long loop: it must be covered by a lot of
        // overlapping tiles. The count follows the sampled length (not a
        // hard-coded number), so a density change does not make it stale.
        let total: f32 = line.windows(2).map(|w| w[0].distance(w[1])).sum();
        let step = scaled_tile_len() / TILE_DENSITY as f32;
        assert_eq!(frames.len(), (total / step).round() as usize);
        assert!(
            frames.len() > 100,
            "the demo oval should be covered by hundreds of tiles, got {}",
            frames.len()
        );
    }

    #[test]
    fn stamp_network_spawns_one_sprite_per_frame() {
        // Headless restamp round trip: spawn into an empty App, count only
        // the tagged road layer (ground/truck entities would not match).
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        let roads = demo_roads();
        let want: usize = roads
            .iter()
            .map(|r| tile_frames(&sample_spline(r), r.closed).len())
            .sum();
        assert!(want > 0);
        app.add_systems(Startup, move |mut commands: Commands| {
            let textures = RoadTextures {
                sealed: Some(Handle::<Image>::default()),
                gravel: Some(Handle::<Image>::default()),
                dirt: Some(Handle::<Image>::default()),
            };
            stamp_network(&mut commands, &textures, &roads);
        });
        app.update();
        let got = app
            .world_mut()
            .query_filtered::<Entity, With<RoadTile>>()
            .iter(app.world())
            .count();
        assert_eq!(got, want);
    }

    #[test]
    fn splines_from_map_skips_stubs() {
        let mut map = crate::map_data::MapData::new("m");
        map.roads = vec![
            crate::map_data::MapRoad {
                name: "stub".to_string(),
                closed: false,
                kind: crate::map_data::RoadKind::Sealed,
                points: vec![Vec2::new(1.0, 2.0)],
                links: Vec::new(),
            },
            crate::map_data::MapRoad {
                name: "real".to_string(),
                closed: true,
                kind: crate::map_data::RoadKind::Gravel,
                points: vec![Vec2::new(0.0, 0.0), Vec2::new(9.0, 9.0)],
                links: Vec::new(),
            },
        ];
        let splines = splines_from_map(&map);
        assert_eq!(splines.len(), 1);
        assert_eq!(splines[0].points.len(), 2);
        assert!(splines[0].closed);
        // Surface type carries through to the stamper.
        assert_eq!(splines[0].kind, crate::map_data::RoadKind::Gravel);
    }

    #[test]
    fn active_roads_always_have_2_plus_points() {
        // Whatever the source (default.xml or the demo fallback), the game
        // only ever stamps roads with 2+ points.
        for road in active_roads() {
            assert!(road.points.len() >= 2);
            let frames = tile_frames(&sample_spline(&road), road.closed);
            assert!(!frames.is_empty());
        }
    }

    #[test]
    fn road_texture_exists_in_root_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        let path = root.join("assets").join(ROAD_TEXTURE);
        assert!(path.is_file(), "missing road art: {}", path.display());
    }

    #[test]
    fn gravel_texture_exists_in_root_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        let path = root.join("assets").join(GRAVEL_ROAD_TEXTURE);
        assert!(path.is_file(), "missing gravel art: {}", path.display());
    }

    #[test]
    fn gravel_band_is_centered_on_the_point() {
        // Gravel fills its image: no band shift, rotation only.
        let frame = TileFrame {
            pos: Vec2::new(100.0, 50.0),
            angle: 0.0,
        };
        let (center, _) = sprite_placement(&frame, RoadKind::Gravel);
        assert!((center - frame.pos).length() < 1e-3);
    }

    #[test]
    fn dirt_texture_exists_in_root_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        let path = root.join("assets").join(DIRT_ROAD_TEXTURE);
        assert!(path.is_file(), "missing dirt art: {}", path.display());
    }

    #[test]
    fn dirt_band_is_centered_on_the_point() {
        // Dirt fills its narrow image like gravel: no band shift.
        let frame = TileFrame {
            pos: Vec2::new(100.0, 50.0),
            angle: 0.0,
        };
        let (center, _) = sprite_placement(&frame, RoadKind::Dirt);
        assert!((center - frame.pos).length() < 1e-3);
        assert_eq!(texture_path_for(RoadKind::Dirt), DIRT_ROAD_TEXTURE);
        assert_eq!(texture_size_for(RoadKind::Dirt), DIRT_TEXTURE_SIZE);
    }

    #[test]
    fn missing_kind_texture_stamps_nothing() {
        // Half-loaded pack: sealed roads stamp, gravel roads are skipped
        // (never a crash, never a fallback that lies about the surface).
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        let roads = vec![RoadSpline {
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(3000.0, 0.0)],
            closed: false,
            kind: RoadKind::Gravel,
        }];
        app.add_systems(Startup, move |mut commands: Commands| {
            let textures = RoadTextures {
                sealed: Some(Handle::<Image>::default()),
                gravel: None,
                dirt: None,
            };
            let n = stamp_network(&mut commands, &textures, &roads);
            assert_eq!(n, 0);
        });
        app.update();
        let got = app
            .world_mut()
            .query_filtered::<Entity, With<RoadTile>>()
            .iter(app.world())
            .count();
        assert_eq!(got, 0);
    }
}
