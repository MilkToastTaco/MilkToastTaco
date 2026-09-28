//! Game → renderer link (`renderer_protocol`).
//!
//! How `mtt_game` talks to the standalone `mtt_renderer` window today, and
//! where the channel goes next. The two are separate OS processes (Bevy
//! owns the renderer event loop, eframe owns the game UI — they can never
//! share a thread), so every instruction the game gives the renderer must
//! cross a process boundary.
//!
//! - **v0 (now): CLI args.** [`RendererLaunchOptions`] builds the argv for
//!   [`crate::renderer_launcher::launch_renderer_with_options`]. The only
//!   option is `vehicle_stem` → `--vehicle <stem>`, which picks the truck
//!   art (`renderer/assets/vehicles/<stem>.png`). Fire-and-forget: the game
//!   spawns the process and goes back to its own event loop.
//! - **Next (planned): live state sync.** The renderer already exposes its
//!   truth as plain data (pos/heading/speed snapshots, see the
//!   `renderer_drive` module in the `renderer/` crate and the overlay
//!   readout); the transport for those snapshots — loopback JSON, shared
//!   save file, or launcher-relayed messages — is still open. Keep new
//!   options in [`RendererLaunchOptions`] (typed + sanitized here) so both
//!   sides keep agreeing on one schema instead of growing ad-hoc flags.

// Launch options for one renderer window. All fields optional —
// `default()` reproduces the plain "Test Renderer" launch.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RendererLaunchOptions {
    // Bare art stem for `--vehicle` (e.g. `ram_2500_2025_stock_topdown`).
    // Sanitized on the way in; `None` = default truck.
    pub vehicle_stem: Option<String>,
}

impl RendererLaunchOptions {
    // Attach a vehicle art stem (raw — sanitized, `None` clears).
    pub fn with_vehicle(mut self, raw: &str) -> Self {
        self.vehicle_stem = sanitize_vehicle_stem(raw);
        self
    }

    // Render as renderer argv (without the binary name).
    pub fn args(&self) -> Vec<String> {
        match &self.vehicle_stem {
            Some(stem) => vec!["--vehicle".to_string(), stem.clone()],
            None => Vec::new(),
        }
    }
}

// Keep only asset-safe characters (letters, digits, `_`, `-`) so a stem
// can never escape `renderer/assets/vehicles/`. Mirrors the sanitizer on
// the renderer side (`renderer_scene::RendererArgs`). `None` = empty after
// cleaning (caller falls back to the default truck).
pub fn sanitize_vehicle_stem(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

#[cfg(test)]
mod renderer_protocol_tests {
    use super::*;

    #[test]
    fn default_options_mean_no_extra_argv() {
        assert!(RendererLaunchOptions::default().args().is_empty());
    }

    #[test]
    fn vehicle_option_renders_flag_pair() {
        let opts =
            RendererLaunchOptions::default().with_vehicle("ram_2500_2025_stock_topdown");
        assert_eq!(
            opts.args(),
            vec![
                "--vehicle".to_string(),
                "ram_2500_2025_stock_topdown".to_string()
            ]
        );
    }

    #[test]
    fn traversal_stems_are_sanitized() {
        let opts = RendererLaunchOptions::default().with_vehicle("../../secret");
        assert_eq!(opts.vehicle_stem.as_deref(), Some("secret"));
    }

    #[test]
    fn empty_stem_clears_to_default() {
        let opts = RendererLaunchOptions::default().with_vehicle("///");
        assert_eq!(opts, RendererLaunchOptions::default());
    }
}
