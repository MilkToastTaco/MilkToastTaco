//! `mtt_renderer` — standalone Bevy 2D renderer window for Milk Toast Taco.
//!
//! Thin binary: everything lives in the `mtt_renderer` lib
//! ([`mtt_renderer::run`]: top-down freeroam scene + minimal egui overlay
//! composited over the 2D view in one window). Launched from the egui game
//! UI's "Test Renderer" button (Drive bay can pass `--vehicle <stem>` to
//! pick the truck art), or directly via `cargo run -p mtt_renderer`.
//!
//! No `windows_subsystem` here on purpose: keep the console visible during
//! early renderer bring-up so Bevy/wgpu errors are readable.

fn main() {
    mtt_renderer::run();
}
