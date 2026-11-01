//! Arcade top-down tuning (`vehicle_arcade.rs`).
//!
//! Bridges the data-driven vehicle sim (`data/vehicles/*/*.xml`) and the
//! Bevy freeroam driving model (`game/src/drive.rs`).
//!
//! Each `<vehicle>` may carry one optional block:
//!
//! ```xml
//! <arcade max_forward="460" max_reverse="150" accel="340" brake="620"
//!         rolling_drag="60" speed_drag="1.8" wheelbase_px="105"
//!         lateral_grip="9" steer_deadband="30" grip_ramp="95"
//!         high_speed_fade="0.35" max_steer_angle_deg="38"
//!         steer_speed_deg_s="200" steer_return_deg_s="300"
//!         sprite_scale="1.0" sprite_rotation_deg="-180" />
//! ```
//!
//! Headlight mount (night driving cone in `game/src/lighting.rs`) lives on
//! the same block so one `<arcade>` holds the whole top-down look:
//!
//! ```xml
//! <arcade headlight_forward_px="120" headlight_side_px="0"
//!         headlight_radius_px="1000" headlight_inner_deg="42"
//!         headlight_outer_deg="88" />
//! ```
//!
//! - `headlight_forward_px` = cone origin ahead of the vehicle center along
//!   travel (bumper-ish; default 120). `headlight_side_px` = lateral offset
//!   (+ = left of travel; default 0).
//! - `headlight_radius_px` = cone throw in px (default 1000).
//! - `headlight_inner_deg` / `headlight_outer_deg` = cone spread in degrees
//!   (hot core / falloff edge; defaults 42 / 88).
//! - Every attribute is optional — unstated ones keep the defaults above.
//!
//! - `<drive .../>` is accepted as an alias (merged; `<arcade>` wins).
//! - Every attribute is optional. Missing values fall back to the
//!   [`DriveParams`](crate::drive::DriveParams)-compatible defaults below,
//!   or — when the whole block is absent — are derived from the sim itself:
//!   straight-line pace from `<physics>`, acceleration from rated engine
//!   power (HP, boost included) over mass, steering from mass + category.
//!   Old files keep driving sensibly with zero edits.
//! - Legacy `turn_rate` / `turn_speed` / `yaw_rate` (rad/s max yaw) is still
//!   accepted but no longer stored: when `wheelbase_px` is unstated it is
//!   migrated as `wheelbase = max_forward * tan(lock) / (turn_rate *
//!   LEGACY_TURN_TIGHTEN)` (clamped 60–300 px), so historic tuning gains
//!   proper low-speed geometry with a slightly tighter circle than the old
//!   files drew (they needed 3-point turns at intersections).
//! - `image="..."` on `<vehicle>` names the top-down art under
//!   `assets/2D/vehicles_full/`; anything missing falls back to
//!   [`DEFAULT_TOPDOWN_ART`] (the Ram 2500 top-down, the only guaranteed
//!   top-down sprite alongside the skid-steer).
//!
//! Units are arcade pixels: `max_forward`/`max_reverse`/`accel`/`brake`/
//! `rolling_drag` in px/s and px/s^2, `speed_drag` in 1/s, `wheelbase_px`
//! in px, `lateral_grip` in 1/s, `steer_deadband`/`grip_ramp` in px/s.
//! Steering angles and rack
//! speeds are authored in **degrees** (`*_deg*`) and resolved to radians
//! for the driving model. See `game/src/drive.rs` for the exact
//! integration semantics.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{SpecMap, get_f};
use super::vehicle_turbo::effective_power_kw;
use crate::drive::PX_S_TO_KMH;

/// Reference power-to-weight (kW per kg): a runabout at this ratio gets the
/// baseline 340 px/s² launch. Calibrated so the Sim Sedan (the long-time
/// reference car, 100 kW / 1320 kg) keeps its historic ~409 launch —
/// everything else scales off real engine power (boost included) over
/// real mass.
pub const PTW_REF_KW_PER_KG: f64 = 0.063;

/// Fallback top-down art (relative to the root `assets/` dir) when a
/// vehicle states no `image="..."` or the file is missing on disk.
/// Must stay in sync with `crate::scene::DEFAULT_VEHICLE_FILE`.
pub const DEFAULT_TOPDOWN_ART: &str =
    "2D/vehicles_full/ram/ram_2500_2025_stock_topdown.png";

