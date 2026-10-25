//! Gun fire-rate gate (`item_gun.rs`).
//!
//! One [`GunState`] per player holding a gun: a cooldown timer the Bevy
//! bridge ticks every frame. [`GunState::try_fire`] returns true exactly
//! when a shot may leave the muzzle (auto weapons: call it every frame while
//! the trigger is held; semi-auto: call it on the trigger edge).
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::item_system::item_gun::GunState;
//! let mut gun = GunState::new();
//! assert!(gun.try_fire(0.12)); // first squeeze always fires
//! assert!(!gun.try_fire(0.12)); // …then the 120ms gate holds
//! gun.tick(0.12);
//! assert!(gun.try_fire(0.12));
//! ```

/// Fire-rate cooldown for one held gun.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GunState {
    cooldown: f32,
}

impl Default for GunState {
    fn default() -> Self {
        Self::new()
    }
}

impl GunState {
    /// Fresh gun, ready to fire.
    pub fn new() -> Self {
        GunState { cooldown: 0.0 }
    }

    /// Seconds until the next shot may fire (0 = ready).
    pub fn cooldown(&self) -> f32 {
        self.cooldown.max(0.0)
    }

    /// True when a shot may fire right now.
    pub fn ready(&self) -> bool {
        self.cooldown <= 0.0
    }

    /// Cool the gun by `dt` seconds. Garbage / negative `dt` is ignored.
    pub fn tick(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
    }

    /// Attempt a shot with `fire_interval` seconds between rounds.
    /// Returns true (and re-arms the cooldown) when ready; false otherwise.
    /// Non-positive / garbage intervals coerce to a snappy 0.1s default.
    pub fn try_fire(&mut self, fire_interval: f32) -> bool {
        if self.cooldown > 0.0 {
            return false;
        }
        let interval = if fire_interval.is_finite() && fire_interval > 0.0 {
            fire_interval.clamp(0.02, 5.0)
        } else {
            0.1
        };
        self.cooldown = interval;
        true
    }
}

#[cfg(test)]
mod item_gun_tests {
    use super::*;

    #[test]
    fn first_squeeze_fires_then_gates() {
        let mut gun = GunState::new();
        assert!(gun.ready());
        assert!(gun.try_fire(0.12));
        assert!(!gun.ready());
        assert!(!gun.try_fire(0.12));
    }

    #[test]
    fn cooling_rearms() {
        let mut gun = GunState::new();
        assert!(gun.try_fire(0.2));
        gun.tick(0.1);
        assert!(!gun.ready());
        gun.tick(0.1);
        assert!(gun.ready());
        assert!(gun.try_fire(0.2));
    }

    #[test]
    fn machine_gun_rate_over_a_second() {
        // 0.12s interval ≈ 8 shots/sec while held: tick in 60Hz frames.
        let mut gun = GunState::new();
        let mut shots = 0;
        for _ in 0..60 {
            gun.tick(1.0 / 60.0);
            if gun.try_fire(0.12) {
                shots += 1;
            }
        }
        assert!((5..=10).contains(&shots), "shots: {shots}");
    }

    #[test]
    fn garbage_inputs_never_stick() {
        let mut gun = GunState::new();
        gun.tick(f32::NAN);
        gun.tick(-1.0);
        assert!(gun.ready());
        assert!(gun.try_fire(f32::NAN));
        assert!(!gun.ready());
        assert!((gun.cooldown() - 0.1).abs() < 1e-6);
    }
}
