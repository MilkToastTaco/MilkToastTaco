# MTT Renderer (Bevy 2D top-down freeroam + egui overlay)

The renderer is a **standalone window** owned by Bevy 2D, with a minimal MTT
readout drawn **on top of the freeroam view** via `bevy_egui` — one window,
one event loop, live 2D behind live UI. (Embedding Bevy *inside* the eframe
game window is not possible: both want to own the winit event loop and the
wgpu device.)

The test world is a flat-background freeroam lot with a drivable Ram 2500
(top-down art): arcade throttle/brake/steering, follow camera, R to reset.

## Crates & layout

- `renderer/` — package `mtt_renderer`, the only place Bevy code lives:
  - `src/lib.rs` — [`run()`](..//renderer/src/lib.rs): `DefaultPlugins` +
    frame-time diagnostics + freeroam scene + `EguiPlugin` + overlay.
    Parses `--vehicle <stem>` into the `RendererArgs` resource.
  - `src/renderer_drive.rs` — arcade driving model (`DrivePlugin`):
    `DriveState` / `DriveParams` resources, `DriveInput::from_keys`
    (WASD + arrows), pure `DriveState::step` physics (unit-tested,
    window-free), R-reset, sprite-transform sync.
  - `src/renderer_scene.rs` — freeroam world (`ScenePlugin`): `Camera2d`
    follow cam, Ram 2500 sprite from `renderer/assets/vehicles/`, shadow
    plate (missing-art fallback), faint motion-reference dots on the flat
    ground, spawn marker, Esc-to-quit.
  - `src/renderer_overlay.rs` — minimal overlay
    (`RendererOverlayPlugin`): session bar + bottom status bar with live
    speed/heading/position, art filename, and FPS. No side panels.
  - `assets/vehicles/ram_2500_2025_stock_topdown.png` — truck art (copy —
    the source of truth is `game/assets/2D/vehicles_full/ram/`, copied here
    so the renderer runs standalone via `AssetServer`). `run()` points
    `AssetPlugin::file_path` at this dir as an absolute path
    (`resolve_assets_dir` walks up from the CWD/exe dir): Bevy resolves a
    bare `"assets"` relative to the CWD, which is the workspace/game root
    on every real launch path — without this the truck loads nothing and
    is invisibly just its shadow plate.
- `game/systems/renderer/` — game-UI side, **pure std, no Bevy**
  (Bevy + eframe in one lib break `cargo test --doc` linking):
  - `renderer_protocol.rs` — the game→renderer link: typed
    `RendererLaunchOptions` (`--vehicle <stem>` today, live state sync
    planned) + stem sanitizer shared conceptually with the renderer side.
  - `renderer_launcher.rs` — finds/spawns the `mtt_renderer` binary
    (`launch_renderer` = default truck, `launch_renderer_with_options` =
    e.g. test-drive the selected rig's art).

## Launch paths

| Path | Command |
|---|---|
| Game UI button | Dashboard "🧪 Test Renderer" card, or Drive bay "🚚 Test drive selected rig" / "Test Renderer" |
| Direct (default truck) | `cargo run -p mtt_renderer` |
| Direct (other art) | `cargo run -p mtt_renderer -- --vehicle <stem>` |
| Binary | `target/{debug,release}/mtt_renderer(.exe)` |

The game UI spawns the renderer **detached**: prebuilt binary first
(workspace `target/` wins, `game/target/` legacy fallback), else
`cargo run -p mtt_renderer` (with a `--` separator before renderer args)
so fresh checkouts still work.

## Controls (freeroam test)

- W/↑ gas, S/↓ brake & reverse, A/D or ←/→ steer (flips in reverse).
- R resets to the orange spawn marker, Esc (or ❌ Close) quits.
- Status bar shows arcade km/h + raw px/s, heading, position, art file.

## Conventions (Bevy 0.19 + bevy_egui 0.42)

- UI systems run in `EguiPrimaryContextPass` and return `Result`
  (`contexts.ctx_mut()?` fails the system, never the app).
- egui 0.36 panels: `egui::Panel::top/bottom(id).show(&mut viewport_ui, …)`
  where `viewport_ui` is a background-layer `Ui` (see `renderer_overlay.rs`).
- Window close: `MessageWriter<AppExit>` (0.19 renamed events → messages).
- Sprite art faces −X (nose left in the PNG) → entity yaw is
  `heading + SPRITE_BASE_ROTATION` (−π); see `renderer_drive.rs`.

## Next steps

- Richer ground (tiles/roads) behind the same overlay once art lands.
- Live state sync (game→renderer spawn orders, renderer→game snapshots)
  over the protocol sketched in `renderer_protocol.rs`.
- Mirror real game chrome (nav rail, session card) into the overlay.
