//! 2D collision (`collision`).
//!
//! Push-out blocking so the freeroam world feels solid: static prop
//! colliders (built from `data/props.xml` via [`crate::props`]) stop the
//! driven vehicle and the on-foot walker, and the parked car stops the
//! walker (no walking through doors). Everything is positional + slide:
//! movers are pushed out along the minimal axis and their velocity into the
//! wall is scrubbed, so cars grind along hedges and feet slide around
//! trunks instead of sticking.
//!
//! The math ([`circle_vs_circle`], [`circle_vs_obb`], [`obb_vs_obb`],
//! [`resolve_circle`], [`resolve_obb`]) is pure and unit-tested without
//! Bevy. [`CollisionPlugin`] only wires the [`CollisionWorld`] resource
//! (rebuilt every time the base prop layer restamps) into the drive/walk
//! states each frame. The editor preview layer never collides — only the
//! driven base layer does.
//!
//! Shapes: props state `circle` (trunks, cones) or `rect` (garden beds,
//! sheds — follows the placement rotation). The vehicle is one oriented
//! box ([`vehicle_half_extents`], shrunk 15% so paint never catches); the
//! walker is one disc ([`WALKER_RADIUS`]). High-speed tunneling is bounded
//! by iterating the push-out a few passes per frame (corners need two).

use crate::drive::{DriveState, DriveVisual, PlayerTruck};
use crate::map_data::MapProp;
use crate::props::PropCatalog;
use crate::scene::TRUCK_SIZE;
use crate::walk::{PlayerWalker, WalkState};
use bevy::prelude::*;

// Walker body disc radius, px. The art is 63.5x56 — 20 px reads as
// shoulders, forgiving around door frames.
pub const WALKER_RADIUS: f32 = 20.0;
// Vehicle box shrink vs. the sprite (0.85 = paint never catches on trunks).
pub const VEHICLE_SHRINK: f32 = 0.85;
// Push-out passes per frame (corner stacks need >1 to fully separate).
const RESOLVE_PASSES: usize = 4;

// Half extents (px) of the driven vehicle's collision box at a catalog
// sprite scale. Mirrors the scene sprite (`TRUCK_SIZE * scale`), shrunk so
// near-misses stay near-misses.
pub fn vehicle_half_extents(sprite_scale: f32) -> Vec2 {
    TRUCK_SIZE * sprite_scale.max(0.2) * VEHICLE_SHRINK * 0.5
}

pub fn vehicle_half_extents_for_visual(visual: &DriveVisual) -> Vec2 {
    let scale = visual.scale.max(0.2);
    let size = visual.collision_size;
    if size.is_finite() && size.x > 0.0 && size.y > 0.0 {
        size * scale * 0.5
    } else {
        vehicle_half_extents(scale)
    }
}

// One static obstacle in world space (already scaled + rotated from the
// catalog def + map placement — see `build_statics`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StaticShape {
    Circle { pos: Vec2, radius: f32 },
    Rect { pos: Vec2, angle: f32, half: Vec2 },
}

// One static obstacle + who it stops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticCollider {
    pub shape: StaticShape,
    pub blocks_vehicle: bool,
    pub blocks_walk: bool,
}

// The driven world's obstacles. Rebuilt from the base prop layer whenever
// it restamps (startup / editor-close / hot reload) — never from the editor
// preview. Empty = open field, never an error.
#[derive(Resource, Debug, Clone, Default)]
pub struct CollisionWorld {
    pub statics: Vec<StaticCollider>,
}

impl CollisionWorld {
    pub fn vehicle_statics(&self) -> Vec<StaticCollider> {
        self.statics
            .iter()
            .copied()
            .filter(|s| s.blocks_vehicle)
            .collect()
    }

    pub fn walk_statics(&self) -> Vec<StaticCollider> {
        self.statics
            .iter()
            .copied()
            .filter(|s| s.blocks_walk)
            .collect()
    }
}

// Build world-space statics from a map prop list + the catalog. Decor
// (`solid=false`, `collision="none"`, `blocks="none"`) yields nothing;
// placement `scale` multiplies radii/extents/offsets, `rotation` spins
// rect angles + circle offsets. Pure — unit-tested.
pub fn build_statics(catalog: &PropCatalog, props: &[MapProp]) -> Vec<StaticCollider> {
    let mut out = Vec::new();
    for prop in props {
        let Some(def) = catalog.get(&prop.kind) else {
            continue;
        };
        if !def.blocks_anything() {
            continue;
        }
        if !prop.scale.is_finite() || prop.scale <= 0.0 || !prop.rotation.is_finite() {
            continue;
        }
        let (sin, cos) = prop.rotation.sin_cos();
        let spin = |o: Vec2| Vec2::new(o.x * cos - o.y * sin, o.x * sin + o.y * cos);
        match def.collision {
            crate::props::PropCollision::None => {}
            crate::props::PropCollision::Circle { radius, offset } => {
                let r = radius * prop.scale;
                if r > 0.5 {
                    out.push(StaticCollider {
                        shape: StaticShape::Circle {
                            pos: prop.pos + spin(offset * prop.scale),
                            radius: r,
                        },
                        blocks_vehicle: def.blocks_vehicle,
                        blocks_walk: def.blocks_walk,
                    });
                }
            }
            crate::props::PropCollision::Rect { size, offset } => {
                let half = size * prop.scale * 0.5;
                if half.x > 0.5 && half.y > 0.5 {
                    out.push(StaticCollider {
                        shape: StaticShape::Rect {
                            pos: prop.pos + spin(offset * prop.scale),
                            angle: prop.rotation,
                            half,
                        },
                        blocks_vehicle: def.blocks_vehicle,
                        blocks_walk: def.blocks_walk,
                    });
                }
            }
        }
    }
    out
}

