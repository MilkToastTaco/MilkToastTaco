//! Renderer process launcher (`renderer_launcher`).
//!
//! The egui game UI never runs Bevy in-process (two event loops / two
//! windows in one thread end in tears). Instead [`launch_renderer`] spawns
//! the `mtt_renderer` binary (owned by the standalone `renderer/` crate —
//! Bevy 2D top-down freeroam with a minimal MTT overlay) as a detached
//! child process: prebuilt binary first (workspace `target/` wins, legacy
//! `game/target/` fallback), `cargo run -p mtt_renderer` fallback so the
//! button still works on a fresh checkout with no `target/` yet.
//!
//! Game → renderer instructions travel as CLI args (see the sibling
//! [`renderer_protocol`] module: [`RendererLaunchOptions`] builds them).
//! [`launch_renderer_with_options`] is the vehicle-aware entry point the
//! Drive bay uses to test-drive the selected rig's art; plain
//! [`launch_renderer`] keeps the old default-truck behaviour.
//!
//! Path probing is split into the pure [`renderer_candidates`] helper so it
//! stays unit-testable without touching the real filesystem layout.

use crate::renderer::renderer_protocol::RendererLaunchOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

// Binary file name per platform.
#[cfg(windows)]
pub const RENDERER_EXE: &str = "mtt_renderer.exe";
#[cfg(not(windows))]
pub const RENDERER_EXE: &str = "mtt_renderer";

// Workspace package that owns the renderer binary (used by the cargo
// fallback in [`launch_renderer`]; tested below so renames get caught).
pub const RENDERER_PACKAGE: &str = "mtt_renderer";

// Candidate install locations for the renderer binary, in priority order.
// Workspace builds land in `<root>/target/...`; `<root>/game/target/...`
// entries are pre-workspace leftovers kept so old dev builds still launch.
pub fn renderer_candidates(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for target_dir in ["target", "game/target"] {
        for profile in ["debug", "release"] {
            out.push(root.join(target_dir).join(profile).join(RENDERER_EXE));
        }
    }
    out
}

// Locate the game root (the dir holding `main_config.xml` + `saves/`).
// Mirrors the discovery in `game/src/main.rs` so both agree.
fn game_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(root) = find_game_root(&cwd) {
            return root;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(root) = find_game_root(dir) {
                return root;
            }
        }
    }
    // Compile-time fallback: CARGO_MANIFEST_DIR is `<root>/game`.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest.parent() {
        return parent.to_path_buf();
    }
    PathBuf::from(".")
}

// Walk up from `start` until a dir looks like the game root.
fn find_game_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join("main_config.xml").is_file() {
            return Some(cur);
        }
        if cur.join("saves").is_dir() && cur.join("game").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

// First existing renderer binary, if any developer build is present.
pub fn find_renderer_binary() -> Option<PathBuf> {
    let root = game_root();
    renderer_candidates(&root)
        .into_iter()
        .find(|p| p.is_file())
}

// Spawn the renderer without blocking the egui UI. Returns the child on
// success so callers can (optionally) track it; errors carry a human
// message for the status bar.
pub fn launch_renderer() -> io::Result<Child> {
    launch_renderer_with_options(&RendererLaunchOptions::default())
}

// Spawn the renderer with game-chosen options (e.g. the selected rig's
// art via `--vehicle <stem>`). Same detached semantics as
// [`launch_renderer`]; unknown stems are the renderer's problem (it falls
// back to the default truck and names the miss in its overlay).
pub fn launch_renderer_with_options(opts: &RendererLaunchOptions) -> io::Result<Child> {
    let root = game_root();
    let extra = opts.args();
    // Fast path: a prebuilt binary — just spawn it detached with the args.
    if let Some(exe) = renderer_candidates(&root).into_iter().find(|p| p.is_file()) {
        return Command::new(&exe).args(&extra).current_dir(&root).spawn();
    }
    // Slow path: no binary yet — build+run via cargo in the background.
    // `cargo` must be on PATH (it is for every dev checkout). Renderer
    // args travel after a `--` separator so cargo doesn't eat them.
    let mut cmd = Command::new("cargo");
    cmd.args(["run", "-p", RENDERER_PACKAGE])
        .current_dir(&root);
    if !extra.is_empty() {
        cmd.arg("--").args(&extra);
    }
    cmd.spawn()
}

#[cfg(test)]
mod renderer_launcher_tests {
    use super::*;

    #[test]
    fn candidates_prefer_workspace_target() {
        // First hit must be the workspace debug build, legacy paths last.
        let root = Path::new("/root");
        let got = renderer_candidates(root);
        assert_eq!(got.len(), 4);
        assert_eq!(got[0], root.join("target/debug").join(RENDERER_EXE));
        assert_eq!(got[1], root.join("target/release").join(RENDERER_EXE));
        assert_eq!(got[2], root.join("game/target/debug").join(RENDERER_EXE));
        assert_eq!(got[3], root.join("game/target/release").join(RENDERER_EXE));
    }

    #[test]
    fn exe_name_matches_platform() {
        // Guards accidental renames breaking both launcher + docs.
        #[cfg(windows)]
        assert_eq!(RENDERER_EXE, "mtt_renderer.exe");
        #[cfg(not(windows))]
        assert_eq!(RENDERER_EXE, "mtt_renderer");
    }

    #[test]
    fn cargo_fallback_targets_renderer_package() {
        // The renderer is its own workspace crate now (Bevy lives there,
        // not in mtt_game) — the fallback must build that package.
        assert_eq!(RENDERER_PACKAGE, "mtt_renderer");
    }
}
