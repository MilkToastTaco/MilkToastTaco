//! Unified keyboard + gamepad input (`input`).
//!
//! Driving and walking read both devices every frame; menus stay
//! keyboard-only for now. Keyboard keeps its historic bindings (WASD +
//! arrows for both car and feet, `E` to hop in/out); the pad mirrors them:
//! left stick steers / walks (stick-Y up = gas / walk-away), `RT`/`LT`
//! work the pedals, `A`/South hops in/out.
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
        // Pedals: analog triggers first, stick-Y (up = gas) as fallback.
        let rt = pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
        let lt = pad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0);
        let pedals = (rt - lt).clamp(-1.0, 1.0);
        let stick_gas = stick(pad.get(GamepadAxis::LeftStickY).unwrap_or(0.0));
        let dpad = pad.dpad();
        out.steer = (out.steer + steer).clamp(-1.0, 1.0);
        out.throttle = (out.throttle + pedals + stick_gas + dpad.y).clamp(-1.0, 1.0);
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
// keyboard) or pad `A`/South.
pub fn enter_exit_pressed(
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    gamepads: &Query<&Gamepad>,
) -> bool {
    if !typing && keys.just_pressed(KeyCode::KeyE) {
        return true;
    }
    if let Some(pad) = first_pad(gamepads) {
        if pad.just_pressed(GamepadButton::South) {
            return true;
        }
    }
    false
}


