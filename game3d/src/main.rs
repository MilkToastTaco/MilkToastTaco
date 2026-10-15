//! `mtt_game3d` — Milk Toast Taco experimental 3D renderer window.
//!
//! Thin binary: everything lives in the `mtt_game3d` lib ([`mtt_game3d::run`]:
//! spinning-cube lighting demo). Launched from the `mtt_launcher`
//! ("Play (Experimental 3D)"), or directly via `cargo run -p mtt_game3d`.
//!
//! No `windows_subsystem` here on purpose: keep the console visible during
//! early bring-up so Bevy/wgpu errors are readable.

fn main() {
    mtt_game3d::run();
}
