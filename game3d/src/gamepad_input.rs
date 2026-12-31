//! Shared single-player gamepad input helpers for Game3D.

use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::prelude::*;

pub(crate) const STICK_DEADZONE: f32 = 0.15;
pub(crate) const CAMERA_LOOK_SPEED: f32 = 2.8;
pub(crate) const INTERACTION_STICK_SPEED: f32 = 180.0;
pub(crate) const TRIGGER_THRESHOLD: f32 = 0.5;

pub(crate) fn first_gamepad<'a>(gamepads: &'a Query<'_, '_, &Gamepad>) -> Option<&'a Gamepad> {
    gamepads.iter().next()
}

pub(crate) fn left_stick(gamepads: &Query<&Gamepad>) -> Vec2 {
    stick(gamepads, GamepadAxis::LeftStickX, GamepadAxis::LeftStickY)
}

pub(crate) fn right_stick(gamepads: &Query<&Gamepad>) -> Vec2 {
    stick(gamepads, GamepadAxis::RightStickX, GamepadAxis::RightStickY)
}

fn stick(gamepads: &Query<&Gamepad>, x_axis: GamepadAxis, y_axis: GamepadAxis) -> Vec2 {
    let Some(gamepad) = first_gamepad(gamepads) else {
        return Vec2::ZERO;
    };
    deadzone_stick(Vec2::new(
        gamepad.get(x_axis).unwrap_or(0.0),
        gamepad.get(y_axis).unwrap_or(0.0),
    ))
}

pub(crate) fn button_just_pressed(gamepads: &Query<&Gamepad>, button: GamepadButton) -> bool {
    first_gamepad(gamepads).is_some_and(|gamepad| gamepad.just_pressed(button))
}

pub(crate) fn button_pressed(gamepads: &Query<&Gamepad>, button: GamepadButton) -> bool {
    first_gamepad(gamepads)
        .and_then(|gamepad| gamepad.get(button))
        .is_some_and(trigger_active)
}

fn trigger_active(value: f32) -> bool {
    value.is_finite() && value >= TRIGGER_THRESHOLD
}

pub(crate) fn trigger_axis(gamepads: &Query<&Gamepad>) -> f32 {
    first_gamepad(gamepads)
        .map(|gamepad| {
            (gamepad.get(GamepadButton::RightTrigger2).unwrap_or(0.0)
                - gamepad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0))
            .clamp(-1.0, 1.0)
        })
        .unwrap_or(0.0)
}

fn deadzone_stick(value: Vec2) -> Vec2 {
    let value = Vec2::new(
        if value.x.is_finite() {
            value.x.clamp(-1.0, 1.0)
        } else {
            0.0
        },
        if value.y.is_finite() {
            value.y.clamp(-1.0, 1.0)
        } else {
            0.0
        },
    );
    let length = value.length();
    let magnitude = length.min(1.0);
    if magnitude <= STICK_DEADZONE {
        return Vec2::ZERO;
    }

    value / length * ((magnitude - STICK_DEADZONE) / (1.0 - STICK_DEADZONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_deadzone_rescales_and_clamps() {
        assert_eq!(deadzone_stick(Vec2::splat(0.1)), Vec2::ZERO);
        assert!((deadzone_stick(Vec2::new(0.575, 0.0)).x - 0.5).abs() < 1e-6);
        assert!((deadzone_stick(Vec2::ONE).length() - 1.0).abs() < 1e-6);
        assert_eq!(
            deadzone_stick(Vec2::new(f32::NAN, f32::INFINITY)),
            Vec2::ZERO
        );
    }

    #[test]
    fn interaction_trigger_uses_a_clear_press_threshold() {
        assert!(!trigger_active(TRIGGER_THRESHOLD - 0.01));
        assert!(trigger_active(TRIGGER_THRESHOLD));
        assert!(!trigger_active(f32::NAN));
    }
}
