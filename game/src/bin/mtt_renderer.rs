//! `mtt_renderer` — standalone Bevy renderer window for Milk Toast Taco.
//!
//! Thin binary: all scene logic lives in
//! `mtt_game::renderer::renderer_demo` (unit-tested there). Launched from
//! the egui game UI's "Test Renderer" button, or directly via
//! `cargo run -p mtt_game --bin mtt_renderer`.
//!
//! No `windows_subsystem` here on purpose: keep the console visible during
//! early renderer bring-up so Bevy/wgpu errors are readable.

use mtt_game::renderer::renderer_demo;

fn main() {
    renderer_demo::run();
}
