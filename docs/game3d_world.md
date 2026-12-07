# Game3D expandable world

The default 3D game starts in a procedural world. Its versioned definition
is copied from `data/world3d.xml` into the user's
`MilkToastTaco/maps/default/world.xml` when first created. On Windows this is
under `%APPDATA%`. The saved seed, resolution, amplitude and wavelength are
used on later launches; changing the shipped defaults does not change an
existing world. Unsupported or invalid definitions produce an error instead
of silently generating a different world. Version 1's generation algorithm
must remain stable; future algorithm changes need a new version and migration
policy.

Terrain is a deterministic heightfield sampled in global metre coordinates.
The same seed and coordinates regenerate the same heights, including shared
chunk edges. Existing stored `chunks/<x>_<z>/terrain.bin` and `objects.ron`
take precedence; corrupt chunks are skipped with a warning and are never
replaced with generated terrain. Missing chunks are generated in memory,
not written to disk. Conflicting saved edges are reconciled in memory only.
Generated, explored and modified state is not tracked yet.

`F3 > Terrain > World render distance` chooses a radius of 1–4 chunks in
each horizontal direction. Each chunk is 1 km wide. The player or occupied
vehicle is the streaming focus; generation and meshing of a new neighbourhood
run in the background, and old chunks and colliders are released when the
result is ready. Temporary collision walls protect the edges of loaded areas.
The camera's far plane follows the selected radius. The setting is saved in
`game3d_settings.xml`; `--world-radius=N` overrides it for that launch.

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

Named player saves for the expandable world are kept separately from the
old map's saves. They store player and career state, not the world definition
or terrain changes. There is no migration of old map saves to the new world.