/// Fully-resolved arcade tuning for one vehicle: physics knobs (mirroring
/// `DriveParams` in `game/src/drive.rs`) + sprite display knobs.
#[derive(Debug, Clone, PartialEq)]
pub struct ArcadeSpec {
    pub max_forward: f32,
    pub max_reverse: f32,
    pub accel: f32,
    pub brake: f32,
    pub rolling_drag: f32,
    pub speed_drag: f32,
    /// Front-to-rear axle distance, px. Turning radius = wheelbase /
    /// tan(lock). Migrated from legacy `turn_rate` when unstated.
    pub wheelbase: f32,
    /// Body-velocity chase rate, 1/s. Low = drifty tail.
    pub lateral_grip: f32,
    pub steer_deadband: f32,
    /// Speed (px/s) where steering grip saturates. Default 95.
    pub grip_ramp: f32,
    /// 0..1 fraction of turn lost at top speed. Default 0.35.
    pub high_speed_fade: f32,
    /// Road-wheel angle at full lock, rad. Default ~44.3° (38° tightened
    /// via [`TURN_TIGHTEN`]; explicit `max_steer_angle_deg` always wins).
    pub max_steer_angle: f32,
    /// Rack speed winding toward more lock, rad/s. Default 200°/s.
    pub steer_speed: f32,
    /// Rack speed unwinding toward less lock, rad/s. Default 300°/s.
    pub steer_return_speed: f32,
    /// Sprite multiplier over the base 180x80 truck size. Default 1.0.
    pub sprite_scale: f32,
    /// Extra yaw (degrees) added to the art-facing offset. Default -180
    /// (nose-at-minus-X art like the Ram). Side-view art wants 0/-90.
    pub sprite_rotation_deg: f32,
    /// Vehicle collision footprint before sprite scaling; zero keeps the
    /// legacy 85%-of-sprite dimensions.
    pub collision_width_px: f32,
    pub collision_height_px: f32,
    /// Headlight cone origin ahead of the vehicle center, px. Default 120
    /// (just ahead of a pickup bumper; long-nose rigs state more).
    pub headlight_forward: f32,
    /// Headlight cone origin lateral offset, px (+ = left of travel).
    /// Default 0 (centered).
    pub headlight_side: f32,
    /// Headlight cone throw, px. Default 1000.
    pub headlight_radius: f32,
    /// Headlight cone hot-core spread, degrees. Default 42.
    pub headlight_inner_deg: f32,
    /// Headlight cone falloff-edge spread, degrees. Default 88.
    pub headlight_outer_deg: f32,
}

impl Default for ArcadeSpec {
    fn default() -> Self {
        Self {
            max_forward: 460.0,
            max_reverse: 150.0,
            accel: 340.0,
            brake: 620.0,
            rolling_drag: 60.0,
            speed_drag: 1.8,
            wheelbase: 105.0,
            lateral_grip: 9.0,
            steer_deadband: 30.0,
            grip_ramp: 95.0,
            high_speed_fade: 0.35,
            // Default lock tightened via TURN_TIGHTEN (38° → ~44.3°):
            // ~20% smaller circles for every rig that doesn't state its own.
            max_steer_angle: (tighten_lock_deg(38.0) as f32).to_radians(),
            steer_speed: 200.0_f32.to_radians(),
            steer_return_speed: 300.0_f32.to_radians(),
            sprite_scale: 1.0,
            sprite_rotation_deg: -180.0,
            collision_width_px: 0.0,
            collision_height_px: 0.0,
            headlight_forward: 120.0,
            headlight_side: 0.0,
            headlight_radius: 1000.0,
            headlight_inner_deg: 42.0,
            headlight_outer_deg: 88.0,
        }
    }
}

/// Global steering tighten: every *derived* lock angle passes through
/// [`tighten_lock_deg`], which scales `tan(lock)` by this factor — turning
/// circles come out ~20% tighter (radius × 0.8) so intersections stop
/// needing 3-point turns. Explicit `max_steer_angle_deg` in XML is never
/// touched (authored data wins); only defaults and heuristics tighten.
pub const TURN_TIGHTEN: f32 = 1.25;

