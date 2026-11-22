# This is the experimental 3D renderer (`mtt_game3d`, Bevy 3D).

- Launched from the Launcher (`launcher/`) — the "Play (Experimental 3D)"
  button spawns `target/{debug,release}/mtt_game3d(.exe)` with no args
  (it takes none yet; shows a friendly status if the binary isn't built).
- Or run directly: `cargo run -p mtt_game3d`
- Current state is an experimental 3D game: a walker
  over rolling hills, with Bevy's physically based Earth atmosphere, a moving
  shadow-casting sun, and ambient light that changes from day through twilight
  to night. Press `L` for the Lighting panel to set the time, pause or resume
  the cycle, and choose how long an in-game day lasts.
- A live, smoothed frames-per-second counter appears in the top-right corner.
  Press `P` to open the Performance menu for session-average, lowest and
  highest FPS, plus a one-minute graph. Its green line shows each second's
  average and its red line shows that second's slowest frame, so short
  stutters remain visible. Statistics include startup and reset on exit.
- `src/time_of_day.rs` owns the independent `TimeOfDay` resource and clock
  plugin. Sky and future systems can read the clock without depending on the
  atmosphere or lighting implementation.
- `src/sky.rs` creates the atmospheric scattering medium, sun, and lighting
  controls. The player's camera uses Bevy's atmosphere settings and
  environment-map lighting; clouds are not part of this first pass.
- Spin math is pure + tested (`spin_step`: speed * dt with TAU wrap, so
  long sessions never drift); the system stores the angle in a `SpinAngle`
  component so rendering always goes through that one helper.
- Terrain (`src/terrain/`): live map and persistent-world terrain are
  sampled signed-density volumes (`positive = solid`, `negative = air`)
  meshed with Surface Nets. `terrain/density.rs` owns the bounded field,
  heightfield conversion, chunk-region extraction, interpolated normals,
  UVs, and surface material weights. Map tiles share one padded density
  volume; persistent 1 km height chunks are converted with neighbour
  samples so their Surface Nets meshes meet without cracks.
  - `terrain/height_source.rs` and `maps/heightmap.rs` remain compatibility
    inputs: seeded noise and existing `heights.csv` maps are converted to a
    density volume at runtime. Legacy heightfield mesh helpers remain for
    older callers and tests.
  - Surface material weights still fade from sand through dirt and grass to
    stone; textures repeat about every 2.86 world metres. Sand uses
    Dirt_18, soil uses Dirt_01, grass uses Grass_10, and high ground uses
    Stone_01.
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
  height grid), canonical `density.bin` (the exact sampled field), and
  `objects.ron` (chunk-local object list). Legacy height-only chunks are
  converted to padded density volumes at runtime, and save operations promote
  height-only chunks to density storage. Loads round-trip field bounds,
  spacing, dimensions, and samples. New chunks start
  flat with no objects; loads validate terrain dimensions, finite values,
  object data, and matching height-grid neighbour edges. DEM
  claiming/downloading and editing persistent world chunks remain future steps.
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
  skipped with a warning. Loaded height grids are converted to density
  volumes, placed relative to the selected chunk to preserve float
  precision, and sampled by the walker. Shared height-grid border samples are
  reconciled on load. For rendering, density fields use a shared vertical
  grid and shared border/halo samples; conflicting authored border samples
  are averaged with a warning, without modifying saved fields. If the common
  grid exceeds the density sample limit, the original fields render with a
  warning and may have seams. World mode leaves the existing map/editor data untouched
  and disables the map-local sculpt editor; runtime streaming and editing
  persistent world chunks remain future work.
- Maps (`src/maps/` — authored worlds, never procedural soup): each map is
  a folder under `data/maps3d/<id>/` with a `map.xml` record (id, name,
  author, version, description, size in chunk tiles like 4x9 = 36 chunks,
  chunk size, resolution, height scale, noise seed/octaves, optional legacy
  heightmap, canonical density, and objects file refs). Existing maps load
  unchanged: a valid density file is preferred, while old height grids/noise
  are converted as a compatibility fallback. Saves also keep a projected
  heights CSV for older map tooling. Ships with `default_hills` (5x5 noise
  hills + 3 retained object placements).
  - `maps/heightmap.rs`: optional authored heights CSV (one big grid,
    row-major from min-z); bilinear `GridHeightSource` speaks the plain
    `HeightSource` dialect, so authored land plugs in with zero
    special-casing. Missing/corrupt grids warn and fall back to noise.
  - `maps/objects.rs`: static prop data with x/y/z, yaw and scale; `kind`
    is the future asset hook. Placements load and save but are not currently
    rendered or collidable. Warn-and-skip rows, never a dead map.
  - `maps/mod.rs`: total `load_map` (always boots — builtin hills on any
    failure), `--map=<id>` picking, one shared `TerrainHeights` resource
    sampled by terrain + player alike. `T` only regrows procedural maps;
    hand-made land stays put.
- Controls: `--map=<id>` picks the world, `WASD`/arrows walk
  (camera-relative — `W` is away from you), `Shift` sprints, `Space`
  jumps, click captures the mouse for looking, `C` flips first/third
  person (first is the default), `L` opens the Lighting panel, `E` enters
  a nearby vehicle; `F2` opens the World Editor, `F3` opens Configuration,
  and `B` opens Finances.
  In a vehicle, `W`
  accelerates, `S` brakes and reverses, `A`/`D` steer, `R` rights the
  vehicle, `C` switches fixed/free follow views, and `E` exits after stopping.
  The free vehicle view uses captured mouse look and slowly turns behind the
  moving car. `Esc` frees the mouse first, then closes the editor, Finance,
  Performance or Configuration menu, then quits. `T` regrows procedural land
  (editor closed). Window is titled
  "Milk Toast Taco — Experimental 3D".