// Convenience: fresh world from a prop list (what the restamp call sites
// store into the `CollisionWorld` resource).
pub fn rebuild_world(catalog: &PropCatalog, props: &[MapProp]) -> CollisionWorld {
    CollisionWorld {
        statics: build_statics(catalog, props),
    }
}

// --- pure narrow-phase ----------------------------------------------------

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

// Push to move circle A out of circle B (None when separated). Touching
// exactly (dist == 0) pushes along +X so stacked spawns still separate.
pub fn circle_vs_circle(a_pos: Vec2, a_r: f32, b_pos: Vec2, b_r: f32) -> Option<Vec2> {
    let delta = a_pos - b_pos;
    let dist = delta.length();
    let min = a_r + b_r;
    if dist >= min {
        return None;
    }
    if dist > 1e-6 {
        Some(delta / dist * (min - dist))
    } else {
        Some(Vec2::new(min, 0.0))
    }
}

// Push to move a circle out of an oriented box (None when separated).
// Covers the circle-center-inside-the-box case by pushing along the
// least-penetrating face (so spawning inside a shed still escapes).
pub fn circle_vs_obb(
    circle_pos: Vec2,
    r: f32,
    obb_pos: Vec2,
    obb_angle: f32,
    half: Vec2,
) -> Option<Vec2> {
    let local = rotate(circle_pos - obb_pos, -obb_angle);
    let clamped = local.clamp(-half, half);
    if clamped != local {
        // Center outside: push from the closest surface point.
        let delta_local = local - clamped;
        let dist = delta_local.length();
        if dist >= r {
            return None;
        }
        let push_local = if dist > 1e-6 {
            delta_local / dist * (r - dist)
        } else {
            Vec2::new(r, 0.0)
        };
        return Some(rotate(push_local, obb_angle));
    }
    // Center inside: escape along the least-penetrating face.
    let dx = half.x - local.x.abs();
    let dy = half.y - local.y.abs();
    let push_local = if dx < dy {
        Vec2::new(local.x.signum().copysign(1.0) * (dx + r), 0.0)
    } else {
        Vec2::new(0.0, local.y.signum().copysign(1.0) * (dy + r))
    };
    Some(rotate(push_local, obb_angle))
}

// Push to move box A out of box B via 2D SAT (None when separated).
// Returns the minimal translation vector for A. Touching counts as free.
pub fn obb_vs_obb(
    a_pos: Vec2,
    a_angle: f32,
    a_half: Vec2,
    b_pos: Vec2,
    b_angle: f32,
    b_half: Vec2,
) -> Option<Vec2> {
    let axes = [
        rotate(Vec2::X, a_angle),
        rotate(Vec2::Y, a_angle),
        rotate(Vec2::X, b_angle),
        rotate(Vec2::Y, b_angle),
    ];
    let mut best: Option<(Vec2, f32)> = None;
    for axis in axes {
        let len = axis.length();
        if len < 1e-6 {
            continue;
        }
        let n = axis / len;
        // Projected radius of a box on `n`: |half.x * (x_axis . n)| + ...
        let ra = a_half.x * rotate(Vec2::X, a_angle).dot(n).abs()
            + a_half.y * rotate(Vec2::Y, a_angle).dot(n).abs();
        let rb = b_half.x * rotate(Vec2::X, b_angle).dot(n).abs()
            + b_half.y * rotate(Vec2::Y, b_angle).dot(n).abs();
        let dist = (a_pos - b_pos).dot(n).abs();
        let overlap = ra + rb - dist;
        if overlap <= 0.0 {
            return None;
        }
        // Point the push from B toward A along this axis.
        let dir = if (a_pos - b_pos).dot(n) >= 0.0 { n } else { -n };
        if best.map(|b| overlap < b.1).unwrap_or(true) {
            best = Some((dir, overlap));
        }
    }
    best.map(|(dir, overlap)| dir * overlap)
}

// Push to move a circle mover out of one static (None when clear).
fn push_circle_out_of_static(pos: Vec2, radius: f32, s: &StaticCollider) -> Option<Vec2> {
    match s.shape {
        StaticShape::Circle {
            pos: sp,
            radius: sr,
        } => circle_vs_circle(pos, radius, sp, sr),
        StaticShape::Rect {
            pos: sp,
            angle,
            half,
        } => circle_vs_obb(pos, radius, sp, angle, half),
    }
}