/// Tighten a lock angle in degrees: `atan(tan(lock) × TURN_TIGHTEN)`.
/// Pure — e.g. 38° → ~44.3°, 30° → ~35.8°.
pub fn tighten_lock_deg(lock_deg: f64) -> f64 {
    ((lock_deg.to_radians().tan() * TURN_TIGHTEN as f64).atan()).to_degrees()
}

/// Historic `turn_rate` files stated very lazy yaw (trucks at 1.4 rad/s
/// need a ~350 px radius — a 3-point turn at every intersection), so the
/// migration tightens them: the stated rate is scaled up by
/// `LEGACY_TURN_TIGHTEN` before deriving the wheelbase. Composed as the old
/// 1.15 intersection fix times the global [`TURN_TIGHTEN`] pass, so migrated
/// rigs (Ram 2500 included) also land ~20% tighter. Explicit `wheelbase_px`
/// always wins and is never scaled.
pub const LEGACY_TURN_TIGHTEN: f32 = 1.15 * TURN_TIGHTEN;

/// First present key wins (canonical name first, then aliases).
fn pick(map: &SpecMap, keys: &[&str], default: f64) -> f64 {
    for k in keys {
        if let Some(v) = map.get(*k) {
            return v.as_f64(default);
        }
    }
    default
}

/// Merged `<arcade>` (+ `<drive>` alias) block for a def.
/// `<arcade>` wins per-attribute; `<drive>` fills the gaps.
pub fn arcade_block(def: &VehicleDef) -> SpecMap {
    let mut out = def.block("drive");
    for (k, v) in def.block("arcade") {
        out.insert(k, v);
    }
    out
}

