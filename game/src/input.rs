//! Unified keyboard + gamepad input (`input`).
//!
//! Driving and walking read both devices every frame; menus stay
//! keyboard-only for now. Keyboard keeps its historic bindings (WASD +
//! arrows for both car and feet, `E` to hop in/out); the pad mirrors them:
//! left stick steers / walks (stick-Y up = walk-away on foot but NEVER the
//! gas — pads drive on `RT`/`LT` alone; stick-right = steer right, though
//! positive stick-X reads right while `DriveInput.steer` positive means
//! LEFT, so pad steering is negated), D-pad steers (X) but never throttles,
//! `X`/West hops in/out, `Y`/North toggles that player's lights
//! (headlights driving, flashlight on foot), and `F`/East (`B`) interacts
//! with delivery locations.
//!
//! No pad connected means no pad input (never a panic), with a small stick
//! deadzone so resting thumbs read as zero.

use crate::drive::DriveInput;
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::prelude::*;
use bevy_egui::EguiContexts;

// Resting-thumb slop: sticks inside this radius read as centered.
pub const STICK_DEADZONE: f32 = 0.15;

// First connected pad, if any (single-player game: pad 0 wins).
fn first_pad<'a>(gamepads: &'a Query<'_, '_, &Gamepad>) -> Option<&'a Gamepad> {
    gamepads.iter().next()
}

// Deadzoned stick axis in `[-1, 1]`.
fn stick(v: f32) -> f32 {
    if v.abs() < STICK_DEADZONE {
        0.0
    } else {
        ((v.abs() - STICK_DEADZONE) / (1.0 - STICK_DEADZONE)).min(1.0) * v.signum()
    }
}

// Full driver intent: keyboard plus first gamepad (summed, clamped).
// `E` is NOT read here — hopping in/out is edge-triggered (see below).
pub fn drive_input(keys: &ButtonInput<KeyCode>, gamepads: &Query<&Gamepad>) -> DriveInput {
    let mut out = DriveInput::from_keys(keys);
    if let Some(pad) = first_pad(gamepads) {
        let steer = stick(pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0));
        // Pedals: analog triggers ONLY — stick-Y and D-pad never touch the
        // throttle on pads (see module docs). Keyboard keeps WASD/arrows.
        let rt = pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
        let lt = pad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0);
        let pedals = (rt - lt).clamp(-1.0, 1.0);
        let dpad = pad.dpad();
        // Negated (see module docs): stick/d-pad right must steer right.
        out.steer = (out.steer - steer - dpad.x).clamp(-1.0, 1.0);
        out.throttle = (out.throttle + pedals).clamp(-1.0, 1.0);
    }
    out
}

// Where the feet want to go, world-space, length `<= 1`. Keyboard mirrors
// driving (WASD/arrows); pad adds the left stick + D-pad on top. Stick-Y
// up reads as world +Y (away), matching the Y-up world.
pub fn walk_wish(keys: &ButtonInput<KeyCode>, gamepads: &Query<&Gamepad>) -> Vec2 {
    let down = |c: KeyCode| keys.pressed(c);
    let mut wish = Vec2::new(
        ((down(KeyCode::KeyD) || down(KeyCode::ArrowRight)) as i8
            - (down(KeyCode::KeyA) || down(KeyCode::ArrowLeft)) as i8) as f32,
        ((down(KeyCode::KeyW) || down(KeyCode::ArrowUp)) as i8
            - (down(KeyCode::KeyS) || down(KeyCode::ArrowDown)) as i8) as f32,
    );
    if let Some(pad) = first_pad(gamepads) {
        wish.x += stick(pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0));
        wish.y += stick(pad.get(GamepadAxis::LeftStickY).unwrap_or(0.0));
        wish += pad.dpad();
    }
    if wish.length_squared() > 1.0 {
        wish = wish.normalize();
    }
    wish
}

// --- Multiplayer per-source input --------------------------------------
// Each couch player owns exactly one [`crate::players::PlayerInputSource`]:
// `Keyboard` (unique — one keyboard, claimed by whoever holds it) or
// `Gamepad(n)` (the nth connected pad in sorted entity order, stable while
// the pad set is unchanged). These helpers read ONLY that source, so two
// players never fight over one stick. Pure over borrowed Bevy state —
// unit-testable without a window (tests below build a headless pad query).
//
// Single-player path is unchanged: the legacy `drive_input` / `walk_wish` /
// `enter_exit_pressed` (keyboard + first pad) keep working for menus and
// for the 1-roster default.

// Connected pads in stable (entity-bits) order.
pub fn sorted_pads(gamepads: &Query<(Entity, &Gamepad)>) -> Vec<Entity> {
    let mut pads: Vec<Entity> = gamepads.iter().map(|(e, _)| e).collect();
    pads.sort_by_key(|e| e.to_bits());
    pads
}

// Full driver intent for ONE source: keyboard (WASD + arrows, same as the
// legacy path — the keyboard owner gets every key) or a single pad.
pub fn drive_input_for(
    source: crate::players::PlayerInputSource,
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> DriveInput {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => DriveInput::from_keys(keys),
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            let Some((_, pad)) = pads.get(n) else {
                return DriveInput::default();
            };
            let steer = stick(pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0));
            // Triggers ONLY (see module docs): no stick-Y, no D-pad-Y.
            let rt = pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
            let lt = pad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0);
            let pedals = (rt - lt).clamp(-1.0, 1.0);
            let dpad = pad.dpad();
            DriveInput {
                // Negated (see module docs): stick/d-pad right steers right.
                steer: (-steer - dpad.x).clamp(-1.0, 1.0),
                throttle: pedals,
            }
        }
    }
}

