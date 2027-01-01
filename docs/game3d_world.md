# Game3D expandable world

Selecting **Play 3D (Experimental)** in the Launcher opens a world picker for
the active profile, where players can start or create a world. Worlds are
stored in
`%APPDATA%/MilkToastTaco/worlds/profile_<id>/<world_id>/` on Windows (the
platform's user-data directory is used elsewhere). Each world stores its
metadata, generated terrain, placed objects, and one unified player/career
state file in the same folder. The selected profile is passed from the
Launcher; direct launches without a profile use profile 1.
New world folders use the validated world name, and names are unique within
each profile. Existing folders such as `world_0001` remain supported and are
not renamed automatically.

New worlds copy their versioned generation definition from `data/world3d.xml`
into their own `world.xml` with a fresh seed, so each new world gets its own
terrain. Existing worlds keep their saved seeds. Version 4 creates broad
plains, eroded valleys and seed-shaped mountain ranges, with an additional
deterministic layer of small hills and surface variation across both lowlands
and mountain slopes. Its 420 m base wavelength is layered with smaller
features, adding up to 36 m of peak-to-peak relief without replacing the
large-scale landforms. The continent, mountain, detail, biome and surface
detail wavelengths are stored with the seed and resolution. Temperature
varies by latitude and elevation; seeded moisture shapes nearby transitions
between cold, forest and plains ground cover. Steep slopes and high elevations
expose rock, with snow blending over cold high peaks. Seeded climate moisture
and regional forest cover guide trees and bushes: warm, moist mid-elevation
slopes grow the densest forest, while flatter ground and high peaks stay
sparser. Dry and cold biomes remain mostly open. Player temperature also uses
the regional climate and sampled terrain elevation, so higher ground is colder.

Existing version 1 and 2 definitions are upgraded when opened. Their seed
and resolution are preserved, and version 3's defaults are used for the
rebalanced landforms and biome scale; they keep the same generated shape until
the world is regenerated. Version 3 worlds also retain their terrain as-is.
After confirmation, **Regenerate world** clears saved terrain and objects,
chooses a new seed, and upgrades an older generation definition to version 4.
Player and career saves are kept. Stored terrain chunks otherwise take
precedence and are never replaced by generated terrain. Future algorithm
changes need a new version and an explicit migration policy. Unsupported or
invalid definitions produce an error instead of silently generating a
different world.

Terrain and climate are deterministic heightfields sampled in global metre
coordinates. The same seed and coordinates regenerate the same heights and
ground-cover weights, including shared chunk edges. Existing stored
`chunks/<x>_<z>/terrain.bin` and `objects.ron`
take precedence; corrupt chunks are skipped with a warning and are never
replaced with generated terrain. Missing chunks are generated in memory,
not written to disk. Conflicting saved edges are reconciled in memory only.
Generated, explored and modified state is not tracked yet.

Persistent-world country roads are also generated from the world's seed and
global coordinates, with shared spline anchors across road regions. Route
search favours gentler, less uneven terrain; chunk-local mesh ribbons follow
the rendered terrain and keep their dirt texture aligned across chunk seams.
Each new world receives its own `roads.xml` profile catalog, copied from
`data/roads3d.xml`; see [Game3D persistent-world roads](game3d_roads.md) for
the profile fields and current limitations.

AI traffic follows these same generated roads and uses left-hand lanes for
two-way traffic. In **F3 > Traffic**, enable or disable it and select a target
population of 1–15 vehicles. **F3 > Performance > AI Vehicle Render Distance**
sets how far traffic is kept visible (100–2,000 m). In LAN sessions the host
controls traffic and synchronizes its physics-driven vehicles; each client
applies its own render distance. See
[Game3D expandable-world traffic](game3d_traffic.md) for details.

`F3 > Performance > Chunk view distance` chooses a radius of 1–15 chunks in
each horizontal direction. Each chunk is 1 km wide, so the maximum setting
loads up to a 31 × 31 chunk area. Larger distances use substantially more
memory and take longer to generate and mesh. The player or occupied vehicle
is the streaming focus; generation and meshing of a new neighbourhood run in
the background, and old chunks and colliders are released when the result is
ready. Temporary collision walls protect the edges of loaded areas. The
camera's far plane follows the selected radius. The setting is saved in
`game3d_settings.xml`; `--world-radius=N` overrides it for that launch.

Trees in the expandable world use the `tree_new_full_lod1.glb` model and are
placed from the world seed, so they stay in the same locations when chunks
stream in and out. Forest coverage follows broad seeded regions, with possible
tree locations about 20 m apart. Moisture, terrain slope and elevation shape
the density: moist mid-elevation slopes grow the thickest forests, while flats
and high peaks stay sparser; plains retain much lower tree density.
`F3 > Performance > Tree view distance` controls the circular
distance around the player where tree and bush models are kept loaded
(50–2,000 m, 300 m by default). Instances beyond it are removed and
re-created when you return. Higher distances keep many more vegetation
models loaded and may affect performance. `Vary tree sizes (±5%)` adds
stable per-tree scale variation and is enabled by default. `Tree branch collisions`
is also enabled by default; it uses only the GLB's `Mesh_0` branch mesh,
leaving leaves non-colliding. `F3 > Performance > Enable Tree Billboards` is off
by default. When enabled, the `3D tree model range` slider controls how close
trees keep their full model (150 m by default, limited by the overall tree
view distance). Farther trees use a transparent image that always faces the
player until they reach the tree view distance; their 3D model and branch
collider are unloaded and restored when the player comes closer.
`Enable tree culling` hides tree scenes outside active 3D camera frustums; it
is enabled by default and can be toggled in F3 Performance settings. Off-screen
trees remain loaded so their collision behavior is unchanged.
The branch collider stays under the tree's static body, preserving the model's
position and scale. Bushes use the `bush_new_1.glb` model and the same
player-centred distance setting. Their seeded placement is much denser on
moist, sloping mid-elevation forest ground than on flats or high peaks, and
remains denser in forests than in plains. `F3 > Performance > Enable Bushes` is
on by default;
turning it off hides the bushes without removing their world placements. This
toggle is saved with the rest of the configuration.
Kangaroos are optional wildlife in the expandable world. Open
`L > Lighting > Wildlife` and turn on **Enable Kangaroos** to add a random
population in nearby loaded chunks. The **Max number of wildlife** setting
limits the population from 0 to 50 (8 by default); each enabled session
chooses a count up to that limit. Kangaroos appear within the tree view
distance, but pause their movement and limb animation beyond 300 m until you
approach. They bound with a push-off, tucked flight and landing rhythm, and
flee when the player or occupied vehicle gets within about 15 m. Wildlife is
off by default and is not saved between sessions.

The Terrain page also lets players regenerate the expandable world. After
confirmation, the game chooses a new seed, removes saved terrain and objects
for that world, and rebuilds the nearby terrain using the current generation
version. Player and career saves are kept. A success notification appears
once the replacement terrain is ready; world load failures and reset errors
are shown as notifications too.

The cubic `ChunkCoord3` address uses 1 km along X, Y and Z with floor
semantics, but current terrain storage and streaming are still horizontal
heightfields. Vertical chunks, caves, overhangs, full 3D independent
streaming, floating-origin rebasing, world limits, exploration tracking,
world-object rendering and persistent terrain editing remain future work.
The fixed local render origin avoids projecting Australia-scale coordinates
directly into Bevy, but precision will eventually degrade at long distances
from the starting region.

The old editable map remains available with
`cargo run -p mtt_game3d -- --map=default_hills`; its F2 editor, roads and
terrain editing are unchanged. F2 does not edit the expandable world yet.
Older saved chunk previews remain available using `--world-chunk=x,z` or
`--world-latlon=lat,lon`, with optional `--world-dir=PATH`. These previews
load existing chunks only and do not generate missing terrain.

Open `F3 > World` to save immediately or choose **Return to Launcher** to
close Game3D and return to the Launcher, which remains open behind it. Game
progress is automatically saved once per minute and when the game closes;
the same file stores player, inventory, vehicles, career, and other registered
game state alongside the world's terrain chunks and placed objects. Inventory,
storage-container contents, deployed tool positions and adjustments, and
grounded drone locations are restored when the world is loaded. The
Launcher picker lists worlds for the active profile and lets players create
more. Choose **Delete** beside a world and confirm to permanently remove its
folder and saved progress. Older standalone Game3D `.sav` files are left
untouched and are not imported into the new world system.