/// Resolve the arcade tuning for a vehicle definition.
///
/// - Any stated `<arcade>`/`<drive>` attribute wins.
/// - Otherwise derive from `<physics>` so un-tuned files still feel
///   proportional (light + powerful = zippy, heavy = barge-like).
pub fn arcade_spec(def: &VehicleDef) -> ArcadeSpec {
    let a = arcade_block(def);
    let has_arcade = !a.is_empty();
    if has_arcade {
        let d = ArcadeSpec::default();
        let max_forward = pick(&a, &["max_forward", "max_speed", "max_fwd"], d.max_forward as f64)
            .max(1.0) as f32;
        let max_steer_deg = pick(
            &a,
            &[
                "max_steer_angle_deg",
                "steer_lock_deg",
                "max_steer_deg",
                "steer_angle_deg",
            ],
            d.max_steer_angle.to_degrees() as f64,
        )
        .clamp(10.0, 50.0) as f32;
        // Wheelbase: explicit wins; otherwise migrate legacy turn_rate to
        // geometry (see `LEGACY_TURN_TIGHTEN` — historic rates were
        // slightly too lazy for intersections).
        let has_wheelbase = ["wheelbase_px", "wheelbase", "base_px", "wheel_base_px"]
            .iter()
            .any(|k| a.contains_key(*k));
        let wheelbase = if has_wheelbase {
            pick(
                &a,
                &["wheelbase_px", "wheelbase", "base_px", "wheel_base_px"],
                d.wheelbase as f64,
            )
            .clamp(60.0, 300.0) as f32
        } else {
            let legacy_turn = pick(&a, &["turn_rate", "turn_speed", "yaw_rate"], 2.8).clamp(0.1, 8.0);
            let tightened = legacy_turn * LEGACY_TURN_TIGHTEN as f64;
            (max_forward * max_steer_deg.to_radians().tan() / tightened as f32)
                .clamp(60.0, 300.0)
        };
        return ArcadeSpec {
            max_forward,
            max_reverse: pick(
                &a,
                &["max_reverse", "max_rev", "reverse_speed"],
                d.max_reverse as f64,
            )
            .max(1.0) as f32,
            accel: pick(
                &a,
                &["accel", "acceleration", "accel_px_s2"],
                d.accel as f64,
            )
            .max(1.0) as f32,
            brake: pick(&a, &["brake", "braking", "brake_px_s2"], d.brake as f64).max(1.0) as f32,
            rolling_drag: pick(&a, &["rolling_drag", "drag"], d.rolling_drag as f64).max(0.0)
                as f32,
            speed_drag: pick(&a, &["speed_drag"], d.speed_drag as f64).max(0.0) as f32,
            wheelbase,
            lateral_grip: pick(
                &a,
                &["lateral_grip", "rear_grip", "drift_grip"],
                d.lateral_grip as f64,
            )
            .clamp(1.0, 30.0) as f32,
            steer_deadband: pick(&a, &["steer_deadband", "deadband"], d.steer_deadband as f64)
                .max(0.0) as f32,
            grip_ramp: pick(&a, &["grip_ramp", "grip_ramp_speed"], d.grip_ramp as f64)
                .clamp(1.0, 1000.0) as f32,
            high_speed_fade: pick(&a, &["high_speed_fade", "fade"], d.high_speed_fade as f64)
                .clamp(0.0, 0.9) as f32,
            // Steering is authored in degrees (human-friendly) and resolved
            // to radians for the driving model (reuses the lock parsed above
            // so wheelbase migration and the rack agree exactly).
            max_steer_angle: max_steer_deg.to_radians(),
            steer_speed: (pick(
                &a,
                &["steer_speed_deg_s", "steer_speed", "rack_speed"],
                d.steer_speed.to_degrees() as f64,
            )
            .clamp(30.0, 720.0) as f32)
                .to_radians(),
            steer_return_speed: (pick(
                &a,
                &["steer_return_deg_s", "steer_return_speed", "return_speed"],
                d.steer_return_speed.to_degrees() as f64,
            )
            .clamp(30.0, 1080.0) as f32)
                .to_radians(),
            sprite_scale: pick(&a, &["sprite_scale", "scale"], d.sprite_scale as f64)
                .clamp(0.2, 4.0) as f32,
            sprite_rotation_deg: pick(
                &a,
                &["sprite_rotation_deg", "rotation_deg", "sprite_rotation"],
                d.sprite_rotation_deg as f64,
            ) as f32,
            collision_width_px: pick(&a, &["collision_width_px"], d.collision_width_px as f64)
                .clamp(0.0, 1000.0) as f32,
            collision_height_px: pick(&a, &["collision_height_px"], d.collision_height_px as f64)
                .clamp(0.0, 1000.0) as f32,
            // Headlight mount: cone origin + throw + spread, all optional.
            // Long-nose rigs push `forward` out; stadium trucks widen the
            // spread. Clamps keep typos (negative throw, inside-out cone)
            // from making invisible or full-circle lights.
            headlight_forward: pick(
                &a,
                &["headlight_forward_px", "headlight_forward", "headlight_x"],
                d.headlight_forward as f64,
            )
            .clamp(0.0, 400.0) as f32,
            headlight_side: pick(
                &a,
                &["headlight_side_px", "headlight_side", "headlight_y"],
                d.headlight_side as f64,
            )
            .clamp(-150.0, 150.0) as f32,
            headlight_radius: pick(
                &a,
                &["headlight_radius_px", "headlight_radius", "headlight_range"],
                d.headlight_radius as f64,
            )
            .clamp(200.0, 2000.0) as f32,
            headlight_inner_deg: pick(
                &a,
                &["headlight_inner_deg", "headlight_inner"],
                d.headlight_inner_deg as f64,
            )
            .clamp(10.0, 120.0) as f32,
            headlight_outer_deg: pick(
                &a,
                &["headlight_outer_deg", "headlight_outer"],
                d.headlight_outer_deg as f64,
            )
            .clamp(20.0, 150.0) as f32,
        };
    }
    derive_from_physics(def)
}

