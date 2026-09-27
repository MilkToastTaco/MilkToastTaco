# MTT Renderer (Bevy 3D + egui overlay)

The renderer is a **standalone window** owned by Bevy, with the MTT UI drawn
**on top of the 3D view** via `bevy_egui` — one window, one event loop, live
3D behind live UI. (Embedding Bevy *inside* the eframe game window is not
possible: both want to own the winit event loop and the wgpu device.)

## Crates & layout

- `renderer/` — package `mtt_renderer`, the only place Bevy code lives:
  - `src/lib.rs` — [`run()`](..//renderer/src/lib.rs): `DefaultPlugins` +
    frame-time diagnostics + demo scene + `EguiPlugin` + overlay.
  - `src/renderer_demo.rs` — demo scene (`RendererDemoPlugin`): camera,
    shadow-casting light, MTT-orange spinning cube, ground plane. Rotation
    math is the pure `next_angle()` helper (unit-tested, window-free).
  - `src/renderer_overlay.rs` — egui overlay (`RendererOverlayPlugin`):
    session bar, control panel, status bar with live FPS. UI→3D wiring flows
    through the `SpinSettings` resource (speed slider, pause, reset).
- `game/systems/renderer/` — game-UI side, **pure std, no Bevy**
  (Bevy + eframe in one lib break `cargo test --doc` linking):
  `renderer_launcher.rs` finds/spawns the `mtt_renderer` binary.

## Launch paths

| Path | Command |
|---|---|
| Game UI button | Dashboard "🧪 Test Renderer" card, or Drive bay "Test Renderer" |
| Direct | `cargo run -p mtt_renderer` |
| Binary | `target/{debug,release}/mtt_renderer(.exe)` |

The game UI spawns the renderer **detached**: prebuilt binary first
(workspace `target/` wins, `game/target/` legacy fallback), else
`cargo run -p mtt_renderer` so fresh checkouts still work.

## Overlay controls (demo)

- Spin-speed slider (0–2π rad/s), ⏸ pause, reset-to-defaults.
- ❌ Close button (top-right) exits via `AppExit`.
- Status bar shows live FPS from `FrameTimeDiagnosticsPlugin`.

## Conventions (Bevy 0.19 + bevy_egui 0.42)

- UI systems run in `EguiPrimaryContextPass` and return `Result`
  (`contexts.ctx_mut()?` fails the system, never the app).
- egui 0.36 panels: `egui::Panel::top/left/bottom(id).show(&mut viewport_ui, …)`
  where `viewport_ui` is a background-layer `Ui` (see `renderer_overlay.rs`).
- Window close: `MessageWriter<AppExit>` (0.19 renamed events → messages).

## Next steps

- Drive-bay scene (ground/road + player vehicle) behind the same overlay.
- Mirror real game chrome (nav rail, session card) into the overlay.
- Feed live sim state (speed, fuel, location) into overlay widgets.
