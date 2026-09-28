//! Arcade top-down tuning (`vehicle_arcade.rs`).
//!
//! Bridges the data-driven vehicle sim (`data/vehicles/*/*.xml`) and the
//! Bevy freeroam driving model (`game/src/drive.rs`).
//!
//! Each `<vehicle>` may carry one optional block:
//!
//! ```xml
//! <arcade max_forward="460" max_reverse="150" accel="340" brake="620"
//!         rolling_drag="60" speed_drag="1.8" turn_rate="2.8"
//!         steer_deadband="40" grip_ramp="120" high_speed_fade="0.35"
//!         sprite_scale="1.0" sprite_rotation_deg="-180" />
//! ```
//!
//! - `<drive .../>` is accepted as an alias (merged; `<arcade>` wins).
//! - Every attribute is optional. Missing values fall back to the
//!   [`DriveParams`](crate::drive::DriveParams)-compatible defaults below,
//!   or — when the whole block is absent — are derived from `<physics>`
//!   (`mass_kg`, `top_speed_kmh`, `accel_ms2`, `brake_ms2`) so old files
//!   keep driving sensibly with zero edits.
//! - `image="..."` on `<vehicle>` names the top-down art under
//!   `assets/2D/vehicles_full/`; anything missing falls back to
//!   [`DEFAULT_TOPDOWN_ART`] (the Ram 2500 top-down, the only guaranteed
//!   top-down sprite alongside the skid-steer).
//!
//! Units are arcade pixels: `max_forward`/`max_reverse`/`accel`/`brake`/
//! `rolling_drag` in px/s and px/s^2, `speed_drag` in 1/s, `turn_rate` in
//! rad/s, `steer_deadband`/`grip_ramp` in px/s. See `game/src/drive.rs` for
//! the exact integration semantics.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{SpecMap, get_f};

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
    pub turn_rate: f32,
    pub steer_deadband: f32,
    /// Speed (px/s) where steering grip saturates. Default 120.
    pub grip_ramp: f32,
    /// 0..1 fraction of turn lost at top speed. Default 0.35.
    pub high_speed_fade: f32,
    /// Sprite multiplier over the base 180x80 truck size. Default 1.0.
    pub sprite_scale: f32,
    /// Extra yaw (degrees) added to the art-facing offset. Default -180
    /// (nose-at-minus-X art like the Ram). Side-view art wants 0/-90.
    pub sprite_rotation_deg: f32,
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
            turn_rate: 2.8,
            steer_deadband: 40.0,
            grip_ramp: 120.0,
            high_speed_fade: 0.35,
            sprite_scale: 1.0,
            sprite_rotation_deg: -180.0,
        }
    }
}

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
        return ArcadeSpec {
            max_forward: pick(&a, &["max_forward", "max_speed", "max_fwd"], d.max_forward as f64)
                .max(1.0) as f32,
            max_reverse: pick(&a, &["max_reverse", "max_rev", "reverse_speed"], d.max_reverse as f64)
                .max(1.0) as f32,
            accel: pick(&a, &["accel", "acceleration", "accel_px_s2"], d.accel as f64).max(1.0)
                as f32,
            brake: pick(&a, &["brake", "braking", "brake_px_s2"], d.brake as f64).max(1.0) as f32,
            rolling_drag: pick(&a, &["rolling_drag", "drag"], d.rolling_drag as f64).max(0.0)
                as f32,
            speed_drag: pick(&a, &["speed_drag"], d.speed_drag as f64).max(0.0) as f32,
            turn_rate: pick(&a, &["turn_rate", "turn_speed", "yaw_rate"], d.turn_rate as f64)
                .clamp(0.1, 8.0) as f32,
            steer_deadband: pick(&a, &["steer_deadband", "deadband"], d.steer_deadband as f64)
                .max(0.0) as f32,
            grip_ramp: pick(&a, &["grip_ramp", "grip_ramp_speed"], d.grip_ramp as f64)
                .clamp(1.0, 1000.0) as f32,
            high_speed_fade: pick(&a, &["high_speed_fade", "fade"], d.high_speed_fade as f64)
                .clamp(0.0, 0.9) as f32,
            sprite_scale: pick(&a, &["sprite_scale", "scale"], d.sprite_scale as f64)
                .clamp(0.2, 4.0) as f32,
            sprite_rotation_deg: pick(
                &a,
                &["sprite_rotation_deg", "rotation_deg", "sprite_rotation"],
                d.sprite_rotation_deg as f64,
            ) as f32,
        };
    }
    derive_from_physics(def)
}

/// Derive sensible arcade tuning from `<physics>` when no `<arcade>` block
/// is stated. Baseline is the Ram-2500-ish default scaled by the sim's own
/// numbers: top speed scales the straight-line pace, accel/brake scale the
/// longitudinal feel, mass damps the yaw.
fn derive_from_physics(def: &VehicleDef) -> ArcadeSpec {
    let p = def.block("physics");
    let top_kmh = get_f(&p, "top_speed_kmh", 150.0).clamp(5.0, 400.0);
    let accel_ms2 = get_f(&p, "accel_ms2", 5.0).clamp(0.5, 20.0);
    let brake_ms2 = get_f(&p, "brake_ms2", 10.0).clamp(1.0, 25.0);
    let mass_kg = get_f(&p, "mass_kg", 1500.0).clamp(300.0, 30000.0);
    let d = ArcadeSpec::default();
    let pace_scale = (top_kmh / 150.0).clamp(0.5, 1.5);
    let mass_damp = (1500.0 / mass_kg).clamp(0.5, 1.4);
    ArcadeSpec {
        max_forward: (d.max_forward * pace_scale as f32).clamp(200.0, 650.0),
        max_reverse: (d.max_reverse * pace_scale as f32).clamp(80.0, 180.0),
        accel: (d.accel * (accel_ms2 / 5.0) as f32).clamp(120.0, 620.0),
        brake: (d.brake * (brake_ms2 / 10.0) as f32).clamp(250.0, 900.0),
        rolling_drag: d.rolling_drag,
        speed_drag: d.speed_drag,
        turn_rate: (d.turn_rate * mass_damp as f32).clamp(1.2, 4.2),
        steer_deadband: d.steer_deadband,
        grip_ramp: d.grip_ramp,
        high_speed_fade: d.high_speed_fade,
        sprite_scale: sprite_scale_for(def),
        sprite_rotation_deg: d.sprite_rotation_deg,
    }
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
        assert_eq!(d.turn_rate, 2.8);
        assert_eq!(d.grip_ramp, 120.0);
        assert_eq!(d.high_speed_fade, 0.35);
    }

    #[test]
    fn explicit_arcade_wins_over_defaults() {
        let def = def_with_arcade("max_forward=\"600\" turn_rate=\"3.5\" sprite_scale=\"1.2\"");
        let s = arcade_spec(&def);
        assert_eq!(s.max_forward, 600.0);
        assert_eq!(s.turn_rate, 3.5);
        assert_eq!(s.sprite_scale, 1.2);
        // Untouched knobs keep defaults.
        assert_eq!(s.brake, ArcadeSpec::default().brake);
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
        // Heavy + slow: capped pace, damped yaw, bigger sprite.
        assert!(s.max_forward < 460.0, "got {}", s.max_forward);
        assert!(s.turn_rate < 2.8, "got {}", s.turn_rate);
        assert!(s.sprite_scale > 1.0, "got {}", s.sprite_scale);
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
