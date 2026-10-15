# This is the experimental 3D renderer (`mtt_game3d`, Bevy 3D).

- Launched from the Launcher (`launcher/`) — the "Play (Experimental 3D)"
  button spawns `target/{debug,release}/mtt_game3d(.exe)` with no args
  (it takes none yet; shows a friendly status if the binary isn't built).
- Or run directly: `cargo run -p mtt_game3d`
- Current state is a lighting proof-of-concept, not a game yet: one warm
  spinning cube (`src/lib.rs`: `setup_scene` + `spin_cube`) hovering over
  rolling heightmap hills, lit by a shadow-casting directional sun plus a
  cool ambient fill (`GlobalAmbientLight`). The cube's shadow on real
  landscape is the proof the 3D lighting pipeline is live.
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
    with smooth gradient normals (the "smooth" in smooth voxels),
    sand/grass/rock/snow height paint with slope darkening, and planar UVs.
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
  normals, and paint agree across borders with no stitching pass (pinned by
  the `neighbour_chunks_share_seamless_edges` test).
- Controls: `WASD`/arrows walk (screen-relative under the follow cam),
  `Shift` sprints, `Esc` quits (matches the 2D game), `T` grows a fresh
  landscape. Window is titled "Milk Toast Taco — Experimental 3D".
- Player (`src/player.rs` — its own module, not inline in the demo): a blue
  capsule walker with kinematic arcade movement. Terrain "collision" is
  ground-clamping — feet sample the exact same `HeightSource` the mesher
  drew, so you always stand on the visible hills (even ones regrown under
  you with `T`). World-edge clamping keeps you on the land, facing eases
  toward travel, and a smoothed fixed-offset camera trails behind. All the
  math (wish dir, stepping, bounds, turning with wrap, camera damping) is
  pure + tested.
- Like `mtt_game`, the binary keeps its console visible during early
  bring-up so Bevy/wgpu errors stay readable.
- Next steps (not built yet): real world content, player control, and
  sharing saves/profiles with the 2D game.
