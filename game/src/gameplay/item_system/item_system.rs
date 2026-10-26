//! Usable-item orchestration (`item_system.rs`).
//!
//! Thin glue over the focused pieces: given the hotbar + defs + avatar
//! state, can this player fire right now, and if so what bullet leaves the
//! muzzle? The Bevy bridge (`game/src/usable_items.rs`) owns rendering +
//! input; everything decision-shaped lives here so it stays unit-tested
//! without a window.
//!
//! House rules (locked with the player):
//! - Guns fire **on foot only** (never from behind the wheel).
//! - The player machine gun uses configurable ammo and overheat limits.
//! - Bullets are **visual-only** (no damage/collision yet — `damage` and
//!   `owner` ride along for the future combat pass).

use super::item_defs::{UsableItemDefs, UsableKind};
use super::item_hotbar::Hotbar;
use super::item_gun::MachineGunSettings;
use super::item_projectile::Projectile;
use super::item_aim::{gun_hold_pos, muzzle_tip_pos};

/// Canonical art paths (under root `assets/`) — also the `GunDef` defaults.
/// The Bevy bridge pre-loads these; missing files log a Bevy asset error
/// (degraded, never a crash).
pub const GUN_FILE_FALLBACK: &str =
    "2D/world/objects/misc/semi_automatic_machine_gun_with_handle_left.png";
pub const BULLET_FILE_FALLBACK: &str = "2D/world/objects/misc/bullet1.png";

/// Default machine-gun inventory id (matches `data/items.xml` + starter sack).
pub const MACHINE_GUN_ITEM_ID: i32 = 60;

/// True when the highlighted hotbar slot holds a gun AND the player is on
/// foot (the only firing stance in v1).
pub fn can_fire(defs: &UsableItemDefs, hotbar: &Hotbar, on_foot: bool) -> bool {
    if !on_foot {
        return false;
    }
    let Some(item_id) = hotbar.selected_item() else {
        return false;
    };
    matches!(
        defs.get(item_id).map(|d| d.kind),
        Some(UsableKind::Gun)
    )
}

/// Build the next bullet for a confirmed trigger pull: cooldown gate +
/// muzzle spawn + spread. Returns None when the gun isn't ready, the stance
/// is wrong, or the selected slot isn't a gun. `trigger_held` vs the def's
/// `auto_fire` decides hold-to-spray vs. edge-only (the bridge passes the
/// right edge for semi-auto; auto guns pass `trigger_held = held`).
pub fn fire_bullet(
    defs: &UsableItemDefs,
    hotbar: &Hotbar,
    gun: &mut super::item_gun::GunState,
    player_x: f32,
    player_y: f32,
    aim: f32,
    owner: u8,
    on_foot: bool,
    trigger_held: bool,
    trigger_edge: bool,
) -> Option<Projectile> {
    fire_bullet_with_settings(
        defs,
        hotbar,
        gun,
        player_x,
        player_y,
        aim,
        owner,
        on_foot,
        trigger_held,
        trigger_edge,
        &MachineGunSettings::default(),
    )
}

pub fn fire_bullet_with_settings(
    defs: &UsableItemDefs,
    hotbar: &Hotbar,
    gun: &mut super::item_gun::GunState,
    player_x: f32,
    player_y: f32,
    aim: f32,
    owner: u8,
    on_foot: bool,
    trigger_held: bool,
    trigger_edge: bool,
    machine_gun_settings: &MachineGunSettings,
) -> Option<Projectile> {
    if !on_foot || !aim.is_finite() {
        return None;
    }
    let item_id = hotbar.selected_item()?;
    let def = defs.get(item_id)?;
    if def.kind != UsableKind::Gun {
        return None;
    }
    let tuning = def.gun.as_ref()?;
    let want_shot = if tuning.auto_fire {
        trigger_held
    } else {
        trigger_edge
    };
    if !want_shot {
        return None;
    }
    let fired = if item_id == MACHINE_GUN_ITEM_ID {
        gun.try_fire_with_limits(tuning.fire_interval, machine_gun_settings)
    } else {
        gun.try_fire(tuning.fire_interval)
    };
    if !fired {
        return None;
    }
    // Deterministic-ish spread without an RNG dependency: alternate sides
    // per shot from the cooldown residue (even spray, zero new deps).
    let spread_rad = tuning.spread_deg.to_radians();
    let jitter = if spread_rad > 0.0 {
        let side = if (gun.cooldown() * 1000.0) as i64 % 2 == 0 {
            1.0
        } else {
            -1.0
        };
        side * spread_rad * 0.5
    } else {
        0.0
    };
    // Hip-held gun: the hold sits half the muzzle offset forward + the
    // side offset right of the walker; bullets leave the gun's nose.
    let half = tuning.muzzle_offset.max(0.0) * 0.5;
    let (hx, hy) = gun_hold_pos(player_x, player_y, aim, half, tuning.side_offset);
    let (tx, ty) = muzzle_tip_pos(hx, hy, aim, half);
    Some(Projectile::spawn_at(
        tx,
        ty,
        aim + jitter,
        tuning.bullet_speed,
        tuning.damage,
        tuning.bullet_lifetime,
        owner,
    ))
}

