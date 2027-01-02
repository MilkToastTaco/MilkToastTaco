# This is the experimental 3D renderer (`mtt_game3d`, Bevy 3D).

- Launched from the Launcher (`launcher/`) — **Play 3D (Experimental)**
  opens the active profile's world picker; **Play 3D (Multiplayer)** scans the
  local network and joins a selected host using the active profile name.
  Game3D also accepts `--player-name=<name>` and `--mp-join=<address:port>`
  for multiplayer launches.
- Or run directly: `cargo run -p mtt_game3d`
- Game3D uses the theme selected from **Launcher > Themes**. Add XML themes
  under `%APPDATA%\MilkToastTaco\themes\`; see `docs/themes.md` for the format.
- Current state is an experimental 3D game: a walker
  over rolling hills, with Bevy's physically based Earth atmosphere, a moving
  shadow-casting sun, and ambient light that changes from day through twilight
  to night. Press `L` for the Lighting panel to set the time, pause or resume
  the cycle, and choose how long an in-game day lasts.
- LAN multiplayer supports up to four players including the host. Open an
  expandable world, press `F3`, choose **Multiplayer**, then host the open
  world. Clients join through the Launcher. The host owns the save; this
  first milestone synchronizes on-foot movement and jumping only. Vehicles,
  inventory, shops, gameplay actions, and edited terrain are not synchronized
  yet. See [Game3D LAN Multiplayer](../docs/game3d_multiplayer.md).
- A live, smoothed frames-per-second counter appears in the top-right corner.
  Press `F4` to open the Performance menu for session-average, lowest and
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
  heightfields, with one surface height per horizontal position; caves and
  overhangs are not supported. Map tiles share an editable height grid,
  generated from seeded noise or loaded from `heights.csv`. Meshes and
  colliders are rebuilt for affected tiles when that grid changes.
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
- Chunking: the authored demo map tiles **5x5 chunks** over a 100x100 footprint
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
  height grid) and `objects.ron` (chunk-local object list). Legacy
  `density.bin` files are ignored and left untouched. New chunks start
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
  `--world-radius=N` overrides the F3 distance (at most 15). The default game
  instead starts in a seeded expandable world; use `--map=default_hills` for
  the old editable map. In chunk preview mode missing chunks are left unbuilt;
  unreadable chunks are skipped with a warning. Loaded height grids are meshed and placed
  relative to the selected chunk to preserve float
  precision, and sampled by the walker. Shared height-grid border samples are
  reconciled on load; conflicting authored border samples are averaged with
  a warning, without modifying saved fields. Neighbour samples provide
  continuous edge normals. World mode leaves the existing map/editor data untouched
  and disables the map-local sculpt editor. The default world streams
  terrain around the player or occupied vehicle; see `docs/game3d_world.md`.
  The   generated landscape has broad plains, valleys and seed-shaped mountain
  ranges; latitude, elevation and moisture blend cold, forest and plains
  ground textures, exposed stone and snowy peaks. Moist mid-elevation slopes
  support denser trees and bushes, while flats and high peaks stay sparser.
  F3 Performance settings can replace distant tree models with player-facing
  billboards up to the overall vegetation view distance. Existing version 1
  and 2 world definitions keep their seed and resolution when upgraded.
  Editing persistent world chunks remains future work. The F3 Terrain menu can
  reset the expandable world with a new seed while keeping player and career
  saves.
  Persistent-world roads use per-world road-class definitions and stable
  seeded spline routes; their chunk-clipped dirt meshes follow stored terrain
  and remain aligned as the world streams. See `docs/game3d_roads.md`.
  Seeded pickup depots appear beside generated roads where their full footprint
  fits reasonably gentle ground. Their named terminal opens on foot with **F**
  or controller **X**; the menu shows the depot number, and each depot has a
  usable diesel bowser. Orders and the `pickup_spawn_area` marker are reserved
  for future delivery gameplay.
  See `docs/game3d_depots.md`.
- Maps (`src/maps/` — authored worlds, never procedural soup): each map is
  a folder under `data/maps3d/<id>/` with a `map.xml` record (id, name,
  author, version, description, size in chunk tiles like 4x9 = 36 chunks,
  chunk size, resolution, height scale, noise seed/octaves, and optional
  heightmap and objects file refs). Legacy density references are ignored:
  the heightmap is used, or noise if the heightmap is missing or invalid.
  Volumetric-only shapes are not preserved. Ships with `default_hills` (5x5 noise
  hills + 3 retained object placements).
  - `maps/heightmap.rs`: optional authored heights CSV (one big grid,
    row-major from min-z); triangle-interpolated `GridHeightSource` speaks the plain
    `HeightSource` dialect, so authored land plugs in with zero
    special-casing. Missing/corrupt grids warn and fall back to noise.
  - `maps/objects.rs`: static prop data with x/y/z, yaw and scale; `kind`
    is the future asset hook. Placements load and save but are not currently
    rendered or collidable. Warn-and-skip rows, never a dead map.
  - `maps/mod.rs`: total `load_map` (always boots — builtin hills on any
    failure), `--map=<id>` picking, one shared `TerrainHeights` resource
    sampled by terrain + player alike. `T` only regrows procedural maps;
    hand-made land stays put.
- Controls: `--map=<id>` picks an authored map, `WASD`/arrows walk
  (camera-relative — `W` is away from you), `Shift` sprints, `Space`
  jumps, click captures the mouse for looking, `C` flips first/third
  person (first is the default), `L` opens the Lighting panel, `V` opens
  the Vehicles menu to spawn the Kei Truck, Ford F-150, excavator, or trailer, and `E` enters
  a nearby vehicle; `F2` opens the World Editor on authored maps, `F3` opens Configuration,
  `B` opens Finances, `J` opens the Job Board, `P` opens the Shop,
  `I` opens Inventory, and `X` opens the on-foot Radial Menu.
  `Esc` or clicking outside it
  closes the Radial Menu. A gamepad left stick walks, right stick looks,
  `A` jumps, and `X` enters or exits nearby vehicles. `Y` opens the Radial
  Menu; use the right stick to highlight a segment and `A` to select it.
  `B` closes the Radial Menu. In a vehicle, `RT` accelerates, `LT` brakes
  and reverses, the left stick steers, `Y` switches the camera view, and
  `B` rights the vehicle. Keyboard and mouse controls remain available.
  Typing in a UI field pauses on-foot movement and jumping.
  Camera notices name the selected view after switching on foot or in a
  vehicle; enable or disable them under **F3 > Notifications**. Looking with
  the right stick in a vehicle automatically selects Free Follow.
  The centered on-foot reticle is white normally, green over a holdable object,
  orange over a movable hinge, and red over a placed item that cannot be held.
  The reticle is hidden while driving.
  In a vehicle, `W`
  accelerates, `S` brakes and reverses, `A`/`D` steer, `R` rights the
  vehicle, `C` switches fixed/free follow views, and `E` exits after stopping.
  Back the F-150 up until the tow-ball and trailer hitch markers are within
  about 0.4 m, then press `G` to couple or uncouple the trailer.
  When the controls are neutral and the vehicle is nearly stopped, it holds
  its position instead of creeping or sliding.
  New worlds start without the Kei Truck, Ford F-150, or test excavator; select them from
  the Vehicles menu when you want them. While driving the excavator, `Q`/`E`
  swing the upper body, Numpad `8`/`2` raise and lower the boom, Numpad `6`/`4`
  move the stick, and Numpad `9`/`7` curl and uncurl the bucket. Stop and press
  `F` or gamepad `X` to exit the excavator; its arm controls remain keyboard-only.
  The free vehicle view uses captured mouse look and slowly turns behind the
  moving car. `Esc` frees the mouse first, then closes any open menu (including
  Vehicles, Inventory and the Radial Menu) before quitting. `T` regrows
  procedural land (editor closed). Window is titled
  "Milk Toast Taco — Experimental 3D".
- Configuration (`F3`) has Terrain, World, Multiplayer, HUD, Notifications,
  Police, Developer, and Save Games categories.
  The Developer category can render collision shapes for all colliders or
  only spawned vehicles. Notifications appear in the top-right corner, newest first,
  fade out automatically, and can be given a custom lifetime by gameplay
  systems. The Notifications category sets their default display time from
  1 to 15 seconds and can enable or disable the successful auto-save notice
  and camera-change notices (both enabled by default). HUD
  toggles show or hide the Time, Date, and FPS readouts independently. Terrain,
  HUD, notification, and frame-limit settings persist in the user's
  `game3d_settings.xml` file
  (`%APPDATA%\MilkToastTaco\game3d_settings.xml` on Windows). Save Games
  creates named `.sav` files and discovers saves to load; on Windows they
  are stored under `%APPDATA%\MilkToastTaco\saves3d\`; see
  `docs/game3d_save_system.md` for the provider and file details. The World
  category can set periodic auto-saves from 15 seconds to 10 minutes, or
  disable them; they default to 60 seconds. Manual saves, exit saves, and
  saves when returning to the Launcher are unaffected. The Terrain
  category has switches for driving terrain deformation, tyre tracks, and dirt
  particles. All three are enabled by default. Turning deformation or tracks
  off stops new ruts or marks from being created, while existing changes
  remain for the session; turning particles off clears the current puffs.
  The Performance section provides a frame limit from
  1 to 100 FPS, starting at 60, and a chunk view distance of 1–15
  one-kilometre chunks in each direction around the player in the expandable
  world. The maximum setting can load a 31 × 31 chunk area and uses
  substantially more memory and generation time.
- The Police category sets the wanted level from 0 to 10. Setting it above
  zero brings in officers, one per wanted level. They search near the player's
  last known position, pursue when the player enters their 30-metre forward
  field of view, and draw their pistol while chasing. An officer within 1.8 m
  arrests the player and clears the wanted level; officers then return to
  patrol. See `docs/game3d_police.md`.
- The wallet foundation reads bank offers from `data/banks.xml`. Gameplay
  systems can give and spend player cash, check affordability, and open
  separate debit or credit accounts with bank-defined limits. Wallet state
  persists in Game3D save files.
- The company foundation supports single-owner companies with a $500 default
  registration fee, optional startup investment from an owner's bank account,
  separate company cash, and loans managed independently of personal finances.
  Company records, balances and loan history persist in Game3D saves. Company
  loans require a company debit account at the lender; ownership shares and
  employee management are not implemented yet. The `B` Company Overview shows
  company cash, current debt, recorded lifetime operating results, and graphs
  of monthly operating results and recent cash balances. The fee is configured
  in `data/company_system.xml`.
- The `J` Job Board reads typed contracts and objectives from `data/jobs.xml`.
  The central manager saves accepted contract snapshots, objective progress,
  completion and wallet payouts with named saves. Profession plugins register
  objective handlers by `job_type` and publish player-scoped job events; the
  sample survey, delivery, construction and farming objectives are not
  connected to gameplay yet. See `docs/game3d_jobs.md`.
- The `P` Shop lists products and prices from `data/shop3d.xml`. Choose a
  personal bank account to pay at checkout; debit cards spend their balance,
  while credit-card purchases add to debt. The Shop includes the Surveyor's
  Total Station. Move it into an active
  inventory slot, open the `X` Radial Menu and choose **Place Total Station**.
  Aim the first-person preview; press `Q` or `E` to rotate it in 15-degree
  steps, right-click to place the model, or press `Esc` to cancel. When nearby,
  use the Radial Menu's **Pick Up
  Surveyor's Total Station** option to return it to inventory, or choose
  **Adjust Total Station**. Use `Up`/`Down` to tilt the head and `Left`/`Right`
  to rotate the alidade through 360 degrees, both in 0.25-degree steps.
  Scrolling adjusts rotation faster; hold `Shift` while scrolling for faster
  tilt. The on-screen gauges show both settings. `Enter` or `Esc` ends
  adjustment and restores movement; closing the controller does the same. A
  green notification confirms when the adjustment is complete. Successful
  Shop checkouts also show a green notification after the items are added to
  your inventory and add a Paper Receipt. Move it to an active slot and use
  **View Receipt** in the `X` Radial Menu to see item prices, in-game purchase
  time and unique asset IDs. Shop-bought inventory items have separate
  registered ownership records; receipts are informational and do not decide
  ownership. See `docs/game3d_ownership.md`. Placed tools and storage
  containers now save their position and rotation. While deployed, it is
  marked **Currently Placed** and cannot be used. To survey, choose **Activate Total
  Station**, select a pole within 500 metres and press **Activate Laser**. The
  controller shows a visible red beam, distance, elevation and angles; it
  fine-aims automatically when the beam is within one metre of the prism
  target. Adjust with the controller sliders or arrow keys. See
  `docs/game3d_surveying.md`. You can also buy a Fire Extinguisher for **$299**
  or a Lighter for **$199**. Move either into an active slot, then use the
  **X** Radial Menu's **Put Down** option to place it; nearby placed items can
  be picked up from that menu. Equip the extinguisher from its radial option
  and hold the left mouse button to spray harmless white particles. Open the
  radial menu again and choose **Unequip Fire Extinguisher** to put it away.
  The lighter has no ignition effect yet. See `docs/game3d_fire_tools.md`.
- Buy the **Wooden Door** for $800, move it to an active slot and choose
  **Place Door** in the `X` Radial Menu. Aim the build preview and right-click
  to place it. Look at the door panel (not its frame), hold **Right Mouse
  Button** and drag left or right to open or close it; the camera stays still.
  Open doors are saved with their world, and nearby doors can be picked up
  through the Radial Menu. The hinge interaction can also be configured for
  other model parts. See `docs/game3d_openable_objects.md`.
  Buy the **Generic Drone** from the Shop for $700, put it in an active slot,
  and choose **Use Drone** from the Radial Menu to place it. Walk within three
  metres, choose **Fly Drone**, and pilot with **W/A/S/D**; **A** strafes left
  and **D** right, with a reduced bank in the opposite direction to the
  sideways movement; **Left/Right** yaws, and
  **Up/Down** changes altitude. Its propellers spin while flying. Press **Esc**
  to land it below its current position when the altitude readout is green
  (within five metres of the ground); if it's white, you'll need to descend
  first. The FPV HUD shows altitude and speed, and the player stats panel
  returns when you land. See `docs/game3d_drone.md`.
- The `B` Finances menu manages personal bank accounts, transfers, credit
  payments, personal loans and fees, and lets the player create and manage
  company funds and loans. Company loans are borrowed into and repaid from
  company cash, and require the company to open an account at the lender. Loan
  interest and fees use a simple finance calendar with 30-day months and
  12-month years; pausing the world clock pauses finance time. Property
  finance is not available yet.
- Inventory (`src/inventory.rs`): the player carries up to 50 kg, with item
  weights loaded from `data/items.xml`. Press `I` to manage general storage
  and five active item slots; opening the menu releases the mouse and pauses
  walking. One item at a time can be moved between storage and active slots.
  The inventory starts empty, and the catalogue simulates pickups until
  world item pickups are implemented. Inventory state persists in named
  Game3D saves.
- Liquids (`src/liquids.rs`): reusable, mixed-volume containers use liquid
  definitions from `data/liquids.xml` and capacity from `data/items.xml`.
  Density updates placed holdable and physics mass; aimed HUD readouts show
  capacity and mixture percentages, and placed contents persist in world saves.
  The Oil Barrel is the first general-purpose container; player-facing barrel
  filling and pouring are not available yet. The placeable Fuel Bowser
  dispenses petrol, while generated pickup depots have a diesel bowser; both
  pump at 50 L/min for $2.00/L into compatible vehicle tanks. Attach the nozzle
  to the filler to start, then pick it up and release it away from the filler
  to stop and invoice only the delivered amount. Pay from a personal bank
  account and optionally add a Paper Receipt to inventory. Fuel transactions
  are saved.
  See `docs/game3d_liquids.md`.
- Radial Menu: press `X` on foot for a centered, semi-transparent circle.
  Five active-item segments fill the top half; the selected item's option
  segments fill the bottom half. Options are listed in an item's
  `<radial_options>` element in `data/items.xml` and
  emit an `ItemRadialActionSelected` message for gameplay systems to handle;
  placeable tools use these actions to enter placement mode, with nearby
  placed tools adding pickup options. Opening the menu releases the mouse and
  pauses walking; clicking outside the ring closes it. Gamepad `Y` opens it,
  the right stick highlights a segment, `A` selects, and `B` closes it.
- World Editor (`src/editor.rs` — authored-map terrain sculpt panel): launch an
  authored map such as `--map=default_hills` and press `F2`,
  the walker freezes and the camera becomes an orbit rig (`RMB`-drag orbit,
  wheel zoom, `WASD` pan). `LMB` sculpts with raise / lower / flatten /
  smooth / roughen surface tools
  (radius + strength sliders, clearly selected brush, tool-tinted ring
  cursor), picking ray-marches the live height grid (no GPU picking).
  Roughen uses a stable spatial noise field, so the same stroke is repeatable.
  Dabs queue only affected tiles;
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
  two-click overwrite store the height grid and objects, excluding temporary
  wheel ruts. Legacy density files are left untouched but ignored.
- Player (`src/player.rs` — its own module, not inline in the demo): a blue
  capsule walker with smoothed kinematic arcade movement. Velocity ramps
  toward the wish direction (snappy on the ground, floaty air control),
  `Space` jumps under gravity, and terrain "collision" is
  ground-clamping — map feet sample the same heightfield the mesher
  drew. World-edge clamping keeps you on the land, facing eases
  toward travel (third person) or the look yaw (first). `C` toggles
  first-person eyes (body hidden) and a smoothed third-person boom, both
  steered by one click-to-capture mouse look; movement is always
  camera-relative. All the math (wish dir, camera-relative steering,
  acceleration, gravity/landing, look angles, bounds, turning with wrap,
  camera damping) is pure + tested.
- Data-driven vehicle definitions (`src/vehicle_definitions/`) load typed
  specs from `data/vehicles3d/<vehicle>/vehicledata.xml` and recognized
  folder mods' `vehicles/<vehicle>/vehicledata.xml`, including price, seats,
  registration, globally reusable parts, and optional runtime tuning. The
  catalog is loaded at startup and built-in definitions take precedence over
  duplicate mod IDs. Engine parts store physical specifications rather than
  computed power or torque. The Ford F-150 is the first catalog vehicle wired
  to gameplay; model, wheel layout, handling, suspension, mass, and chassis
  collision settings come from its XML package. Its fuel tank, fuel type, and
  per-distance fuel use are also defined there. Optional sound and script
  folders are recorded but not loaded or executed; see
  `docs/vehicle_definitions_3d.md`.
- Vehicle (`src/vehicle.rs`): the low-poly Kei Truck and Ford F-150 are
  available from the `V` Vehicles menu in new worlds. The F-150's separate
  body, tire, and rim nodes are attached to the shared suspension and wheel
  animation. Multiple F-150s can be spawned; each has a persistent instance
  ID and owner player ID and is saved with its world. Vehicle driving is not
  yet synchronized over LAN. Entering hides the
  walker and eases the camera behind the car;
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
  - Trailer (`src/trailer.rs`): trailers are loaded from the XML trailer
    catalog and spawned from **V > Trailers**. The small tandem trailer uses
    its named hitch, tire, and rim nodes; press `G` while driving the F-150
    when the two hitch points are within 0.4 m. Attached trailers follow the
    truck, animate their wheels, persist with the world, and synchronize over
    LAN through host-approved coupling requests.
  Driving on soft terrain leaves temporary dirt-textured tyre tracks that
  become more prominent with repeated passes, without deforming the ground.
  Wheelspin also creates short-lived dirt and dust puffs on soft ground; the
  effect is capped and batched for rendering, and can be disabled in F3 →
  Terrain.
  The on-foot capsule collides with vehicles and props; exiting the car
  requires a clear space.
  The car starts above the terrain and settles onto its suspension; `R` or
  the on-screen button lifts it upright if it overturns.
  The truck's named wheels steer, spin and follow the suspension; they are
  animated rather than independent rigid bodies. See `docs/vehicle_3d.md`
  and `docs/physics_3d.md` for tuning and limitations.
- Excavator (`src/excavator.rs`): a separately drivable test vehicle is
  available from the `V` Vehicles menu. Its upper body swings independently
  from the tracked chassis, and the boom, stick and bucket articulate through
  keyboard controls. Its named model parts are arranged around the excavator's
  pivots; hydraulic cylinders follow their attachment points, and the bucket's
  two-link dog-bone linkage stays connected while it curls. It shares the
  existing vehicle suspension and driving physics.
- Like `mtt_game`, the binary keeps its console visible during early
  bring-up so Bevy/wgpu errors stay readable.
- Diagnostics from game3d systems and Bevy are timestamped and appended to
  `logs/log.md` in the working directory. Entries include a severity and
  source; panics are recorded as Fatal. Game systems and future mods can use
  the public `logging` module for notes, warnings, errors, and custom entries.
- Next steps (not built yet): claim/download DEM terrain into persistent
  chunks, stream chunks as the player travels, edit/save world chunk terrain
  and objects in the world editor, and share saves/profiles with the 2D game.