/// Derive sensible arcade tuning from the sim itself when no `<arcade>`
/// block is stated. Baseline is the Ram-2500-ish default scaled by real
/// numbers: top speed scales the straight-line pace, **rated engine power
/// (boost included) over mass** scales the launch (a heavy truck with a
/// big mill out-pulls a light car with a moped engine — and vice versa),
/// brakes scale the stopping, size stretches the wheelbase and loosens the
/// tail while mass slows the rack.
fn derive_from_physics(def: &VehicleDef) -> ArcadeSpec {
    let p = def.block("physics");
    let top_kmh = get_f(&p, "top_speed_kmh", 150.0).clamp(5.0, 400.0);
    let brake_ms2 = get_f(&p, "brake_ms2", 10.0).clamp(1.0, 25.0);
    let mass_kg = get_f(&p, "mass_kg", 1500.0).clamp(300.0, 30000.0);
    let d = ArcadeSpec::default();
    let power_kw = effective_power_kw(def).max(0.0);
    let ptw_scale = (power_kw / mass_kg / PTW_REF_KW_PER_KG).clamp(0.35, 1.8);
    let (lock_deg, rack_deg_s, return_deg_s) = steering_for(mass_kg, &def.category);
    let scale = sprite_scale_for(def);
    // Bigger art = longer wheelbase = wider circles; heavy rigs slide more.
    let wheelbase = (100.0 * scale).clamp(80.0, 220.0) as f32;
    let grip_mass = (1500.0 / mass_kg).clamp(0.6, 1.2);
    ArcadeSpec {
        max_forward: top_kmh as f32 / PX_S_TO_KMH,
        max_reverse: (top_kmh as f32 / PX_S_TO_KMH)
            * (d.max_reverse / d.max_forward),
        accel: (d.accel * ptw_scale as f32).clamp(120.0, 620.0),
        brake: (d.brake * (brake_ms2 / 10.0) as f32).clamp(250.0, 900.0),
        rolling_drag: d.rolling_drag,
        speed_drag: d.speed_drag,
        wheelbase,
        lateral_grip: (d.lateral_grip * grip_mass as f32).clamp(4.0, 12.0),
        steer_deadband: d.steer_deadband,
        grip_ramp: d.grip_ramp,
        high_speed_fade: d.high_speed_fade,
        max_steer_angle: (lock_deg as f32).to_radians(),
        steer_speed: (rack_deg_s as f32).to_radians(),
        steer_return_speed: (return_deg_s as f32).to_radians(),
        sprite_scale: scale,
        sprite_rotation_deg: d.sprite_rotation_deg,
        collision_width_px: d.collision_width_px,
        collision_height_px: d.collision_height_px,
        // Physics-derived files keep the default mount (sedan-sized cone).
        headlight_forward: d.headlight_forward,
        headlight_side: d.headlight_side,
        headlight_radius: d.headlight_radius,
        headlight_inner_deg: d.headlight_inner_deg,
        headlight_outer_deg: d.headlight_outer_deg,
    }
}

/// Steering-rack heuristic when no `<arcade>` steering is stated:
/// `(full-lock degrees, wind-on °/s, unwind °/s)`. Heavy rigs get less
/// lock and a lazier rack; light runabouts get more of both. Explicit
/// attributes always win.
fn steering_for(mass_kg: f64, category: &str) -> (f64, f64, f64) {
    let max_deg = if category.to_lowercase().contains("tractor") {
        34.0
    } else if mass_kg >= 8000.0 {
        30.0
    } else if mass_kg >= 3000.0 {
        32.0
    } else if mass_kg <= 900.0 {
        40.0
    } else {
        38.0
    };
    let speed_deg_s = if mass_kg >= 8000.0 {
        120.0
    } else if mass_kg >= 3000.0 {
        150.0
    } else if mass_kg >= 2000.0 {
        170.0
    } else if mass_kg >= 1300.0 {
        200.0
    } else {
        240.0
    };
    // Same global tighten as the defaults (30° → ~35.8°, 40° → ~46.4°).
    (tighten_lock_deg(max_deg), speed_deg_s, speed_deg_s * 1.5)
}

/// Heuristic sprite size when no `<arcade sprite_scale>` is stated:
/// haulers read bigger, kei cars smaller. Explicit `sprite_scale` always wins.
fn sprite_scale_for(def: &VehicleDef) -> f32 {
    let p = def.block("physics");
    let mass = get_f(&p, "mass_kg", 1500.0);
    let cat = def.category.to_lowercase();
    let base: f64 = if cat.contains("trailer") {
        1.3
    } else if mass >= 8000.0 {
        1.4
    } else if mass >= 3000.0 {
        1.15
    } else if mass <= 900.0 {
        0.8
    } else if cat.contains("tractor") || cat.contains("construction") || cat.contains("forestry") {
        1.1
    } else {
        1.0
    };
    base.clamp(0.6, 1.6) as f32
}

