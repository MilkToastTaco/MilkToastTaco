//! `mtt_renderer` — standalone Bevy renderer window for Milk Toast Taco.
//!
//! Thin binary: everything lives in the `mtt_renderer` lib
//! ([`mtt_renderer::run`]: demo scene + egui overlay composited over the
//! 3D view in one window). Launched from the egui game UI's
//! "Test Renderer" button, or directly via `cargo run -p mtt_renderer`.
//!
//! No `windows_subsystem` here on purpose: keep the console visible during
//! early renderer bring-up so Bevy/wgpu errors are readable.

fn main() {
    mtt_renderer::run();
}
