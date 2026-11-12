# This is the experimental 3D renderer (`mtt_game3d`, Bevy 3D).

- Launched from the Launcher (`launcher/`) — the "Play (Experimental 3D)"
  button spawns `target/{debug,release}/mtt_game3d(.exe)` with no args
  (it takes none yet; shows a friendly status if the binary isn't built).
- Or run directly: `cargo run -p mtt_game3d`
- Current state is an experimental 3D game: a warm spinning cube and walker
  over rolling hills, with Bevy's physically based Earth atmosphere, a moving
  shadow-casting sun, and ambient light that changes from day through twilight
  to night. Press `L` for the Lighting panel to set the time, pause or resume
  the cycle, and choose how long an in-game day lasts.
- `src/time_of_day.rs` owns the independent `TimeOfDay` resource and clock
  plugin. Sky and future systems can read the clock without depending on the
  atmosphere or lighting implementation.
- `src/sky.rs` creates the atmospheric scattering medium, sun, and lighting
  controls. The player's camera uses Bevy's atmosphere settings and
  environment-map lighting; clouds are not part of this first pass.
- Spin math is pure + tested (`spin_step`: speed * dt with TAU wrap, so
  long sessions never drift); the system stores the angle in a `SpinAngle`
  component so rendering always goes through that one helper.
- Terrain (`src/terrain/` — its own system, not inline in the demo): the
  heightmap approach for now, built to grow into smooth voxels and later a
  full density approach without rewrites.
  - `terrain/height_source.rs`: the `HeightSource` trait (anything that can
    answer "how high is the land here?") + `NoiseHeightSource` (seeded
    fractal value noise, rolling hills in `0..=height_scale`, same seed =
    same world) + `FlatHeightSource`. Pure + tested.
  - `terrain/mesh.rs`: `build_terrain_mesh` samples any source on a grid
    with smooth gradient normals (the "smooth" in smooth voxels), height-
    blended sand, dirt, grass, and stone textures, and world-scaled planar
    UVs. Low ground fades from sand through dirt, ordinary elevations stay
    grassy, and high ground blends into stone. The textures repeat about
    every 2.86 world metres (350 repeats per kilometre), preserving detail
    and alignment across persistent-world chunk seams. Sand uses Dirt_18,
    soil uses Dirt_01, grass uses Grass_10, and high ground uses Stone_01.
    Blend bands are normalized by the map height scale: sand/dirt at 8-18%,
    dirt/grass at 18-30%, grass through 68%, and grass/stone at 68-88%.
    Persistent world chunks use the loaded neighbourhood's height range.
    Resolution is clamped (1..=256) so wild configs can't blow up. Pure +
    tested.
  - `terrain/mod.rs`: `TerrainConfig` resource (total size, chunk tiling,
    per-chunk resolution, height scale, seed, octaves), `Terrain` component
    (live config copy for future editor brushes), `TerrainChunk` component
    (which tile this entity draws), `TerrainPlugin` (spawns one mesh entity
    per chunk + `T` regrows all tiles with a fresh seed — same rebuild path
    the editor will use).
- Chunking: the demo world tiles **5x5 chunks** over a 100x100 footprint
  (64 quads per chunk side). Seams are invisible by construction — every
  tile samples the same global noise at shared edge coordinates, so heights,
  normals, surface blends, and texture coordinates agree across borders with
  no stitching pass (pinned by the `neighbour_chunks_share_seamless_edges`
  test).
- Persistent world chunks (`src/world_chunks.rs`) are the first step toward
  the planned Australia-scale editor, separate from those map-local demo
  tiles. `ChunkCoord` addresses a fixed 1 km square in a projected-metre
  grid; negative coordinates use floor semantics. `WorldChunkStore` writes
  each chunk to `world/chunks/<x>_<z>/terrain.bin` (versioned little-endian
  height grid) and `objects.ron` (chunk-local object list). New chunks start
  flat with no objects; loads validate dimensions, finite heights, object
  values, and matching neighbour edges. DEM claiming/downloading and
  world-editor integration are still future steps; the existing
  `data/maps3d/` format remains unchanged.
- Global coordinates (`src/world_coords.rs`) use GDA2020 latitude/longitude
  projected to GDA2020 / Australian Albers (EPSG:9473), using the GRS 1980
  ellipsoid and the EPSG standard parallels. The CRS false origin `(0, 0)`
  is the permanent world origin; no map or session applies a local offset.
  Projected easting maps to world X, northing to world Z, and each 1,000 m
  square maps directly to `ChunkCoord` with floor-based negative handling.
  Geographic input must be GDA2020 (WGS 84 values are not silently
  transformed); chunk-local coordinates stay in `[0, 1000)` metres.
- Persistent chunk terrain (`src/world_terrain.rs` and
  `terrain/mesh.rs`) can be previewed by launching with
  `--world-chunk=412,-873` or `--world-latlon=-31.95,115.86`. Optional
  `--world-dir=PATH` selects the world folder (default `world`) and
  `--world-radius=N` loads a square around the selected chunk (default 1,
  at most 4). Missing chunks are left unbuilt; unreadable chunks are
  skipped with a warning. Loaded terrain is meshed from its stored height
  grid (render resolution is capped at 128 quads per side), placed relative
  to the selected chunk to preserve float precision, and sampled by the
  walker. Shared border samples are reconciled on load;
  adjacent chunk meshes also use each other's edge samples for matching
  normals. World mode leaves the existing map/editor data untouched and
  disables the map-local sculpt editor; runtime streaming and sculpt/save
  integration are still future work.
- Maps (`src/maps/` — authored worlds, never procedural soup): each map is
  a folder under `data/maps3d/<id>/` with a `map.xml` record (id, name,
  author, version, description, size in chunk tiles like 4x9 = 36 chunks,
  chunk size, resolution, height scale, noise seed/octaves, optional
  heightmap + objects file refs). Ships with `default_hills` (5x5 noise
  hills + 3 demo props).
  - `maps/heightmap.rs`: optional authored heights CSV (one big grid,
    row-major from min-z); bilinear `GridHeightSource` speaks the plain
    `HeightSource` dialect, so authored land plugs in with zero
    special-casing. Missing/corrupt grids warn and fall back to noise.
  - `maps/objects.rs`: static props with x/y/z (y optional → ground-clamped)
    plus yaw/scale; `kind` is the future asset hook, drawn as colour-coded
    marker cubes for now. Warn-and-skip rows, never a dead map.
  - `maps/mod.rs`: total `load_map` (always boots — builtin hills on any
    failure), `--map=<id>` picking, one shared `TerrainHeights` resource
    sampled by terrain + player alike. `T` only regrows procedural maps;
    hand-made land stays put.
- Controls: `--map=<id>` picks the world, `WASD`/arrows walk
  (camera-relative — `W` is away from you), `Shift` sprints, `Space`
  jumps, click captures the mouse for looking, `V` flips first/third
  person (first is the default), `L` opens the Lighting panel, `E` opens the
  World Editor, `Esc` frees the
  mouse first, then closes the editor, then quits, `T` regrows
  procedural land (editor closed). Window is titled
  "Milk Toast Taco — Experimental 3D".
- World Editor (`src/editor.rs` — in-game terrain sculpt panel): press `E`,
  the walker freezes and the camera becomes an orbit rig (`RMB`-drag orbit,
  wheel zoom, `WASD` pan). `LMB` sculpts with raise / lower / flatten /
  smooth / roughen brushes (radius + strength sliders, clearly selected
  brush, tool-tinted ring cursor), picking ray-marches the live height math
  (no GPU picking). Roughen uses a stable spatial noise field, so the same
  stroke is repeatable. Opening bakes noise maps into an editable grid;
  dabs re-mesh only overlapped tiles; `Ctrl+Z` undoes whole strokes (25
  deep). Saving offers both "save as new map" (fresh folder, never
  clobbers) and two-click "overwrite this map" (atomic writes, version
  bump, objects carried over with ground-baked y). Brushes, picking,
  dirty-tile math, and both serializers round-trip through tests.
- Player (`src/player.rs` — its own module, not inline in the demo): a blue
  capsule walker with smoothed kinematic arcade movement. Velocity ramps
  toward the wish direction (snappy on the ground, floaty air control),
  `Space` jumps under gravity, and terrain "collision" is
  ground-clamping — feet sample the exact same `HeightSource` the mesher
  drew, so you always land on the visible hills (even ones regrown under
  you with `T`). World-edge clamping keeps you on the land, facing eases
  toward travel (third person) or the look yaw (first). `V` toggles
  first-person eyes (body hidden) and a smoothed third-person boom, both
  steered by one click-to-capture mouse look; movement is always
  camera-relative. All the math (wish dir, camera-relative steering,
  acceleration, gravity/landing, look angles, bounds, turning with wrap,
  camera damping) is pure + tested.
- Like `mtt_game`, the binary keeps its console visible during early
  bring-up so Bevy/wgpu errors stay readable.
- Diagnostics from game3d systems and Bevy are timestamped and appended to
  `logs/log.md` in the working directory. Entries include a severity and
  source; panics are recorded as Fatal. Game systems and future mods can use
  the public `logging` module for notes, warnings, errors, and custom entries.
- Next steps (not built yet): claim/download DEM terrain into persistent
  chunks, stream chunks as the player travels, edit/save world chunk terrain
  and objects in the world editor, and share saves/profiles with the 2D game.