/// Asset-relative image path stated by the vehicle (`image="..."` on
/// `<vehicle>`), normalized to a `2D/vehicles_full/...` path.
/// Returns `""` when the vehicle states nothing (caller falls back to
/// [`DEFAULT_TOPDOWN_ART`]).
pub fn arcade_image_file(def: &VehicleDef) -> String {
    let raw = def.image.trim().replace('\\', "/");
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with("2D/") {
        return raw;
    }
    if raw.contains('/') {
        return format!("2D/vehicles_full/{raw}");
    }
    // Bare stem: fuzzy-match by filename is a UI concern; the arcade layer
    // just points at the full dir and lets the existence check fall back.
    format!("2D/vehicles_full/{raw}")
}

/// Resolve the loadable asset path: stated image when it exists on disk,
/// otherwise [`DEFAULT_TOPDOWN_ART`]. `assets_dir` is the absolute root
/// `assets/` dir (see `crate::scene::resolve_assets_dir`).
pub fn resolve_asset_file(def: &VehicleDef, assets_dir: &std::path::Path) -> String {
    let candidate = arcade_image_file(def);
    if !candidate.is_empty() {
        // Normalize separators for the existence probe; Bevy wants `/`.
        let fs_rel = candidate.replace('/', std::path::MAIN_SEPARATOR_STR);
        if assets_dir.join(fs_rel).is_file() {
            return candidate;
        }
    }
    DEFAULT_TOPDOWN_ART.to_string()
}

#[cfg(test)]
mod tests {
    use super::super::vehicle_spec::parse_spec_element;
    use super::*;

