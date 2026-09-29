# Map Editor (`game/src/map_editor.rs` + `game/src/map_data.rs`)

In-game road drawing for Milk Toast Taco. Press `E` (or the top-bar
`Editor` button, or launch with `cargo run -p mtt_game -- --editor`) and
driving pauses: draw spline control points straight onto the world, drag
them around, save to `data/maps/*.xml`. The game stamps
`data/maps/default.xml` at startup — and closing the editor restamps it
live, so saving as `default.xml` and leaving the editor is the full
draw → drive round trip (no restart).

## Controls

| Input | Action |
|---|---|
| `E` / top-bar `Editor` button | Toggle the editor (driving, follow-cam and `R` yield while open) |
| `1` / `2` | Select/move tool / Draw tool |
| Draw: left-click | Append a control point (new road auto-created when none selected) |
| Draw: right-click | Undo last point of the selected road |
| Draw: ghost line | Live segment from the last point to the cursor — what you see is what you get |
| Select: click + drag | Grab a control point and move it |
| Select: right-drag / any-tool middle-drag | Pan the camera (no keyboard needed) |
| `Del` / `Backspace` | Delete the selected point |
| `Ctrl+Z` / Undo button | Undo last map change (50-deep history) |
| `Ctrl+S` | Save to the current filename |
| WASD / arrows | Pan camera (zooms-aware speed; yields while typing) |
| Mouse wheel | Zoom about the cursor (0.1×–8×, restored to 1× on exit; yields over panels) |
| `Esc` | First press drops the selection, second closes the editor, third quits |
| Point `x`/`y` drag-values | Precise numeric nudge of the selected point (undoable per gesture) |

Typing in any text field (road name, filename) wins over `E`/`1`/`2`/`Del`
— the editor checks live egui focus before stealing keys.

Clicks on panel chrome never reach the world canvas: the pointer system
runs chained *after* the panel layout in the same egui pass and tests the
live context, so clicking Save with Draw armed stamps nothing behind the
button.

## Panel (left side, while editing)

- **Roads list**: click to select, rename inline, `Closed loop ⟳` toggle,
  `+ New road`, per-road delete. Selected road previews orange, the rest
  pale yellow; control points draw as circles (selected = green).
- **Map file**: filename box (sanitized to a bare `*.xml` — the editor can
  never write outside `data/maps/`), Save / Load / **Set active** (copies
  the working map to `default.xml` so it becomes the driven world) /
  Clear (two-step confirm), one-click list of saved maps, status line,
  live cursor coordinates, unsaved indicator.
- Saves are atomic (tmp + rename) so a crash mid-save never corrupts a map.

## File format (`data/maps/<name>.xml`)

```xml
<map name="default" version="1">
  <road name="ring_road" closed="true">
    <point x="1500.0" y="0.0" />
  </road>
</map>
```

- World units = pixels, Y-up — the same space `src/roads.rs` stamps in.
- Loader is lenient: bad `<point>` rows are skipped, unknown elements
  ignored, missing names defaulted. Only broken XML / wrong root errors.
- Roads with fewer than 2 points are kept (work-in-progress) but not
  stamped by the game.

## Wiring notes (for future work)

- `src/roads.rs::active_roads()` prefers `default.xml`, falls back to the
  demo oval. Hot reload is live: while driving with the editor closed,
  `default.xml` mtime is watched and the base road layer restamps on
  change; while editing, a version-gated preview (restamps only when the
  working map's generation changes) shows the working map, and the base
  layer is hidden so deleted roads can't ghost underneath.
- `EditorMode` / `EditorState` are public resources: driving (`drive.rs`),
  camera follow and Esc-quit (`scene.rs`) all yield while `active`.
  `EditorState::generation` + `begin_change`/`touch`/`undo` are the mutation
  API — always go through them so preview, history and the unsaved flag
  stay in sync.
- `src/map_data.rs` is Bevy-free (pure XML + `Vec2`) so the format stays
  unit-tested without a window.
