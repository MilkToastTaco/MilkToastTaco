# Map Editor v1 — 28/09/2026

## What

In-game road drawing, per request: press `E` (or the top-bar `Editor`
button, or `cargo run -p mtt_game -- --editor`) and the driving world
becomes a spline editor. Draw tool clicks append control points (a road
auto-creates when none is selected), Select drags points around, `Del`
drops the selected point, WASD/arrows pan, wheel zooms. Save writes
`data/maps/*.xml`; the game now stamps `data/maps/default.xml` at startup
instead of only the hardcoded oval — saving as `default.xml` + restart is
the full draw → drive round trip. `data/maps/default.xml` ships with the
old oval as data, so day one looks identical.

### Changed

- New `game/src/map_data.rs`: `<map>` XML format (name + roads with
  closed flag + points), lenient loader (bad points skipped, never fatal),
  atomic saves, `discover_maps_dir`/`list_map_files`/`default_map_path`
  helpers. 8 tests.
- New `game/src/map_editor.rs`: `EditorMode`/`EditorState` resources +
  `MapEditorPlugin` (E toggle with text-field guard, pan/zoom camera that
  frames the map on open and restores 1× zoom on close, click/drag
  pointer logic, gizmo spline + point preview, left egui panel with road
  list/rename/loop toggle, point nudging, save/load/clear + saved-map
  shortcuts). 4 tests.
- `roads.rs`: `active_roads()` loads `default.xml` (2+-point roads) with
  demo-oval fallback; stale `demo_loop_is_sane` range fixed (was already
  red at HEAD after the density-8 commit — expected ~225 tiles, not ~169).
- `drive.rs` pauses, `scene.rs` follow-cam pauses, `Esc` closes the editor
  first; `overlay.rs` gains the `Editor (E)` button + hint. `RendererArgs`
  gains `--editor`.
- Docs: `docs/map_editor.md`, `game/game.md` editor/roads/controls
  sections.

### Verified

- `cargo test -p mtt_game --lib`: 85 pass (14 new). Two failures are
  pre-existing at clean HEAD (verified via worktree/stash) and untouched
  by this change: `scene_tests::default_truck_loads_through_asset_server_headless`
  (asset stuck in `Loading` in this environment) and the
  `vehicle_system` doctest (`mtt_game::gameplay` path never existed).
- `cargo clippy -p mtt_game --all-targets`: zero warnings in the new
  files; lib total back at the pre-existing 40.

### Next (not this release)

- Hot reload: restamp roads without restart.
- Per-road width/type (format is v1 minimal: name + closed + points).
- The game could not be visually smoke-tested here (no display) —
  worth one in-engine pass: open with `E`, draw, save as `default.xml`,
  restart, drive it.