    fn def_with_arcade(xml_attrs: &str) -> VehicleDef {
        // Minimal parse through the real loader path shapes: build the
        // blocks by hand (loader merging is covered in vehicle_defs tests).
        let mut def = VehicleDef::default();
        def.id = "test_car".to_string();
        if !xml_attrs.is_empty() {
            let xml = format!("<vehicle id=\"test_car\"><arcade {xml_attrs} /></vehicle>");
            let doc =
                roxmltree::Document::parse(&xml).expect("test xml parses");
            let el = doc
                .root_element()
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "arcade")
                .expect("arcade el");
            let map = parse_spec_element(el, &[]);
            def.blocks.insert("arcade".to_string(), map);
        }
        def
    }

    #[test]
    fn defaults_match_drive_params_baseline() {
        let d = ArcadeSpec::default();
        assert_eq!(d.max_forward, 460.0);
        assert_eq!(d.wheelbase, 105.0);
        assert_eq!(d.lateral_grip, 9.0);
        assert_eq!(d.grip_ramp, 95.0);
        assert_eq!(d.steer_deadband, 30.0);
        assert_eq!(d.high_speed_fade, 0.35);
        // Default lock rides the global tighten (38° → ~44.3°).
        assert!((d.max_steer_angle.to_degrees() - tighten_lock_deg(38.0) as f32).abs() < 1e-4);
        assert!((d.steer_speed.to_degrees() - 200.0).abs() < 1e-3);
        assert!((d.steer_return_speed.to_degrees() - 300.0).abs() < 1e-3);
        assert_eq!(d.headlight_forward, 120.0);
        assert_eq!(d.headlight_side, 0.0);
        assert_eq!(d.headlight_radius, 1000.0);
        assert_eq!(d.headlight_inner_deg, 42.0);
        assert_eq!(d.headlight_outer_deg, 88.0);
    }

    #[test]
    fn explicit_steering_degrees_reach_the_rack() {
        let def = def_with_arcade(
            "max_steer_angle_deg=\"28\" steer_speed_deg_s=\"120\" steer_return_deg_s=\"200\"",
        );
        let s = arcade_spec(&def);
        assert!((s.max_steer_angle.to_degrees() - 28.0).abs() < 1e-3);
        assert!((s.steer_speed.to_degrees() - 120.0).abs() < 1e-2);
        assert!((s.steer_return_speed.to_degrees() - 200.0).abs() < 1e-2);
    }

    #[test]
    fn explicit_arcade_wins_over_defaults() {
        let def = def_with_arcade(
            "max_forward=\"600\" wheelbase_px=\"140\" lateral_grip=\"7\" sprite_scale=\"1.2\"",
        );
        let s = arcade_spec(&def);
        assert_eq!(s.max_forward, 600.0);
        assert_eq!(s.wheelbase, 140.0);
        assert_eq!(s.lateral_grip, 7.0);
        assert_eq!(s.sprite_scale, 1.2);
        // Untouched knobs keep defaults.
        assert_eq!(s.brake, ArcadeSpec::default().brake);
    }

    #[test]
    fn authored_collision_footprint_is_loaded_and_bounded() {
        let def = def_with_arcade("collision_width_px=\"220\" collision_height_px=\"72\"");
        let spec = arcade_spec(&def);
        assert_eq!(spec.collision_width_px, 220.0);
        assert_eq!(spec.collision_height_px, 72.0);

        let oversized = def_with_arcade("collision_width_px=\"1200\" collision_height_px=\"-4\"");
        let bounded = arcade_spec(&oversized);
        assert_eq!(bounded.collision_width_px, 1000.0);
        assert_eq!(bounded.collision_height_px, 0.0);
    }

    #[test]
    fn legacy_turn_rate_migrates_to_wheelbase() {
        // Old files state turn_rate (max yaw). Migration derives geometry
        // with a slight tighten (see `LEGACY_TURN_TIGHTEN`): wheelbase =
        // top * tan(lock) / (turn_rate * tighten).
        let def = def_with_arcade(
            "max_forward=\"600\" turn_rate=\"3.5\" max_steer_angle_deg=\"35\"",
        );
        let s = arcade_spec(&def);
        let expect =
            600.0 * 35.0_f32.to_radians().tan() / (3.5 * LEGACY_TURN_TIGHTEN);
        assert!((s.wheelbase - expect).abs() < 0.5, "got {}", s.wheelbase);
        // Tighter legacy turn (small turn_rate) => longer wheelbase.
        let lazy = def_with_arcade("max_forward=\"491\" turn_rate=\"1.4\"");
        let s_lazy = arcade_spec(&lazy);
        assert!(s_lazy.wheelbase > s.wheelbase, "lazy {}", s_lazy.wheelbase);
    }

    #[test]
    fn legacy_migration_tightens_historic_rates() {
        // The Ram-era 1.4 rad/s barges used to need a ~350 px radius;
        // migration draws them tighter than the raw rate (never wider) —
        // now composed with the global 20% tighten pass.
        let def = def_with_arcade("max_forward=\"491\" turn_rate=\"1.4\"");
        let s = arcade_spec(&def);
        let untightened = 491.0 * 38.0_f32.to_radians().tan() / 1.4;
        assert!(s.wheelbase < untightened, "got {}", s.wheelbase);
        let radius = s.wheelbase / 38.0_f32.to_radians().tan();
        assert!(
            radius < untightened / 38.0_f32.to_radians().tan(),
            "radius {radius}"
        );
    }

    #[test]
    fn drive_alias_merges_with_arcade_winning() {
        let mut def = VehicleDef::default();
        def.id = "x".to_string();
        let parse = |xml: &str, tag: &str| {
            let doc = roxmltree::Document::parse(xml).expect("parses");
            let el = doc
                .root_element()
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == tag)
                .expect("el");
            parse_spec_element(el, &[])
        };
        def.blocks.insert(
            "drive".to_string(),
            parse(
                "<vehicle><drive max_forward=\"500\" brake=\"700\" /></vehicle>",
                "drive",
            ),
        );
        def.blocks.insert(
            "arcade".to_string(),
            parse(
                "<vehicle><arcade max_forward=\"600\" /></vehicle>",
                "arcade",
            ),
        );
        let s = arcade_spec(&def);
        assert_eq!(s.max_forward, 600.0);
        assert_eq!(s.brake, 700.0);
    }

    #[test]
    fn missing_arcade_derives_from_physics() {
        let mut def = VehicleDef::default();
        def.id = "hauler".to_string();
        def.category = "trucks".to_string();
        let doc = roxmltree::Document::parse(
            "<vehicle><physics mass_kg=\"9000\" top_speed_kmh=\"120\" accel_ms2=\"3.0\" brake_ms2=\"8.0\" /></vehicle>",
        )
        .expect("parses");
        let el = doc
            .root_element()
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "physics")
            .expect("physics el");
        def.blocks
            .insert("physics".to_string(), parse_spec_element(el, &[]));
        let s = arcade_spec(&def);
        // Heavy + slow: capped pace, longer wheelbase, looser tail, bigger
        // sprite, less lock with a lazier rack. (No engine block: power
        // falls back to the floor, so launch clamps at the minimum.)
        assert!(s.max_forward < 460.0, "got {}", s.max_forward);
        assert!(s.wheelbase > 105.0, "got {}", s.wheelbase);
        assert!(s.lateral_grip < 9.0, "got {}", s.lateral_grip);
        assert!(s.sprite_scale > 1.0, "got {}", s.sprite_scale);
        assert_eq!(s.accel, 120.0);
        assert!((s.max_steer_angle.to_degrees() - tighten_lock_deg(30.0) as f32).abs() < 1e-4);
        assert!((s.steer_speed.to_degrees() - 120.0).abs() < 1e-2);
        assert!((s.steer_return_speed.to_degrees() - 180.0).abs() < 1e-2);
    }

    #[test]
    fn steering_heuristic_spans_light_to_heavy() {
        // Kei runabout: lots of lock, quick rack. Hauler: less of both.
        let (light_lock, light_speed, light_ret) = steering_for(750.0, "trucks");
        let (heavy_lock, heavy_speed, heavy_ret) = steering_for(9000.0, "trucks");
        // Heuristic locks ride the same global tighten (40° → ~46.4°,
        // 30° → ~35.8°).
        assert!((light_lock - tighten_lock_deg(40.0)).abs() < 1e-9);
        assert!((heavy_lock - tighten_lock_deg(30.0)).abs() < 1e-9);
        assert!(light_speed > heavy_speed);
        assert_eq!(light_ret, light_speed * 1.5);
        assert_eq!(heavy_ret, heavy_speed * 1.5);
    }

    #[test]
    fn headlight_mount_parses_and_clamps() {
        // Stated mount reaches the spec exactly.
        let def = def_with_arcade(
            "headlight_forward_px=\"180\" headlight_side_px=\"-20\" \
             headlight_radius_px=\"1400\" headlight_inner_deg=\"50\" \
             headlight_outer_deg=\"100\"",
        );
        let s = arcade_spec(&def);
        assert_eq!(s.headlight_forward, 180.0);
        assert_eq!(s.headlight_side, -20.0);
        assert_eq!(s.headlight_radius, 1400.0);
        assert_eq!(s.headlight_inner_deg, 50.0);
        assert_eq!(s.headlight_outer_deg, 100.0);
        // Unstated mount keeps defaults.
        let plain = def_with_arcade("max_forward=\"600\"");
        let p = arcade_spec(&plain);
        let d = ArcadeSpec::default();
        assert_eq!(p.headlight_forward, d.headlight_forward);
        assert_eq!(p.headlight_radius, d.headlight_radius);
        // Nonsense clamps instead of breaking the light.
        let wild = def_with_arcade(
            "headlight_forward_px=\"-50\" headlight_radius_px=\"50\" \
             headlight_outer_deg=\"400\"",
        );
        let w = arcade_spec(&wild);
        assert_eq!(w.headlight_forward, 0.0);
        assert_eq!(w.headlight_radius, 200.0);
        assert_eq!(w.headlight_outer_deg, 150.0);
    }

    #[test]
    fn image_paths_normalize_and_empty_means_fallback() {
        let mut def = VehicleDef::default();
        assert_eq!(arcade_image_file(&def), "");
        def.image = "suzuki/suzuki_carry_stock_1993.png".to_string();
        assert_eq!(
            arcade_image_file(&def),
            "2D/vehicles_full/suzuki/suzuki_carry_stock_1993.png"
        );
        def.image = "2D/vehicles_full/ram/ram_2500_2025_stock_topdown.png".to_string();
        assert_eq!(
            arcade_image_file(&def),
            "2D/vehicles_full/ram/ram_2500_2025_stock_topdown.png"
        );
    }

    #[test]
    fn missing_files_resolve_to_default_art() {
        let dir = std::path::Path::new("/definitely/not/assets");
        let mut def = VehicleDef::default();
        def.image = "nope/missing.png".to_string();
        assert_eq!(resolve_asset_file(&def, dir), DEFAULT_TOPDOWN_ART);
        let empty = VehicleDef::default();
        assert_eq!(resolve_asset_file(&empty, dir), DEFAULT_TOPDOWN_ART);
    }
}