// Push to move a box mover out of one static (None when clear). The box-vs-
// circle case reuses the circle MTV negated (equal and opposite separates
// either body by the same depth).
fn push_obb_out_of_static(pos: Vec2, angle: f32, half: Vec2, s: &StaticCollider) -> Option<Vec2> {
    match s.shape {
        StaticShape::Circle {
            pos: sp,
            radius: sr,
        } => circle_vs_obb(sp, sr, pos, angle, half).map(|p| -p),
        StaticShape::Rect {
            pos: sp,
            angle: sa,
            half: sh,
        } => obb_vs_obb(pos, angle, half, sp, sa, sh),
    }
}

// Scrub the into-wall part of a velocity: sliding keeps the tangential part
// (grind along the hedge) and drops the approach (no sticking, no bounce).
pub fn slide_velocity(vel: Vec2, push: Vec2) -> Vec2 {
    let d = push.length();
    if d < 1e-6 {
        return vel;
    }
    let n = push / d;
    let into = vel.dot(n);
    if into < 0.0 {
        vel - n * into
    } else {
        vel
    }
}

// Separate a disc from a static list (multi-pass so corners resolve).
// Returns the corrected position.
pub fn resolve_circle(pos: Vec2, radius: f32, statics: &[StaticCollider]) -> Vec2 {
    let mut p = pos;
    for _ in 0..RESOLVE_PASSES {
        let mut moved = false;
        for s in statics {
            if let Some(push) = push_circle_out_of_static(p, radius, s) {
                p += push;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    p
}

// Separate a box from a static list (multi-pass, same corner rule).
pub fn resolve_obb(pos: Vec2, angle: f32, half: Vec2, statics: &[StaticCollider]) -> Vec2 {
    let mut p = pos;
    for _ in 0..RESOLVE_PASSES {
        let mut moved = false;
        for s in statics {
            if let Some(push) = push_obb_out_of_static(p, angle, half, s) {
                p += push;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    p
}

// Full vehicle answer: corrected position + slid velocity + scrubbed speed.
// Speed is cut 10% per contact frame (hitting a tree at pace should feel
// like hitting a tree, not a polite suggestion) while velocity keeps its
// slide so the car grinds along the obstacle instead of dead-stopping.
pub fn resolve_vehicle(
    pos: Vec2,
    angle: f32,
    half: Vec2,
    vel: Vec2,
    speed: f32,
    statics: &[StaticCollider],
) -> (Vec2, Vec2, f32) {
    let fixed = resolve_obb(pos, angle, half, statics);
    let push = fixed - pos;
    if push.length_squared() < 1e-8 {
        return (fixed, vel, speed);
    }
    let v = slide_velocity(vel, push);
    // Scrub wheel speed with the same slide (keeps `speed`/`vel` agreeing
    // so the next step doesn't re-tunnel straight back in).
    let n = push.normalize();
    let into = vel.dot(n);
    let mut s = speed;
    if into < 0.0 {
        let before = speed.abs().max(1.0);
        s = (speed.abs() + into).max(0.0) * speed.signum();
        // Hard hits (>25% of pace into the wall) lose extra bite.
        if into < -before * 0.25 {
            s *= 0.9;
        }
    }
    (fixed, v, s)
}

// One car in a couch-car pair answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CarBody {
    pub pos: Vec2,
    pub heading: f32,
    pub vel: Vec2,
    pub speed: f32,
}

// How much of the rammer's closing speed becomes the victim's shove
// (0.6 = meaty bump, the rest lost to the crunch — arcade, not billiards).
pub const CAR_SHOVE_TRANSFER: f32 = 0.6;

// Pairwise answer for two couch cars: corrected bodies for A and B.
// Speed-weighted, so crashes care about pace:
// - The MTV split follows the approaches: whoever closes harder shoves the
//   other further. A full-speed rammer plows through nearly undeflected
//   while the parked victim takes (almost) the whole push; an equal head-on
//   splits 50/50; mere overlap with no closing splits evenly.
// - Each car keeps its tangential slide but loses its own into-the-other
//   approach (inelastic — no bounce, no sticking), then collects a shove:
//   a slice of the OTHER car's closing speed along the escape direction.
//   Rear-end someone and they lurch forward; meet head-on and both rock back.
// - Wheel speed is scrubbed the same way statics do it, so the next step
//   doesn't re-tunnel straight back in.
// Pure — unit-tested below.
pub fn resolve_car_pair(a: CarBody, b: CarBody, half: Vec2) -> Option<(CarBody, CarBody)> {
    resolve_car_pair_with_extents(a, b, half, half)
}

pub fn resolve_car_pair_with_extents(
    a: CarBody,
    b: CarBody,
    half_a: Vec2,
    half_b: Vec2,
) -> Option<(CarBody, CarBody)> {
    let mtv = obb_vs_obb(a.pos, a.heading, half_a, b.pos, b.heading, half_b)?;
    if mtv.length_squared() < 1e-8 {
        return None;
    }
    // `n` points A-ward (the way A must escape). Each car's approach is how
    // fast IT is closing along the contact.
    let n = mtv.normalize();
    let approach_a = (-a.vel.dot(n)).max(0.0);
    let approach_b = b.vel.dot(n).max(0.0);
    let total = approach_a + approach_b;
    // Yield share: each car moves by the OTHER car's approach fraction
    // (the stander takes the walker's push).
    let (share_a, share_b) = if total > 1e-6 {
        (approach_b / total, approach_a / total)
    } else {
        (0.5, 0.5)
    };
    let fixed_a = a.pos + mtv * share_a;
    let fixed_b = b.pos - mtv * share_b;
    // Scrub each car's own approach, then deal the shove from the other.
    let vel_a = slide_velocity(a.vel, mtv) + n * (approach_b * CAR_SHOVE_TRANSFER);
    let vel_b = slide_velocity(b.vel, -mtv) - n * (approach_a * CAR_SHOVE_TRANSFER);
    Some((
        CarBody {
            pos: fixed_a,
            heading: a.heading,
            vel: vel_a,
            speed: scrub_speed_into(a.speed, a.vel, mtv),
        },
        CarBody {
            pos: fixed_b,
            heading: b.heading,
            vel: vel_b,
            speed: scrub_speed_into(b.speed, b.vel, -mtv),
        },
    ))
}

// Friction (1/s) bleeding a shoved parked car's slide to a stop. ~2.5/s
// lets a full-speed shunt glide ~50 px before settling — visible, then done.
pub const PARKED_SHOVE_FRICTION: f32 = 2.5;

// One damped slide step for a parked (owner on foot) car's shove velocity.
// Pure — the resolve system below applies it after the pair loop.
pub fn parked_slide_step(vel: Vec2, dt: f32) -> (Vec2, Vec2) {
    if dt <= 0.0 {
        return (Vec2::ZERO, vel);
    }
    let kept = (-PARKED_SHOVE_FRICTION * dt).exp();
    let next = vel * kept;
    let next = if next.length() < 5.0 {
        Vec2::ZERO
    } else {
        next
    };
    (next * dt, next)
}

// Shared wheel-speed scrub: cut the into-the-push part of `speed` (same rule
// `resolve_vehicle` uses for statics), hard hits lose extra bite. Pure.
fn scrub_speed_into(speed: f32, vel: Vec2, push: Vec2) -> f32 {
    let d = push.length();
    if d < 1e-6 {
        return speed;
    }
    let n = push / d;
    let into = vel.dot(n);
    if into >= 0.0 {
        return speed;
    }
    let before = speed.abs().max(1.0);
    let mut s = (speed.abs() + into).max(0.0) * speed.signum();
    if into < -before * 0.25 {
        s *= 0.9;
    }
    s
}

// Full walker answer: corrected position + slid velocity (feet don't bounce).
pub fn resolve_walker(
    pos: Vec2,
    vel: Vec2,
    radius: f32,
    statics: &[StaticCollider],
) -> (Vec2, Vec2) {
    let fixed = resolve_circle(pos, radius, statics);
    let push = fixed - pos;
    if push.length_squared() < 1e-8 {
        return (fixed, vel);
    }
    (fixed, slide_velocity(vel, push))
}

// --- Bevy plugin ----------------------------------------------------------

// Collision owns the [`CollisionWorld`] resource + the per-frame resolve
// systems. It runs after the drive/walk steps read input (same `Update`
// schedule — 1-frame order wobble is invisible because each resolve also
// pushes its sprite transform, so the picture is correct either way).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CollisionPlugin;

impl Plugin for CollisionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CollisionWorld>().add_systems(
            Update,
            (
                resolve_vehicle_collisions,
                resolve_player_cars,
                resolve_walker_collisions,
            ),
        );
    }
}

// Couch cars bump each other: every player's car (parked or driven —
// ramming a parked car nudges it) resolves against every other player's
// car, pairwise, before feet see the final poses. Snapshot-then-apply keeps
// the borrow checker happy; with ≤4 players that's ≤6 pairs, trivial cost.
// Feet already treat all cars as solid (see below), so a driven car shoves
// walkers for free.
fn resolve_player_cars(
    time: Res<Time>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::vehicles::PlayerVehicle,
            &mut DriveState,
        ),
        With<crate::players::Player>,
    >,
    mut trucks: Query<(&PlayerTruck, &mut Transform)>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    // Snapshot (ids + bodies) — pairs resolve against the same frame.
    let snap: Vec<(crate::players::PlayerId, CarBody, Vec2)> = players
        .iter()
        .map(|(p, _, vehicle, s)| {
            (
                p.id,
                CarBody {
                    pos: s.pos,
                    heading: s.heading,
                    vel: s.vel,
                    speed: s.speed,
                },
                vehicle_half_extents_for_visual(&vehicle.visual),
            )
        })
        .collect();
    if snap.len() < 2 {
        return;
    }
    // Accumulate one correction per car over all its pairs, chaining through
    // the already-corrected bodies so 3-car stacks separate instead of
    // jittering around the snapshot.
    let mut fixed: std::collections::HashMap<u8, CarBody> =
        snap.iter().map(|(id, body, _)| (id.0, *body)).collect();
    for i in 0..snap.len() {
        for j in (i + 1)..snap.len() {
            let (id_a, _, half_a) = snap[i];
            let (id_b, _, half_b) = snap[j];
            let live_a = fixed[&id_a.0];
            let live_b = fixed[&id_b.0];
            if let Some((out_a, out_b)) =
                resolve_car_pair_with_extents(live_a, live_b, half_a, half_b)
            {
                fixed.insert(id_a.0, out_a);
                fixed.insert(id_b.0, out_b);
            }
        }
    }
    let dt = time.delta_secs();
    for (player, avatar, _, mut state) in &mut players {
        if let Some(next) = fixed.get(&player.id.0) {
            let before = state.pos;
            state.pos = next.pos;
            state.vel = next.vel;
            state.speed = next.speed;
            // Parked cars (owner on foot) aren't driven, so nothing would
            // ever integrate a shove — glide it here with friction instead,
            // so a rammed parked car slides and settles visibly.
            if avatar.on_foot() {
                let (step, rest) = parked_slide_step(state.vel, dt);
                state.pos += step;
                state.vel = rest;
            }
            // Same-frame picture for this owner's sprite (see the statics
            // resolve above for why both agree either way).
            if (state.pos - before).length_squared() >= 1e-8 {
                for (truck, mut t) in &mut trucks {
                    if truck.owner == player.id {
                        t.translation.x = state.pos.x;
                        t.translation.y = state.pos.y;
                    }
                }
            }
        }
    }
}

// Drive into trees and stop (with a slide): runs per driving player, skipped
// while the editor owns the world. Each car collides with the static world
// independently (couch cars don't collide with each other yet — noted in
// `docs/multiplayer.md` as the next physics step).
#[allow(clippy::too_many_arguments)]
fn resolve_vehicle_collisions(
    editor: Option<Res<crate::map_editor::EditorMode>>,
    world: Option<Res<CollisionWorld>>,
    mut players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::vehicles::PlayerVehicle,
            &mut DriveState,
        ),
        With<crate::players::Player>,
    >,
    mut trucks: Query<(&PlayerTruck, &mut Transform)>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let Some(world) = world.as_ref() else {
        return;
    };
    if world.statics.is_empty() {
        return;
    }
    let list = world.vehicle_statics();
    if list.is_empty() {
        return;
    }
    for (player, avatar, vehicle, mut state) in &mut players {
        if avatar.on_foot() {
            continue;
        }
        let half = vehicle_half_extents_for_visual(&vehicle.visual);
        let (pos, vel, speed) = resolve_vehicle(
            state.pos,
            state.heading,
            half,
            state.vel,
            state.speed,
            &list,
        );
        let push = pos - state.pos;
        if push.length_squared() < 1e-8 {
            continue;
        }
        state.pos = pos;
        state.vel = vel;
        state.speed = speed;
        // Same-frame picture: the drive sync may already have run this frame
        // (plugin order), so push the owner's sprite too — whichever runs
        // last wins and both agree on the corrected state.
        for (truck, mut t) in &mut trucks {
            if truck.owner == player.id {
                t.translation.x = pos.x;
                t.translation.y = pos.y;
            }
        }
    }
}

// Walk into trunks / parked cars and slide around them. Runs per on-foot
// player — while driving that player's walker is parked-invisible and must
// not wall the car. EVERY player's car is solid for EVERYONE's feet (no
// phasing through anyone's doors, including your own).
#[allow(clippy::too_many_arguments)]
fn resolve_walker_collisions(
    editor: Option<Res<crate::map_editor::EditorMode>>,
    world: Option<Res<CollisionWorld>>,
    mut players: Query<
        (
            &crate::players::Player,
            &crate::avatar::AvatarMode,
            &crate::vehicles::PlayerVehicle,
            &DriveState,
            &mut WalkState,
        ),
        With<crate::players::Player>,
    >,
    mut walkers: Query<(&PlayerWalker, &mut Transform)>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let Some(world) = world.as_ref() else {
        return;
    };
    let mut list = world.walk_statics();
    // Every parked car is solid for feet.
    for (_, _, vehicle, car, _) in &players {
        list.push(StaticCollider {
            shape: StaticShape::Rect {
                pos: car.pos,
                angle: car.heading,
                half: vehicle_half_extents_for_visual(&vehicle.visual),
            },
            blocks_vehicle: false,
            blocks_walk: true,
        });
    }
    if list.is_empty() {
        return;
    }
    for (player, avatar, _, _, mut walker) in &mut players {
        if !avatar.on_foot() {
            continue;
        }
        let (pos, vel) = resolve_walker(walker.pos, walker.vel, WALKER_RADIUS, &list);
        if (pos - walker.pos).length_squared() < 1e-8 {
            continue;
        }
        walker.pos = pos;
        walker.vel = vel;
        for (sprite, mut t) in &mut walkers {
            if sprite.owner == player.id {
                t.translation.x = pos.x;
                t.translation.y = pos.y;
            }
        }
    }
}

#[cfg(test)]
mod collision_tests {
    use super::*;

    fn tree_at(x: f32, y: f32, r: f32) -> StaticCollider {
        StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::new(x, y),
                radius: r,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }
    }

    fn wall_at(x: f32, y: f32, half: Vec2) -> StaticCollider {
        StaticCollider {
            shape: StaticShape::Rect {
                pos: Vec2::new(x, y),
                angle: 0.0,
                half,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }
    }

    #[test]
    fn circles_push_apart_by_overlap() {
        let push = circle_vs_circle(Vec2::new(15.0, 0.0), 10.0, Vec2::ZERO, 10.0).expect("overlap");
        assert!((push - Vec2::new(5.0, 0.0)).length() < 1e-4);
        assert!(circle_vs_circle(Vec2::new(25.0, 0.0), 10.0, Vec2::ZERO, 10.0).is_none());
    }

    #[test]
    fn circle_leaves_box_through_nearest_face() {
        // Disc overlapping the +X face from outside gets pushed +X.
        let push = circle_vs_obb(
            Vec2::new(55.0, 0.0),
            10.0,
            Vec2::ZERO,
            0.0,
            Vec2::new(50.0, 20.0),
        )
        .expect("overlap");
        assert!(push.x > 0.0 && push.y.abs() < 1e-4);
        // Clear miss: nothing.
        assert!(circle_vs_obb(
            Vec2::new(200.0, 0.0),
            10.0,
            Vec2::ZERO,
            0.0,
            Vec2::new(50.0, 20.0)
        )
        .is_none());
    }

    #[test]
    fn circle_inside_box_escapes() {
        // Spawned dead-center: any escape beats staying buried.
        let push = circle_vs_obb(Vec2::ZERO, 10.0, Vec2::ZERO, 0.0, Vec2::new(50.0, 20.0))
            .expect("inside");
        assert!(push.length() > 29.0, "push {push:?} too short to escape");
        let freed = resolve_circle(
            Vec2::ZERO,
            10.0,
            &[wall_at(0.0, 0.0, Vec2::new(50.0, 20.0))],
        );
        assert!(circle_vs_obb(freed, 10.0, Vec2::ZERO, 0.0, Vec2::new(50.0, 20.0)).is_none());
    }

    #[test]
    fn boxes_separate_along_min_axis() {
        // Two 100x40 boxes overlapping 10 px on X: MTV is (10, 0).
        let push = obb_vs_obb(
            Vec2::new(90.0, 0.0),
            0.0,
            Vec2::new(50.0, 20.0),
            Vec2::ZERO,
            0.0,
            Vec2::new(50.0, 20.0),
        )
        .expect("overlap");
        assert!((push.x - 10.0).abs() < 1e-3 && push.y.abs() < 1e-3);
        assert!(obb_vs_obb(
            Vec2::new(500.0, 0.0),
            0.0,
            Vec2::new(50.0, 20.0),
            Vec2::ZERO,
            0.0,
            Vec2::new(50.0, 20.0)
        )
        .is_none());
    }

    #[test]
    fn vehicle_box_stops_at_tree() {
        // Truck box overlapping a trunk: the MTV escapes along the least-
        // penetrating axis (here sideways — the trunk is beside the hull,
        // not dead ahead) and ends fully separated.
        let half = Vec2::new(76.5, 34.0);
        let tree = vec![tree_at(150.0, 0.0, 38.0)];
        let nose_inside = Vec2::new(120.0, 0.0);
        let fixed = resolve_obb(nose_inside, 0.0, half, &tree);
        assert!(
            (fixed - nose_inside).length() > 1.0,
            "never moved: {fixed:?}"
        );
        assert!(circle_vs_obb(Vec2::new(150.0, 0.0), 38.0, fixed, 0.0, half).is_none());
    }

    #[test]
    fn vehicle_box_pushed_back_by_head_on_tree() {
        // Dead-ahead trunk overlapping the nose face: escape is straight
        // back along -X.
        let half = Vec2::new(76.5, 34.0);
        let tree = vec![tree_at(120.0, 0.0, 20.0)];
        let pos = Vec2::new(30.0, 0.0);
        let fixed = resolve_obb(pos, 0.0, half, &tree);
        assert!(fixed.x < pos.x, "should be pushed back: {fixed:?}");
        assert!(circle_vs_obb(Vec2::new(120.0, 0.0), 20.0, fixed, 0.0, half).is_none());
    }

    #[test]
    fn walker_slides_around_trunk() {
        // Walking diagonally into a trunk keeps the tangential drift.
        let tree = vec![tree_at(0.0, 0.0, 38.0)];
        let (pos, vel) = resolve_walker(
            Vec2::new(30.0, 0.0),
            Vec2::new(-100.0, 60.0),
            WALKER_RADIUS,
            &tree,
        );
        assert!((pos - Vec2::new(30.0, 0.0)).length() > 1.0);
        // Into-wall component scrubbed, sideways kept.
        let n = (pos - Vec2::new(30.0, 0.0)).normalize();
        assert!(vel.dot(n) >= -1e-3, "still heading into the wall: {vel:?}");
    }

    #[test]
    fn resolve_is_stable_in_corners() {
        // Disc wedged in a two-wall corner escapes fully (multi-pass).
        let walls = vec![
            wall_at(-60.0, 0.0, Vec2::new(10.0, 200.0)),
            wall_at(0.0, -60.0, Vec2::new(200.0, 10.0)),
        ];
        let fixed = resolve_circle(Vec2::new(-40.0, -40.0), 20.0, &walls);
        for w in &walls {
            assert!(
                push_circle_out_of_static(fixed, 20.0, w).is_none(),
                "still stuck: {fixed:?}"
            );
        }
    }

    #[test]
    fn build_statics_scales_and_masks() {
        let xml = r#"<props>
          <prop id="tree" asset="t.png" width="150" height="150"
                collision="circle" radius="38" offset_x="0" offset_y="-20"
                blocks="vehicle,walk" solid="true" />
          <prop id="decal" asset="d.png" width="120" height="31"
                collision="none" solid="false" />
          <prop id="walk-only" asset="w.png" width="30" height="44"
                collision="circle" radius="12" blocks="walk" solid="true" />
        </props>"#;
        let catalog = PropCatalog::from_xml_str(xml).expect("parses");
        let props = vec![
            MapProp {
                kind: "tree".to_string(),
                pos: Vec2::new(10.0, 20.0),
                scale: 2.0,
                rotation: 0.0,
            },
            MapProp {
                kind: "decal".to_string(),
                pos: Vec2::ZERO,
                scale: 1.0,
                rotation: 0.0,
            },
            MapProp {
                kind: "walk-only".to_string(),
                pos: Vec2::new(500.0, 500.0),
                scale: 1.0,
                rotation: 0.0,
            },
            MapProp {
                kind: "ghost".to_string(),
                pos: Vec2::ZERO,
                scale: 1.0,
                rotation: 0.0,
            },
        ];
        let statics = build_statics(&catalog, &props);
        assert_eq!(statics.len(), 2);
        // Scale doubles the trunk + its offset.
        match statics[0].shape {
            StaticShape::Circle { pos, radius } => {
                assert!((radius - 76.0).abs() < 1e-4);
                assert!((pos - Vec2::new(10.0, -20.0)).length() < 1e-3);
            }
            _ => panic!("tree should be a circle"),
        }
        // Walk-only mask survives.
        assert!(statics[1].blocks_walk && !statics[1].blocks_vehicle);
        let world = rebuild_world(&catalog, &props);
        assert_eq!(world.vehicle_statics().len(), 1);
        assert_eq!(world.walk_statics().len(), 2);
    }

    #[test]
    fn separated_cars_pass_through() {
        // Clear miss: no answer, no correction.
        let half = Vec2::new(76.5, 34.0);
        let a = CarBody {
            pos: Vec2::ZERO,
            heading: 0.0,
            vel: Vec2::new(200.0, 0.0),
            speed: 200.0,
        };
        let b = CarBody {
            pos: Vec2::new(500.0, 0.0),
            heading: 0.0,
            vel: Vec2::ZERO,
            speed: 0.0,
        };
        assert!(resolve_car_pair(a, b, half).is_none());
    }

    #[test]
    fn head_on_crash_splits_by_approach_and_trades_shoves() {
        // Rear-end tap (shallow X overlap is the MTV): the split follows the
        // approaches (200 vs 150), both lose their own closing velocity but
        // collect a shove from the other — head-on means both rock back.
        // Headings untouched (cars don't spin from the bump).
        let half = Vec2::new(76.5, 34.0);
        let a = CarBody {
            pos: Vec2::ZERO,
            heading: 0.0,
            vel: Vec2::new(200.0, 0.0),
            speed: 200.0,
        };
        let b = CarBody {
            pos: Vec2::new(140.0, 0.0),
            heading: 0.0,
            vel: Vec2::new(-150.0, 0.0),
            speed: -150.0,
        };
        let (out_a, out_b) = resolve_car_pair(a, b, half).expect("overlap");
        let push_a = out_a.pos - a.pos;
        let push_b = out_b.pos - b.pos;
        // Full 13 px MTV accounted for, B (closing slower) yields less…
        // i.e. each moves by the OTHER's approach fraction: A takes
        // 150/350, B takes 200/350.
        assert!((push_a.length() + push_b.length() - 13.0).abs() < 1e-3);
        assert!((push_b.length() / push_a.length() - 200.0 / 150.0).abs() < 1e-3);
        // …and the pushes oppose.
        assert!(push_a.x < 0.0 && push_b.x > 0.0, "{push_a:?} {push_b:?}");
        // Separated now.
        assert!(obb_vs_obb(out_a.pos, 0.0, half, out_b.pos, 0.0, half).is_none());
        // Shove traded both ways: A rocks back at 60% of B's approach…
        assert!(
            (out_a.vel.x + 150.0 * CAR_SHOVE_TRANSFER).abs() < 1e-3,
            "{:?}",
            out_a.vel
        );
        // …and B rocks back at 60% of A's.
        assert!(
            (out_b.vel.x - 200.0 * CAR_SHOVE_TRANSFER).abs() < 1e-3,
            "{:?}",
            out_b.vel
        );
        assert_eq!(out_a.heading, 0.0);
        assert_eq!(out_b.heading, 0.0);
    }

    #[test]
    fn parked_car_takes_the_whole_shove() {
        // Full-speed rear-end on a parked car: the rammer plows through
        // nearly undeflected (no positional yield) but loses pace, while the
        // parked car takes the full push + a 60% shove — without inventing
        // wheel speed.
        let half = Vec2::new(76.5, 34.0);
        let a = CarBody {
            pos: Vec2::ZERO,
            heading: 0.0,
            vel: Vec2::new(200.0, 0.0),
            speed: 200.0,
        };
        let b = CarBody {
            pos: Vec2::new(140.0, 0.0),
            heading: 0.0,
            vel: Vec2::ZERO,
            speed: 0.0,
        };
        let (out_a, out_b) = resolve_car_pair(a, b, half).expect("overlap");
        let push_a = out_a.pos - a.pos;
        let push_b = out_b.pos - b.pos;
        assert!(push_a.length() < 1e-3, "rammer deflected: {push_a:?}");
        assert!(
            (push_b - Vec2::new(13.0, 0.0)).length() < 1e-3,
            "victim short: {push_b:?}"
        );
        assert!((out_b.vel - Vec2::new(200.0 * CAR_SHOVE_TRANSFER, 0.0)).length() < 1e-3);
        assert_eq!(out_b.speed, 0.0, "parked car gained wheel speed");
        assert!(out_a.speed < 200.0, "rammer kept full speed");
    }

    #[test]
    fn parked_slide_glides_then_settles() {
        // A shoved parked car moves with its velocity and bleeds it to a
        // stop (friction), snapping tiny residuals to zero. No dt = no-op.
        let (step, rest) = parked_slide_step(Vec2::new(120.0, 0.0), 1.0 / 60.0);
        assert!(step.x > 0.0 && step.x < 120.0 / 60.0 + 1e-3, "{step:?}");
        assert!(rest.x < 120.0 && rest.x > 0.0, "{rest:?}");
        // Long rest settles dead.
        let mut v = Vec2::new(120.0, 0.0);
        for _ in 0..600 {
            let (_, next) = parked_slide_step(v, 1.0 / 60.0);
            v = next;
        }
        assert_eq!(v, Vec2::ZERO);
        assert_eq!(
            parked_slide_step(Vec2::new(3.0, 0.0), 1.0 / 60.0).1,
            Vec2::ZERO
        );
        assert_eq!(parked_slide_step(Vec2::new(50.0, 0.0), 0.0).0, Vec2::ZERO);
    }

    #[test]
    fn vehicle_half_extents_shrink_and_clamp() {
        let full = vehicle_half_extents(1.0);
        assert!((full - TRUCK_SIZE * 0.5 * VEHICLE_SHRINK).length() < 1e-4);
        // Degenerate scales clamp instead of vanishing (never zero-size).
        let tiny = vehicle_half_extents(0.0);
        assert!(tiny.x > 1.0 && tiny.y > 1.0);
    }

    #[test]
    fn cars_with_different_collision_sizes_resolve_asymmetric_bounds() {
        let a = CarBody {
            pos: Vec2::ZERO,
            heading: 0.0,
            vel: Vec2::ZERO,
            speed: 0.0,
        };
        let b = CarBody {
            pos: Vec2::new(100.0, 0.0),
            ..a
        };
        let (fixed_a, fixed_b) =
            resolve_car_pair_with_extents(a, b, Vec2::new(80.0, 20.0), Vec2::new(30.0, 15.0))
                .expect("overlap");
        assert!(fixed_b.pos.x - fixed_a.pos.x >= 110.0 - 1e-4);
    }

    #[test]
    fn authored_vehicle_collision_size_tracks_sprite_scale() {
        let visual = DriveVisual {
            scale: 1.5,
            collision_size: Vec2::new(120.0, 40.0),
            ..DriveVisual::default()
        };
        assert_eq!(
            vehicle_half_extents_for_visual(&visual),
            Vec2::new(90.0, 30.0)
        );
        let legacy = DriveVisual {
            scale: 1.5,
            ..DriveVisual::default()
        };
        assert_eq!(
            vehicle_half_extents_for_visual(&legacy),
            vehicle_half_extents(1.5)
        );
    }
}
