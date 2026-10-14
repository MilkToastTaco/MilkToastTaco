# Map Editor v2 — click-through fix, real live reload, QoL batch (2026-09-29)

`game/src/map_editor.rs` (+ small `game/src/scene.rs` Esc change). No format
changes — `data/maps/*.xml` loads exactly as before.

## Fixed

- **Draw-behind-UI**: clicking Save (or any panel button) with the Draw tool
  armed no longer stamps a point behind the UI. Root cause: the pointer ran
  in `Update`, one schedule *before* the egui layout, so its "pointer over
  UI" flag was a frame stale — exactly where button clicks land. The pointer
  now runs chained *after* the panel in `EguiPrimaryContextPass` and reads
  the live context (`is_pointer_over_egui` et al.).
- **Ghost roads after delete**: opening the editor now hides the driving road
  layer and shows only the live preview; closing restamps the base layer
  from disk. Deleted roads can't linger underneath anymore.
- **Save-then-close lost the reload**: `save_map` recorded the new mtime, so
  the old hot-reload saw "no change" on close and kept the stale roads. The
  close transition now restamps explicitly.
- **WASD panning while typing** a road name, and **wheel zoom while scrolling**
  the road list, no longer fight the text fields / scroll areas.

## Live reload, for real

- Preview restamps only when the working map's `generation` changes (was:
  despawn + respawn hundreds of tiles *every frame*).
- While driving with the editor closed, `default.xml` is mtime-watched and
  the base layer restamps on external change — no restart anywhere.
- **Set active** button copies any file to `default.xml`, with a panel hint
  explaining only `default.xml` is driven.

## Quality of life

- Undo (Ctrl+Z / button, 50-deep, drags + nudges snapshot once per gesture).
- Ctrl+S saves. Backspace deletes a point. Esc drops selection before closing.
- Zoom about the cursor. Middle-drag (any tool) / right-drag (Select) pans.
- Draw ghost segment + cursor dot. Live cursor coordinates. Unsaved indicator
  in the stats line. Clear map is two-step confirm. Tool parks on Select at
  close so a stale Draw can't surprise the next open.

## Verification

- 9/9 `map_editor` unit tests pass (4 new: generation/unsaved, undo restore,
  selection clamping ×2, history cap); full `mtt_game --lib`: 92 pass, 1 fail
  — the failure is the pre-existing headless asset-load env issue
  (`default_truck_loads_through_asset_server_headless`, fails at clean HEAD
  too). Clippy adds zero new warnings on touched files.
- Not yet verified in-engine (no display in this environment) — worth one
  visual pass: draw → Save click stamps nothing behind the button, delete a
  road → preview updates with no ghost, close → drive the new roads.