/// Bullet art for the selected slot's gun (falls back to the built-in).
pub fn bullet_art_for(defs: &UsableItemDefs, hotbar: &Hotbar) -> String {
    hotbar
        .selected_item()
        .and_then(|id| defs.get(id))
        .and_then(|d| d.gun.as_ref())
        .map(|g| g.bullet_art.clone())
        .unwrap_or_else(|| BULLET_FILE_FALLBACK.to_string())
}

#[cfg(test)]
mod item_system_tests {
    use super::*;
    use crate::item_system::item_defs::UsableItemDefs;
    use crate::item_system::item_gun::GunState;
    use std::sync::Arc;

    fn gun_defs() -> UsableItemDefs {
        let mut defs = UsableItemDefs::empty();
        let warn: super::super::item_defs::WarnSink = Arc::new(|_| {});
        defs.load_str(
            r#"<usable_items><usable_item><item_id>60</item_id><name>machine gun</name>
               <kind>gun</kind><gun fire_interval="0.12" /></usable_item></usable_items>"#,
            &warn,
        );
        defs
    }

    #[test]
    fn firing_needs_gun_and_feet() {
        let defs = gun_defs();
        let bar = Hotbar::with_starter(60);
        assert!(can_fire(&defs, &bar, true));
        assert!(!can_fire(&defs, &bar, false)); // driving: never
        let mut empty = Hotbar::empty();
        empty.select(4);
        assert!(!can_fire(&defs, &empty, true)); // empty slot: nothing
    }

    #[test]
    fn auto_gun_sprays_while_held() {
        let defs = gun_defs();
        let bar = Hotbar::with_starter(60);
        let mut gun = GunState::new();
        let shot = fire_bullet(&defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false);
        assert!(shot.is_some());
        // Still held but gated: no second bullet this same instant.
        let gated = fire_bullet(&defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false);
        assert!(gated.is_none());
        gun.tick(0.12);
        let spray = fire_bullet(&defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false);
        assert!(spray.is_some());
    }

    #[test]
    fn machine_gun_firing_obeys_overheat_limits() {
        let defs = gun_defs();
        let bar = Hotbar::with_starter(60);
        let mut gun = GunState::new();
        let settings = MachineGunSettings {
            infinite_ammo: true,
            shots_before_overheat: 1,
            overheat_cooldown: 0.5,
            ..MachineGunSettings::default()
        };
        assert!(
            fire_bullet_with_settings(
                &defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false, &settings
            )
            .is_some()
        );
        assert!(
            fire_bullet_with_settings(
                &defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false, &settings
            )
            .is_none()
        );
        gun.tick(settings.overheat_cooldown);
        assert!(
            fire_bullet_with_settings(
                &defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, true, false, &settings
            )
            .is_some()
        );
    }

    #[test]
    fn bullets_leave_the_hip_held_muzzle() {
        // Defaults: muzzle 42px forward, 14px right of the walker. Aiming
        // +X from (100, 50) the tip sits at (142, 36).
        let defs = gun_defs();
        let bar = Hotbar::with_starter(60);
        let mut gun = GunState::new();
        let shot = fire_bullet(&defs, &bar, &mut gun, 100.0, 50.0, 0.0, 0, true, true, true)
            .expect("held trigger fires");
        assert!((shot.pos.0 - 142.0).abs() < 1e-3, "tip: {:?}", shot.pos);
        assert!((shot.pos.1 - 36.0).abs() < 1e-3, "tip: {:?}", shot.pos);
    }

    #[test]
    fn no_shot_without_trigger_or_stance() {        let defs = gun_defs();
        let bar = Hotbar::with_starter(60);
        let mut gun = GunState::new();
        assert!(fire_bullet(&defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, true, false, false).is_none());
        assert!(fire_bullet(&defs, &bar, &mut gun, 0.0, 0.0, 0.0, 0, false, true, true).is_none());
    }
}
