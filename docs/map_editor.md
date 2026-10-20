# Map Editor (`game/src/map_editor.rs` + `game/src/map_data.rs` + `game/src/terrain.rs`)

In-game world editing for Milk Toast Taco. Press `P` (or the top-bar
`Editor` button, or launch with `cargo run -p mtt_game -- --editor`) and
driving pauses: draw road splines straight onto the world, drag
them around, and paint terrain with a brush. Everything saves to
`data/maps/*.xml`. The game stamps `data/maps/default.xml` at startup —
and closing the editor restamps it live, so saving as `default.xml` and
leaving the editor is the full edit → drive round trip (no restart).

## Controls

| Input | Action |
|---|---|
| `P` / top-bar `Editor` button | Toggle the editor (driving, follow-cam and `R` yield while open) |
| `1` / `2` / `3` / `4` / `5` | Select/move / Draw / Paint / Props / Delivery locations |
| Draw: left-click | Append a control point (new road auto-created when none selected) |
| Draw: right-click | Undo last point of the selected road |
| Paint: drag | Paint dabs from the active terrain (solid trail, undoable per stroke) |
| Paint: wheel | Brush size (8–600 px); `Ctrl`+wheel zooms instead |
| Select: click + drag | Grab a control point and move it |
| Select: right-drag / any-tool middle-drag | Pan the camera (no keyboard needed) |
| `Del` / `Backspace` | Delete the selected point, prop, or delivery location |
| `Ctrl+Z` / Undo button | Undo last map change (50-deep history) |
| `Ctrl+S` | Save to the current filename |
| WASD / arrows | Pan camera (zooms-aware speed; yields while typing) |
| Mouse wheel | Zoom about the cursor (0.1×–8×, restored to 1× on exit; yields over panels) |
| `Esc` | First press drops the selection, second closes the editor, third quits |
| Point `x`/`y` drag-values | Precise numeric nudge of the selected point (undoable per gesture) |

Typing in any text field (road name, filename, or location name) wins over `P`/tool shortcuts/`Del`
— the editor checks live egui focus before stealing keys.

Clicks on panel chrome never reach the world canvas: the pointer system
runs chained *after* the panel layout in the same egui pass and tests the
live context, so clicking Save with Draw armed stamps nothing behind the
button.

## Panel (left side, while editing)

- **Roads list**: click to select, rename inline, `Closed loop ⟳` toggle,
  `+ New road`, per-road delete. Selected road previews orange, the rest
  pale yellow; control points draw as circles (selected = green).
- **Terrain**: ground base-color picker (live — the world tints the same
  frame), `+ New terrain` palette entries with per-entry color picker,
  rename, and **layer** (sprite Z). Below the road Z (~0.25) paint tints
  the ground under the roads; above it paint covers them (dirt across the
  asphalt). Click a swatch/row to paint with it (`●` marks the active one);
  per-entry dab counts; deleting an entry hides its dabs (they revive if
  the name returns), renames follow the dabs.
- **Delivery locations**: place pickup and dropoff markers with the Jobs
  tool (`5`), select them to move, rename, or change their kind, and delete
  them with `Del`. Each pickup automatically offers one job for every
  dropoff in the map.
- **Map file**: filename box (sanitized to a bare `*.xml` — the editor can
  never write outside `data/maps/`), Save / Load / **Set active** (copies
  the working map to `default.xml` so it becomes the driven world) /
  Clear (two-step confirm), one-click list of saved maps, status line,
  live cursor coordinates, unsaved indicator.
- Saves are atomic (tmp + rename) so a crash mid-save never corrupts a map.

## File format (`data/maps/<name>.xml`)

```xml
<map name="default" version="1">
  <ground color="#4B983B" />
  <terrain name="dirt" color="#7A5C3E" layer="0.1" />
  <road name="ring_road" closed="true">
    <point x="1500.0" y="0.0" />
  </road>
  <dab terrain="dirt" x="10.0" y="20.0" radius="80.0" />
  <delivery_location id="yard" name="Farm Yard" type="pickup" x="250.0" y="300.0" />
  <delivery_location id="shop" name="Town Shop" type="dropoff" x="2500.0" y="100.0" />
</map>
```

- World units = pixels, Y-up — the same space `src/roads.rs` stamps in.
- Loader is lenient: bad `<point>`/`<dab>`/`<terrain>` rows are skipped,
  unknown elements ignored, missing names defaulted, bad colors fall back
  to green. Only broken XML / wrong root errors. Old roads-only files load
  with default green ground + empty palette.
- Roads with fewer than 2 points are kept (work-in-progress) but not
  stamped by the game.
- Dabs reference palette entries by name: recolouring/re-layering an entry
  updates every dab at the next restamp.
- Delivery locations are saved as map data; ids must be unique, while
  `type` is `pickup` or `dropoff`. Bad coordinate rows are skipped and
  older maps without these elements still load unchanged.
- Jobs are generated at runtime from pickup/dropoff pairs, so moving,
  adding, or removing a location updates the available offers.

## Wiring notes (for future work)

- `src/roads.rs::active_roads()` prefers `default.xml`, falls back to the
  demo oval. Hot reload is live: while driving with the editor closed,
  `default.xml` mtime is watched and the base layers (roads + terrain +
  ground color) restamp on change; while editing, a version-gated preview
  (restamps only when the working map's `generation` changes) shows the
  working map, and the base layers stay hidden so deleted things can't
  ghost underneath.
- `src/terrain.rs` owns the paint rendering (one shared unit-circle mesh,
  one material per palette color, one entity per dab) plus the ground-color
  sync (startup + while-editing + close + hot reload).
- `EditorMode` / `EditorState` are public resources: driving (`drive.rs`),
  camera follow and Esc-quit (`scene.rs`) all yield while `active`.
  `EditorState::generation` + `begin_change`/`touch`/`undo` are the mutation
  API — always go through them so preview, history and the unsaved flag
  stay in sync. Paint strokes snapshot once per press; slider/palette drags
  are flag-only.
- `src/map_data.rs` owns the map XML format (`Vec2` geometry) and stays
  unit-tested without a window.