/// Independent left/right track commands for tracked vehicles.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TrackInput {
    pub left: f32,
    pub right: f32,
}

/// Read tracked driving controls for one player. The left stick's Y axis
/// drives both tracks forward/reverse, its X axis steers, and LT/RT add
/// throttle to the left/right tracks respectively.
pub fn track_input_for(
    source: crate::players::PlayerInputSource,
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> TrackInput {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => {
            let input = DriveInput::from_keys(keys);
            TrackInput {
                left: (input.throttle - input.steer).clamp(-1.0, 1.0),
                right: (input.throttle + input.steer).clamp(-1.0, 1.0),
            }
        }
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            let Some((_, pad)) = pads.get(n) else {
                return TrackInput::default();
            };
            let base = stick(pad.get(GamepadAxis::LeftStickY).unwrap_or(0.0));
            let steer = -stick(pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0)) - pad.dpad().x;
            let left_trigger = pad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0);
            let right_trigger = pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
            TrackInput {
                left: (base - steer + left_trigger).clamp(-1.0, 1.0),
                right: (base + steer + right_trigger).clamp(-1.0, 1.0),
            }
        }
    }
}

// Foot wish for ONE source, world-space, length `<= 1`.
pub fn walk_wish_for(
    source: crate::players::PlayerInputSource,
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> Vec2 {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => {
            let down = |c: KeyCode| keys.pressed(c);
            let wish = Vec2::new(
                ((down(KeyCode::KeyD) || down(KeyCode::ArrowRight)) as i8
                    - (down(KeyCode::KeyA) || down(KeyCode::ArrowLeft)) as i8)
                    as f32,
                ((down(KeyCode::KeyW) || down(KeyCode::ArrowUp)) as i8
                    - (down(KeyCode::KeyS) || down(KeyCode::ArrowDown)) as i8)
                    as f32,
            );
            if wish.length_squared() > 1.0 {
                wish.normalize()
            } else {
                wish
            }
        }
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            let Some((_, pad)) = pads.get(n) else {
                return Vec2::ZERO;
            };
            let mut wish = Vec2::new(
                stick(pad.get(GamepadAxis::LeftStickX).unwrap_or(0.0)),
                stick(pad.get(GamepadAxis::LeftStickY).unwrap_or(0.0)),
            );
            wish += pad.dpad();
            if wish.length_squared() > 1.0 {
                wish = wish.normalize();
            }
            wish
        }
    }
}

// Hop in/out edge for ONE source: keyboard owners use `E` (unless typing),
// pad owners use that pad's `A`/South.
pub fn enter_exit_for(
    source: crate::players::PlayerInputSource,
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> bool {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => !typing && keys.just_pressed(KeyCode::KeyE),
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            pads.get(n)
                .is_some_and(|(_, pad)| pad.just_pressed(GamepadButton::West))
        }
    }
}

// Mission interaction: keyboard `F` or that player's pad `B`/East.
pub fn interact_for(
    source: crate::players::PlayerInputSource,
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> bool {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => !typing && keys.just_pressed(KeyCode::KeyF),
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            pads.get(n)
                .is_some_and(|(_, pad)| pad.just_pressed(GamepadButton::East))
        }
    }
}

// Light-toggle edge for ONE source: that pad's `Y`/North. Keyboard owners
// have no pad button — they use the `L` lighting window instead.
pub fn light_toggle_pressed(
    source: crate::players::PlayerInputSource,
    gamepads: &Query<(Entity, &Gamepad)>,
) -> bool {
    use crate::players::PlayerInputSource as Src;
    match source {
        Src::Keyboard => false,
        Src::Gamepad(n) => {
            let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
            pads.sort_by_key(|(e, _)| e.to_bits());
            pads.get(n)
                .is_some_and(|(_, pad)| pad.just_pressed(GamepadButton::North))
        }
    }
}

// True while an egui text field owns the keyboard (typing a road name,
// filename, …) — the only case where game hotkeys (`E`, `P`, `1`-`4`,
// WASD-pan, Ctrl+Z/S) must yield.
//
// Deliberately narrower than `EguiWantsInput::wants_keyboard_input()`,
// which is true for ANY focused widget: clicking a button (inventory
// `+1`, vehicle `Drive →`, …) focuses it, and the old gate then swallowed
// hotkeys until focus happened to clear. No egui context yet (startup,
// headless) reads as not typing — never a panic.
pub fn typing_in_text_field(contexts: &mut EguiContexts) -> bool {
    contexts
        .ctx_mut()
        .map(|ctx| ctx.text_edit_focused())
        .unwrap_or(false)
}

// Hop in/out edge trigger: `E` (unless an egui text field owns the
// keyboard) or pad `X`/West.
pub fn enter_exit_pressed(
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    gamepads: &Query<&Gamepad>,
) -> bool {
    if !typing && keys.just_pressed(KeyCode::KeyE) {
        return true;
    }
    if let Some(pad) = first_pad(gamepads) {
        if pad.just_pressed(GamepadButton::West) {
            return true;
        }
    }
    false
}
