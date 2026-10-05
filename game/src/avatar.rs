//! Who owns the camera: car or feet (`avatar`).
//!
//! [`AvatarMode`] is one resource per window: `Driving` (historic default —
//! the game opens with you behind the wheel) or `Walking` (on foot next to
//! the parked car). `E` (or pad `A`/South) flips between them:
//! - Hop **out** only when the car is nearly stopped (no bailing at speed).
//! - Hop **in** only when the walker stands close to the car (no
//!   teleporting across the map).
//!
//! The flip itself is pure ([`try_exit`]/[`try_enter`]) and unit-tested;
//! [`AvatarPlugin`] only wires the key/pad edge into those helpers.

use crate::drive::DriveState;
use crate::input::typing_in_text_field;
use crate::walk::WalkState;
use bevy::input::gamepad::Gamepad;
use bevy::prelude::*;
use bevy_egui::EguiContexts;

// How close (px) the walker must stand to the car to climb in. ~150px is
// just under a truck length — door-handle range, not map range.
pub const ENTER_RADIUS: f32 = 150.0;

// Car must be slower than this (px/s wheel speed) to hop out. Bailing at
// 400 px/s would be a very short walk.
pub const EXIT_SPEED_LIMIT: f32 = 60.0;

// Where the walker lands when hopping out: this far (px) from the car's
// center, on its left flank (driver's side, since +steer is left).
pub const EXIT_OFFSET: f32 = 70.0;

// Which body a player is driving right now: behind the wheel or on foot.
// A per-player `Component` on the player entity (see `crate::players`) —
// couch players hop in/out independently, and the shared camera follows
// each player's own mode.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AvatarMode {
    #[default]
    Driving,
    Walking,
}

impl AvatarMode {
    pub fn on_foot(&self) -> bool {
        matches!(self, AvatarMode::Walking)
    }
}

// Bevy plugin: owns the per-frame per-player hop in/out system. Runs before
// the drive/walk step systems read the mode, and yields while the Map
// Editor is open.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, avatar_toggle_system);
    }
}

// Pure: hopping out parks the walker on the car's left flank, facing the
// car's heading. Fails when the car is still rolling.
pub fn try_exit(car: &DriveState, flank: f32) -> Option<WalkState> {
    if car.speed.abs() > EXIT_SPEED_LIMIT {
        return None;
    }
    let side = Vec2::new(-car.heading.sin(), car.heading.cos());
    Some(WalkState {
        pos: car.pos + side * flank.max(0.0),
        heading: car.heading,
        vel: Vec2::ZERO,
    })
}

// Pure: climbing in is allowed by proximity alone (the car is parked by
// definition — you walked away from it). Fails past [`ENTER_RADIUS`].
pub fn try_enter(car: &DriveState, walker: &WalkState, radius: f32) -> bool {
    car.pos.distance(walker.pos) <= radius.max(0.0)
}

// Per-frame edge per player: keyboard owners flip with `E`, pad owners with
// that pad's `A`/South, through the pure helpers above. Entering zeroes the
// car's roll (it was parked); exiting zeroes nothing (already ~stopped).
// Disabled while the editor owns the keyboard. With several players on the
// couch each flips independently — including hopping into each other's
// parked cars (proximity is all it checks).
fn avatar_toggle_system(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad)>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut players: Query<
        (
            &crate::players::PlayerInputSource,
            &mut AvatarMode,
            &mut DriveState,
            &mut WalkState,
        ),
        With<crate::players::Player>,
    >,
    mut contexts: EguiContexts,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    // Only a focused text field blocks `E` — a just-clicked button keeps
    // focus in egui, and the old any-focus gate ate `E` until focus cleared.
    let typing = typing_in_text_field(&mut contexts);
    for (source, mut mode, mut car, mut walker) in &mut players {
        if !crate::input::enter_exit_for(*source, &keys, typing, &gamepads) {
            continue;
        }
        match *mode {
            AvatarMode::Driving => {
                if let Some(on_foot) = try_exit(&car, EXIT_OFFSET) {
                    *walker = on_foot;
                    *mode = AvatarMode::Walking;
                }
            }
            AvatarMode::Walking => {
                if try_enter(&car, &walker, ENTER_RADIUS) {
                    car.speed = 0.0;
                    car.vel = Vec2::ZERO;
                    *mode = AvatarMode::Driving;
                }
            }
        }
    }
}

#[cfg(test)]
mod avatar_tests {
    use super::*;

    fn parked() -> DriveState {
        DriveState {
            pos: Vec2::new(100.0, 50.0),
            heading: 0.5,
            speed: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn exits_onto_the_flank_facing_travel() {
        let car = parked();
        let out = try_exit(&car, EXIT_OFFSET).expect("parked car exits");
        assert!((out.pos.distance(car.pos) - EXIT_OFFSET).abs() < 1e-3);
        assert!((out.heading - car.heading).abs() < 1e-6);
        assert_eq!(out.vel, Vec2::ZERO);
    }

    #[test]
    fn no_bailing_at_speed() {
        let mut car = parked();
        car.speed = EXIT_SPEED_LIMIT + 1.0;
        assert!(try_exit(&car, EXIT_OFFSET).is_none());
        car.speed = -EXIT_SPEED_LIMIT - 1.0;
        assert!(try_exit(&car, EXIT_OFFSET).is_none());
        car.speed = EXIT_SPEED_LIMIT;
        assert!(try_exit(&car, EXIT_OFFSET).is_some());
    }

    #[test]
    fn entering_needs_proximity() {
        let car = parked();
        let near = WalkState {
            pos: car.pos + Vec2::new(ENTER_RADIUS - 1.0, 0.0),
            ..Default::default()
        };
        let far = WalkState {
            pos: car.pos + Vec2::new(ENTER_RADIUS + 1.0, 0.0),
            ..Default::default()
        };
        assert!(try_enter(&car, &near, ENTER_RADIUS));
        assert!(!try_enter(&car, &far, ENTER_RADIUS));
    }

    #[test]
    fn round_trip_parks_and_reboards() {
        // Out, wander off-but-close, back in: proximity gates the return.
        let mut car = parked();
        let mut walker = try_exit(&car, EXIT_OFFSET).expect("exit");
        walker.pos += Vec2::new(10.0, 0.0);
        assert!(try_enter(&car, &walker, ENTER_RADIUS));
        // Wander far: no free teleport home.
        walker.pos = car.pos + Vec2::new(1000.0, 0.0);
        assert!(!try_enter(&car, &walker, ENTER_RADIUS));
        let _ = &mut car;
    }
}