- Configuration (`F3`) currently has a Terrain category with session-only
  switches for driving terrain deformation and tyre tracks. Both effects are
  enabled by default; turning one off stops new ruts or tracks from being
  created, while existing terrain changes and track marks remain for the
  session. The Performance section provides a session-only frame limit from
  1 to 100 FPS, starting at 60.
- The wallet foundation reads bank offers from `data/banks.xml`. Gameplay
  systems can give and spend player cash, check affordability, and open
  separate debit or credit accounts with bank-defined limits. Wallet balances
  are currently session-only; the 3D game does not yet have profile saves.
- The company foundation supports session-only, single-owner companies with a
  $500 default registration fee, optional startup investment from an owner's
  bank account, and separate company cash. The fee is configured in
  `data/company_system.xml`; company loans, ownership shares and employee
  management are not implemented yet.
- The `B` Finances menu manages personal bank accounts, transfers, credit
  payments, personal loans and fees, and lets the player create and manage
  company funds. Loan interest and fees use a simple finance calendar with
  30-day months and 12-month years; pausing the world clock pauses finance
  time. Company loans and property finance are not available yet.
- World Editor (`src/editor.rs` — in-game terrain sculpt panel): press `F2`,
  the walker freezes and the camera becomes an orbit rig (`RMB`-drag orbit,
  wheel zoom, `WASD` pan). `LMB` sculpts with 3D Add and Carve sphere
  brushes, plus raise / lower / flatten / smooth / roughen surface tools
  (radius + strength sliders, clearly selected brush, tool-tinted ring
  cursor), picking ray-marches the live density
  field (no GPU picking). Roughen uses a stable spatial noise field, so the
  same stroke is repeatable. Opening bakes noise maps into an editable grid;
  the surface tools shift density columns without discarding caves, while
  Add/Carve modify samples inside a 3D sphere. Dabs queue only affected tiles;
  up to two background tasks extract tile snapshots, and repeat edits are
  coalesced until the newest terrain has been rendered, including after the
  editor closes. Repeated samples and tiles are deduplicated in stroke undo.
  The Roads tool places spline points with left-click, projects a temporary
  road texture onto the terrain, and saves roads with the map without
  modifying the terrain. Select a road to continue it, start another, or
  delete it; Ctrl+Z also undoes road edits. See `docs/roads_3d.md`.
  Terrain collision is also rebuilt in the background; physics stays paused
  after closing until the outstanding editor changes have caught up.
  `Ctrl+Z` re-meshes only tiles touched by that stroke (25 deep).
  "Save as new map" and
  two-click overwrite store the density field and objects, plus a compatible
  height projection. Legacy height-only maps continue to load.
- Player (`src/player.rs` — its own module, not inline in the demo): a blue
  capsule walker with smoothed kinematic arcade movement. Velocity ramps
  toward the wish direction (snappy on the ground, floaty air control),
  `Space` jumps under gravity, and terrain "collision" is
  ground-clamping — map feet sample the same density surface the mesher
  drew. World-edge clamping keeps you on the land, facing eases
  toward travel (third person) or the look yaw (first). `C` toggles
  first-person eyes (body hidden) and a smoothed third-person boom, both
  steered by one click-to-capture mouse look; movement is always
  camera-relative. All the math (wish dir, camera-relative steering,
  acceleration, gravity/landing, look angles, bounds, turning with wrap,
  camera damping) is pure + tested.
- Vehicle (`src/vehicle.rs`): a starter shape-based car spawns near the
  walker. Entering hides the walker and eases the camera behind the car;
  `C` switches between fixed and free follow; free orbit holds at rest and
  eases behind the car in forward or reverse. Leaving restores the previous
  on-foot camera mode. Avian simulates the
  chassis as a rigid body, with four raycast wheel contacts, spring forces
  and grip-limited acceleration, braking and steering. Terrain has
  colliders; map/world edges block leaving loaded terrain.
  Loaded wheels create session-only ruts on soft regular-map terrain, and
  slipping wheels dig deeper; see `docs/terrain_deformation_3d.md`.
  Steering turns gradually and self-centres with speed, holding its angle
  when stopped.
  Driving on soft terrain leaves temporary dirt-textured tyre tracks that
  become more prominent with repeated passes, without deforming the ground.
  The on-foot capsule collides with vehicles and props; exiting the car
  requires a clear space.
  The car starts above the terrain and settles onto its suspension; `R` or
  the on-screen button lifts it upright if it overturns.
  Visible wheels are animated rather than independent rigid bodies. See
  `docs/vehicle_3d.md` and `docs/physics_3d.md` for tuning and limitations.
- Like `mtt_game`, the binary keeps its console visible during early
  bring-up so Bevy/wgpu errors stay readable.
- Diagnostics from game3d systems and Bevy are timestamped and appended to
  `logs/log.md` in the working directory. Entries include a severity and
  source; panics are recorded as Fatal. Game systems and future mods can use
  the public `logging` module for notes, warnings, errors, and custom entries.
- Next steps (not built yet): claim/download DEM terrain into persistent
  chunks, stream chunks as the player travels, edit/save world chunk terrain
  and objects in the world editor, and share saves/profiles with the 2D game.
