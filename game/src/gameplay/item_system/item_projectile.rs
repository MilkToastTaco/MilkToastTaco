//! Projectiles (`item_projectile.rs`).
//!
//! Bullets are visual-only for now (no collision/damage — the hooks are
//! here: `damage` + `owner` ride along for the future combat pass). Pure
//! straight-line flight: spawn at the muzzle along the aim bearing, glide
//! until `age >= lifetime`, then despawn.
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::item_system::item_projectile::Projectile;
//! let mut b = Projectile::spawn(0.0, 0.0, 0.0, 900.0, 10.0, 1.1, 40.0, 0);
//! b.step(1.0 / 60.0);
//! assert!(b.alive());
//! ```

/// One live bullet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projectile {
    /// World pos, px (Y-up, same world as walking/driving).
    pub pos: (f32, f32),
    /// Constant velocity, px/s.
    pub vel: (f32, f32),
    /// Seconds since spawn.
    pub age: f32,
    /// Seconds until despawn.
    pub lifetime: f32,
    /// Nominal damage (visual-only today; future combat reads this).
    pub damage: f32,
    /// Owning couch slot (`PlayerId.0`) for future friendly-fire rules.
    pub owner: u8,
}

impl Projectile {
    /// Spawn at the muzzle: `muzzle_offset` px out from the player along
    /// `aim`, flying at `speed` px/s. Garbage speed/lifetime coerce to sane
    /// minimums (never a frozen or immortal bullet).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        player_x: f32,
        player_y: f32,
        aim: f32,
        speed: f32,
        damage: f32,
        lifetime: f32,
        muzzle_offset: f32,
        owner: u8,
    ) -> Self {
        let aim = if aim.is_finite() { aim } else { 0.0 };
        let speed = if speed.is_finite() {
            speed.max(1.0)
        } else {
            500.0
        };
        let lifetime = if lifetime.is_finite() {
            lifetime.clamp(0.05, 10.0)
        } else {
            1.0
        };
        let offset = if muzzle_offset.is_finite() {
            muzzle_offset.max(0.0)
        } else {
            0.0
        };
        let px = if player_x.is_finite() { player_x } else { 0.0 };
        let py = if player_y.is_finite() { player_y } else { 0.0 };
        Self::spawn_at(
            px + aim.cos() * offset,
            py + aim.sin() * offset,
            aim,
            speed,
            damage,
            lifetime,
            owner,
        )
    }

    /// Spawn at an explicit muzzle position (e.g. the tip of a hip-held gun
    /// — see `item_aim::muzzle_tip_pos`). Same coercion rules as [`Self::spawn`].
    pub fn spawn_at(
        muzzle_x: f32,
        muzzle_y: f32,
        aim: f32,
        speed: f32,
        damage: f32,
        lifetime: f32,
        owner: u8,
    ) -> Self {
        let aim = if aim.is_finite() { aim } else { 0.0 };
        let speed = if speed.is_finite() {
            speed.max(1.0)
        } else {
            500.0
        };
        let lifetime = if lifetime.is_finite() {
            lifetime.clamp(0.05, 10.0)
        } else {
            1.0
        };
        Projectile {
            pos: (
                if muzzle_x.is_finite() { muzzle_x } else { 0.0 },
                if muzzle_y.is_finite() { muzzle_y } else { 0.0 },
            ),
            vel: (aim.cos() * speed, aim.sin() * speed),
            age: 0.0,
            lifetime,
            damage: if damage.is_finite() {
                damage.max(0.0)
            } else {
                0.0
            },
            owner,
        }
    }

    /// Advance by `dt` seconds. Non-positive / garbage `dt` is a no-op.
    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.pos.0 += self.vel.0 * dt;
        self.pos.1 += self.vel.1 * dt;
        self.age += dt;
    }

    /// True while the bullet should still fly.
    pub fn alive(&self) -> bool {
        self.age < self.lifetime
    }

    /// Pace along the ground, px/s (HUD/debug).
    pub fn pace(&self) -> f32 {
        (self.vel.0 * self.vel.0 + self.vel.1 * self.vel.1).sqrt()
    }
}

/// Advance every bullet by `dt`, dropping the expired ones. Pure helper so
/// the Bevy bridge stays a thin renderer.
pub fn step_all(bullets: &mut Vec<Projectile>, dt: f32) {
    for b in bullets.iter_mut() {
        b.step(dt);
    }
    bullets.retain(|b| b.alive());
}

#[cfg(test)]
mod item_projectile_tests {
    use super::*;

    #[test]
    fn spawns_at_muzzle_flying_along_aim() {
        let b = Projectile::spawn(100.0, 50.0, 0.0, 900.0, 10.0, 1.1, 40.0, 0);
        assert!((b.pos.0 - 140.0).abs() < 1e-4);
        assert!((b.pos.1 - 50.0).abs() < 1e-4);
        assert!((b.vel.0 - 900.0).abs() < 1e-3);
        assert!(b.vel.1.abs() < 1e-3);
        assert!(b.alive());
    }

    #[test]
    fn expires_after_lifetime() {
        let mut b = Projectile::spawn(0.0, 0.0, 0.0, 900.0, 10.0, 0.5, 40.0, 0);
        b.step(0.49);
        assert!(b.alive());
        b.step(0.02);
        assert!(!b.alive());
    }

    #[test]
    fn step_moves_by_velocity() {
        let mut b = Projectile::spawn(0.0, 0.0, 0.0, 100.0, 0.0, 5.0, 0.0, 1);
        b.step(0.5);
        assert!((b.pos.0 - 50.0).abs() < 1e-3);
        assert!((b.pace() - 100.0).abs() < 1e-3);
    }

    #[test]
    fn garbage_inputs_stay_sane() {
        let b = Projectile::spawn(
            f32::NAN,
            0.0,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            0,
        );
        assert!(b.pos.0.is_finite() && b.pos.1.is_finite());
        assert!(b.alive());
        let mut b = b;
        b.step(f32::NAN);
        b.step(-1.0);
        assert!(b.age.abs() < 1e-6);
    }

    #[test]
    fn step_all_drops_the_dead() {
        let mut v = vec![
            Projectile::spawn(0.0, 0.0, 0.0, 100.0, 0.0, 5.0, 0.0, 0),
            Projectile::spawn(0.0, 0.0, 0.0, 100.0, 0.0, 0.01, 0.0, 0),
        ];
        step_all(&mut v, 0.05);
        assert_eq!(v.len(), 1);
    }
}
