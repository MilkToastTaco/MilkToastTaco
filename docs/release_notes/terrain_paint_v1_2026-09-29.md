# Terrain painting v1 — green ground, palette + brush (2026-09-29)

New `game/src/terrain.rs` (`TerrainPlugin`), extended `game/src/map_data.rs`
format, Paint tool + palette UI in `game/src/map_editor.rs`, ground green in
`game/src/scene.rs`. Old roads-only maps load unchanged (default green
ground, empty palette).

## Ground goes green

- Base ground color is now fresh grass `#4B983B` (was dark grey-green).
- It is data, not a constant: `<ground color="#4B983B"/>` per map, editable
  live in the editor (the world tints the same frame), hot-reloaded and
  restored on close like everything else. Motion dots retinted darker-grass
  to match.

## Painting

- Palette (`<terrain name color layer/>`): solid colors for now, real
  textures later. `+ New terrain`, per-entry color picker / rename / delete,
  per-entry dab counts. New maps seed grass + dirt.
- Dabs (`<dab terrain x y radius/>`): one entity per dab from a shared
  unit-circle mesh + one material per color. Name-referenced, so recolors
  update all paint, deletes only hide (revive on name return), renames
  follow the dabs. Capped at 8000 with a status warning instead of a hang.
- **Layer** per entry (sprite Z, -1..5): below road Z (~0.25) paint tints the
  ground; raise it above and you paint dirt over the asphalt. Coplanar
  shimmer handled with a sub-layer epsilon.
- Brush: Paint tool (`3`), drag paints a solid interpolated trail (one undo
  snapshot per stroke), wheel sizes 8–600 px (`Ctrl`+wheel still zooms),
  log slider in the panel, see-through brush ring at the cursor tinted with
  the active color.
- Render discipline matches roads: base layer while driving (startup /
  close / hot reload), preview layer while editing, never both.

## Verification

- 14 new tests (map_data hex/ground/palette/dab roundtrip + leniency,
  brush clamp/palette resolve/stroke spacing, stamp skip-orphans +
  material sharing); `map_data`/`map_editor`/`terrain` suites all pass.
- Full `mtt_game --lib`: 99 pass, 3 fail — all 3 pre-existing at HEAD
  (2 stale density-8 road assertions vs committed density-12, 1 headless
  asset-load env issue). Clippy adds zero new warnings on touched files.
- Not yet verified in-engine (no display here) — worth one visual pass:
  paint dirt at layer 0.1 vs 0.5 over a road, check the brush ring + wheel
  sizing feel.
