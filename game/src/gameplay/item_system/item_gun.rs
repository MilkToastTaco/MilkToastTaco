//! Gun fire-rate gate (`item_gun.rs`).
//!
//! One [`GunState`] per player holding a gun: cooldown, ammo, and overheat
//! state the Bevy bridge ticks every frame. [`GunState::try_fire`] returns true exactly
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

/// Configurable ammunition and overheat limits for the player machine gun.
#[derive(bevy::prelude::Resource, Debug, Clone, Copy, PartialEq)]
pub struct MachineGunSettings {
    pub infinite_ammo: bool,
    pub ammo_capacity: u32,
    pub shots_before_overheat: u32,
    pub overheat_cooldown: f32,
}

impl Default for MachineGunSettings {
    fn default() -> Self {
        Self {
            infinite_ammo: false,
            ammo_capacity: 240,
            shots_before_overheat: 40,
            overheat_cooldown: 2.0,
        }
    }
}

impl MachineGunSettings {
    pub fn normalize(&mut self) {
        self.ammo_capacity = self.ammo_capacity.clamp(1, 1200);
        self.shots_before_overheat = self.shots_before_overheat.clamp(1, 100);
        self.overheat_cooldown = if self.overheat_cooldown.is_finite() {
            self.overheat_cooldown.clamp(0.5, 10.0)
        } else {
            Self::default().overheat_cooldown
        };
    }
}

/// Per-player fire-rate, ammo, and overheat state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GunState {
    cooldown: f32,
    ammo_remaining: Option<u32>,
    ammo_capacity: u32,
    shots_since_cooling: u32,
    overheat_remaining: f32,
}

impl Default for GunState {
    fn default() -> Self {
        Self::new()
    }
}

impl GunState {
    /// Fresh gun, ready to fire.
    pub fn new() -> Self {
        GunState {
            cooldown: 0.0,
            ammo_remaining: None,
            ammo_capacity: 0,
            shots_since_cooling: 0,
            overheat_remaining: 0.0,
        }
    }

    /// Seconds until the next shot may fire (0 = ready).
    pub fn cooldown(&self) -> f32 {
        self.cooldown.max(0.0)
    }

    /// True when a shot may fire right now.
    pub fn ready(&self) -> bool {
        self.cooldown <= 0.0 && self.overheat_remaining <= 0.0
    }

    /// Cool the gun by `dt` seconds. Garbage / negative `dt` is ignored.
    pub fn tick(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
        self.overheat_remaining = (self.overheat_remaining - dt).max(0.0);
        if self.overheat_remaining == 0.0 {
            self.shots_since_cooling = 0;
        }
    }

    /// Attempt a shot with `fire_interval` seconds between rounds.
    /// Returns true (and re-arms the cooldown) when ready; false otherwise.
    /// Non-positive / garbage intervals coerce to a snappy 0.1s default.
    pub fn try_fire(&mut self, fire_interval: f32) -> bool {
        if !self.ready() {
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

    /// Attempt a player machine-gun shot while enforcing its configured
    /// ammunition and overheat limits.
    pub fn try_fire_with_limits(
        &mut self,
        fire_interval: f32,
        settings: &MachineGunSettings,
    ) -> bool {
        if self.ammo_remaining.is_none() {
            self.ammo_remaining = Some(settings.ammo_capacity);
            self.ammo_capacity = settings.ammo_capacity;
        } else if self.ammo_capacity != settings.ammo_capacity {
            self.ammo_capacity = settings.ammo_capacity;
            self.ammo_remaining = self.ammo_remaining.map(|ammo| ammo.min(self.ammo_capacity));
        }
        if !self.ready()
            || (!settings.infinite_ammo && self.ammo_remaining.unwrap_or_default() == 0)
            || !self.try_fire(fire_interval)
        {
            return false;
        }
        if !settings.infinite_ammo {
            self.ammo_remaining = self.ammo_remaining.map(|ammo| ammo.saturating_sub(1));
        }
        self.shots_since_cooling = self.shots_since_cooling.saturating_add(1);
        if self.shots_since_cooling >= settings.shots_before_overheat {
            self.overheat_remaining = settings.overheat_cooldown;
        }
        true
    }

    pub fn ammo_remaining(&self, settings: &MachineGunSettings) -> u32 {
        self.ammo_remaining
            .unwrap_or(settings.ammo_capacity)
            .min(settings.ammo_capacity)
    }

    pub fn shots_since_cooling(&self) -> u32 {
        self.shots_since_cooling
    }

    pub fn overheat_remaining(&self) -> f32 {
        self.overheat_remaining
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

    #[test]
    fn finite_ammo_stops_firing_at_zero_and_infinite_ammo_does_not_deplete() {
        let settings = MachineGunSettings {
            ammo_capacity: 2,
            ..MachineGunSettings::default()
        };
        let mut gun = GunState::new();
        assert!(gun.try_fire_with_limits(0.1, &settings));
        gun.tick(0.1);
        assert!(gun.try_fire_with_limits(0.1, &settings));
        assert_eq!(gun.ammo_remaining(&settings), 0);
        gun.tick(0.1);
        assert!(!gun.try_fire_with_limits(0.1, &settings));

        let infinite = MachineGunSettings {
            infinite_ammo: true,
            ..settings
        };
        let mut gun = GunState::new();
        for _ in 0..3 {
            assert!(gun.try_fire_with_limits(0.1, &infinite));
            gun.tick(0.1);
        }
        assert_eq!(gun.ammo_remaining(&infinite), 2);
    }

    #[test]
    fn reaching_burst_limit_triggers_a_cooldown_then_resets_heat() {
        let settings = MachineGunSettings {
            shots_before_overheat: 2,
            overheat_cooldown: 1.0,
            ..MachineGunSettings::default()
        };
        let mut gun = GunState::new();
        assert!(gun.try_fire_with_limits(0.1, &settings));
        gun.tick(0.1);
        assert!(gun.try_fire_with_limits(0.1, &settings));
        assert!(!gun.ready());
        assert!(!gun.try_fire_with_limits(0.1, &settings));
        gun.tick(1.0);
        assert_eq!(gun.shots_since_cooling(), 0);
        assert!(gun.ready());
        assert!(gun.try_fire_with_limits(0.1, &settings));
    }

    #[test]
    fn machine_gun_settings_normalize_limits_and_garbage_cooldown() {
        let mut settings = MachineGunSettings {
            ammo_capacity: 0,
            shots_before_overheat: 500,
            overheat_cooldown: f32::NAN,
            ..MachineGunSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.ammo_capacity, 1);
        assert_eq!(settings.shots_before_overheat, 100);
        assert_eq!(
            settings.overheat_cooldown,
            MachineGunSettings::default().overheat_cooldown
        );
    }
}
