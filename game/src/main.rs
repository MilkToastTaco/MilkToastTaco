//! `mtt_game` — Milk Toast Taco itself (Bevy 2D top-down driving window).
//!
//! Thin binary: everything lives in the `mtt_game` lib ([`mtt_game::run`]:
//! driving world + minimal egui overlay composited over the 2D view in one
//! window). Launched from the `mtt_launcher` after save selection (which
//! passes `--mode=`/`--profile=`/`--save=`), or directly via
//! `cargo run -p mtt_game` (add `-- --vehicle <stem>` to test-drive other
//! truck art).
//!
//! No `windows_subsystem` here on purpose: keep the console visible during
//! early bring-up so Bevy/wgpu errors are readable.

fn main() {
    mtt_game::run();
}
