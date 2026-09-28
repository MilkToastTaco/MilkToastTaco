# Map Editor (`game/src/map_editor.rs` + `game/src/map_data.rs`)

In-game road drawing for Milk Toast Taco. Press `E` (or the top-bar
`Editor` button, or launch with `cargo run -p mtt_game -- --editor`) and
driving pauses: draw spline control points straight onto the world, drag
them around, save to `data/maps/*.xml`. The game stamps
`data/maps/default.xml` at startup — so saving as `default.xml` and
restarting is already the full draw → drive round trip.

## Controls

| Input | Action |
|---|---|
| `E` / top-bar `Editor` button | Toggle the editor (driving, follow-cam and `R` yield while open) |
| `1` / `2` | Select/move tool / Draw tool |
| Draw: left-click | Append a control point (new road auto-created when none selected) |
| Draw: right-click | Undo last point of the selected road |
| Select: click + drag | Grab a control point and move it |
| `Del` | Delete the selected point |
| WASD / arrows | Pan camera (zooms-aware speed) |
| Mouse wheel | Zoom (0.1×–8×, restored to 1× on exit) |
| `Esc` | Close editor first (work kept in memory), quit when closed |
| Point `x`/`y` drag-values | Precise numeric nudge of the selected point |

Typing in any text field (road name, filename) wins over `E`/`1`/`2`/`Del`
— the editor checks `EguiWantsInput` before stealing keys.

## Panel (left side, while editing)

- **Roads list**: click to select, rename inline, `Closed loop ⟳` toggle,
  `+ New road`, per-road delete. Selected road previews orange, the rest
  pale yellow; control points draw as circles (selected = green).
- **Map file**: filename box (sanitized to a bare `*.xml` — the editor can
  never write outside `data/maps/`), Save / Load / Clear, one-click list
  of saved maps, status line.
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
  demo oval. Hot reload (restamp without restart) is the obvious next step.
- `EditorMode` is a public resource: driving (`drive.rs`), camera follow
  and Esc-quit (`scene.rs`) all early-out while `active`.
- `src/map_data.rs` is Bevy-free (pure XML + `Vec2`) so the format stays
  unit-tested without a window.
