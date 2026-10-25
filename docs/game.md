# MTT Game (Bevy 2D top-down driving + egui overlay)

The game is a **Bevy 2D window**: top-down driving world with a minimal MTT
readout drawn **on top of the view** via `bevy_egui` — one window, one event
loop, live 2D behind live UI.

The world (for now) is a flat-background freeroam lot with a drivable Ram
2500 (top-down art): arcade throttle/brake/steering, follow camera, R to
reset. This crate used to be the experimental `renderer/` — it got promoted
to the game when the eframe UI era was archived to `archive/game_eframe/`.

## Crate & layout

- `game/` — package `mtt_game`, the only place Bevy code lives:
  - `src/lib.rs` — [`run()`](..//game/src/lib.rs): `DefaultPlugins` +
    frame-time diagnostics + driving world + `EguiPlugin` + overlay.
    Parses `--vehicle <stem>` into the `RendererArgs` resource.
  - `src/drive.rs` — arcade driving model (`DrivePlugin`): `DriveState` /
    `DriveParams` resources, `DriveInput::from_keys` (WASD + arrows), pure
    `DriveState::step` physics (unit-tested, window-free), R-reset,
    sprite-transform sync. The **Advanced** model adds tyre-force limits,
    load transfer, yaw inertia and surface grip.
  - `src/surfaces.rs` — what the tyres stand on: the `data/surfaces.xml`
    catalog (grip + rolling resistance per surface) baked into a coarse
    grid over the map's roads. See `docs/surfaces.md`.
  - `src/scene.rs` — driving world (`ScenePlugin`): `Camera2d` follow
    cam, Ram 2500 sprite from the root `assets/` dir, shadow plate
    (missing-art fallback), faint motion-reference dots on the flat
    ground, spawn marker, Esc-to-quit.
  - `src/vehicles.rs` — the drivable roster (real `data/vehicles/` defs +
    per-vehicle arcade tuning + art fallback) and the **per-player garage**
    (`PlayerVehicle`: each couch player owns their rig — handling, art and
    headlight — and the `V` menu only switches the keyboard player's).
  - `src/overlay.rs` — compact floating HUD (`OverlayPlugin`): per-player
    digital speedometer cards, a single action tray, and player nametags.
  - `src/config.rs` — the `C` configuration menu (HUD / Vehicle Handling /
    Time / View tabs) and the persisted user settings (`settings.xml` in
    the user's config folder — see `docs/config.md`).
  - `src/culling.rs` — view-distance culling: world objects past the LOD
    radius around the camera stop drawing (nothing else changes — the
    world still collides and still exists).
  - `src/delivery.rs` — on-foot delivery interactions, offer UI, and map
    marker presentation; reusable job rules live under
    `game/src/gameplay/delivery_system/`.
  - `src/wallet.rs` — the player's money: a thin bridge over the reusable
    bank/wallet sim (`game/src/gameplay/bank_wallet_system/`). One
    wallet per player; delivery payouts land here. See `docs/wallet.md`.
  - `src/downed.rs` — what happens at zero health: you go down, you cannot
    move, you pay the hospital fee and you come back at the start.
  - `src/police.rs` — per-player wanted levels, the Police menu, pursuing
    officers, and aimed police gunfire. See `docs/police.md`.
- `assets/` (repo root) — the single art source for the whole project,
  no per-crate copies:
  - `assets/2D/vehicles_full/` — top-down rig art (e.g.
    `ram/ram_2500_2025_stock_topdown.png`; the pre-root originals live on
    under `archive/game_eframe/assets/2D/`).
  - `assets/logos/MilkToastTacoLogo2.png` — logo embedded by the launcher
    (`include_bytes!("../../assets/logos/…")` — keep this path stable or
    update `launcher/src/main.rs` with it).

## Launch paths

| Path | Command |
|---|---|
| Launcher (normal) | `cargo run` → profile pick (one profile = one save) → spawns `target/{debug,release}/mtt_game(.exe)` with `--mode=`/`--profile=`; the selected profile's wallet loads and saves with that profile |
| Direct (default truck) | `cargo run -p mtt_game` |
| Direct (other art) | `cargo run -p mtt_game -- --vehicle <stem>` |
| Binary | `target/{debug,release}/mtt_game(.exe)` |

## Controls (freeroam)

- W/↑ gas, S/↓ brake & reverse, A/D or ←/→ steer (flips in reverse).
- C opens Configuration → HUD (speed units, scale, speedometer, hotbar,
  health, and control-hint visibility), Vehicle Handling (Arcade or
  Advanced driving + shared handling sliders) and Time (start hour, day
  length, auto day/night cycle).
- On foot, press F (gamepad B/East) at a pickup marker to browse generated
  delivery jobs; accept one, then reach its dropoff and press F to collect
  the distance-based payment.
- Configuration → Vehicle Handling selects Arcade or Advanced driving,
  tunes shared vehicle handling, and configures traction, stability, and
  ABS assists.
- R resets to the orange spawn marker, Esc (or ✕ Close) quits.
- HUD settings are saved to the user's MilkToastTaco config directory.
- Ctrl+P or the HUD's Police button opens the Police menu to adjust wanted
  levels and spawn or remove officers.
- Configuration → Police controls automatic police dispatch. Higher wanted
  levels bring larger teams, shield officers, and eventually SWAT.

## Conventions (Bevy 0.19 + bevy_egui 0.42)

- UI systems run in `EguiPrimaryContextPass` and return `Result`
  (`contexts.ctx_mut()?` fails the system, never the app).
- HUD and hotbar surfaces use floating egui `Area`s so they do not create
  full-width bars or duplicate panel chrome in couch multiplayer.
- Window close: `MessageWriter<AppExit>` (0.19 renamed events → messages).
- Sprite art faces −X (nose left in the PNG) → entity yaw is
  `heading + SPRITE_BASE_ROTATION` (−π); see `drive.rs`.
- `assets/` is resolved to an absolute `AssetPlugin::file_path` at startup
  (`resolve_assets_dir` in `scene.rs`): Bevy resolves a bare `"assets"`
  relative to the CWD, which is the workspace root on every real launch
  path — without this the truck loads nothing and stays invisible.

## Next steps

- Richer ground (tiles/roads) behind the same overlay once art lands.
- Save/profile/mode wiring (launcher already passes the args).
- Re-imagine archived systems (vehicles, time, bank, radio) as driving-game
  systems — port ideas, not code, unless it earns its place.
- Mirror fuller game chrome (nav, session card) into the overlay.
