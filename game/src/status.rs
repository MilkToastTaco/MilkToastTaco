//! Per-player live state (`status`).
//!
//! The home for individual player state that future systems manage: health
//! today (damage / heal / down), stamina / effects / buffs tomorrow. One
//! [`PlayerStatus`] component rides on each player entity (see
//! [`crate::players`]), keyed by [`PlayerId`](crate::players::PlayerId) like
//! every other body — a future health system reads and writes THIS
//! component instead of inventing a new singleton or a parallel roster.
//!
//! Rules for future state arms (health now, more later):
//! - One component per concern on the player entity (never a `Resource`).
//! - Mutations go through small pure helpers here (`damage`, `heal`, …)
//!   with garbage-in clamping (NaN / infinities / negatives never corrupt).
//! - HUD (status bar hearts, nametags) only READS — it never heals.
//!
//! [`PlayerStatus`] holds the health; the KNOCKDOWN that follows it lives
//! in [`crate::downed`]: a player at zero health goes down, cannot move,
//! pays the hospital fee and comes back at their spawn point after a
//! while. Nothing damages players but bullets today, so health only ticks
//! down if something calls [`PlayerStatus::damage`]. The status bar
//! already shows `♥100` per player so regressions show up instantly.

use bevy::prelude::*;

// Full-health ceiling for a fresh player.
pub const MAX_HEALTH: f32 = 100.0;

// Live per-player state. A component on the player entity.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PlayerStatus {
    pub health: f32,
    pub max_health: f32,
}

impl Default for PlayerStatus {
    fn default() -> Self {
        PlayerStatus {
            health: MAX_HEALTH,
            max_health: MAX_HEALTH.max(1.0),
        }
    }
}

impl PlayerStatus {
    // Lose `amount` health, floored at 0. Non-finite / negative amounts are
    // ignored (never a heal-by-NaN, never damage-by-garbage).
    pub fn damage(&mut self, amount: f32) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        self.health = (self.health - amount).max(0.0);
    }

    // Regain `amount` health, capped at max. Same garbage rules as damage.
    pub fn heal(&mut self, amount: f32) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        self.health = (self.health + amount).min(self.max_health.max(0.0));
    }

    // True at zero health (future systems decide what "down" means —
    // respawn, spectate, slow walk — this only reports).
    pub fn is_down(&self) -> bool {
        self.health <= 0.0
    }

    // 0..1 health fraction for bars (NaN-safe: garbage reads as empty).
    pub fn fraction(&self) -> f32 {
        let max = self.max_health;
        if !max.is_finite() || max <= 0.0 || !self.health.is_finite() {
            return 0.0;
        }
        (self.health / max).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn fresh_player_is_full_health() {
        let s = PlayerStatus::default();
        assert_eq!(s.health, MAX_HEALTH);
        assert!(!s.is_down());
        assert!((s.fraction() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn damage_floors_at_zero_and_flags_down() {
        let mut s = PlayerStatus::default();
        s.damage(30.0);
        assert!((s.health - 70.0).abs() < 1e-6);
        assert!(!s.is_down());
        s.damage(999.0);
        assert_eq!(s.health, 0.0);
        assert!(s.is_down());
        assert_eq!(s.fraction(), 0.0);
    }

    #[test]
    fn heal_caps_at_max() {
        let mut s = PlayerStatus::default();
        s.damage(50.0);
        s.heal(20.0);
        assert!((s.health - 70.0).abs() < 1e-6);
        s.heal(999.0);
        assert_eq!(s.health, s.max_health);
    }

    #[test]
    fn garbage_amounts_never_corrupt() {
        let mut s = PlayerStatus::default();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0, 0.0] {
            s.damage(bad);
            s.heal(bad);
        }
        assert_eq!(s.health, MAX_HEALTH);
        assert!(!s.is_down());
        // Degenerate max reads as empty, never NaN.
        let broken = PlayerStatus {
            health: 50.0,
            max_health: 0.0,
        };
        assert_eq!(broken.fraction(), 0.0);
    }
}
