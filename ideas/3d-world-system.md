# the 3D world system for MTT

(For `game3d/`)



A World editor! Kind of like BeamNG drives one.

This should be designed for creating Milk Toast Tacos map (Which will eventually be most of Australia, at 1:1 scale. But we work on just 1 chunk at a time)

Each chunk is 1kmx1km.
Each chunk is a self contained unit
Each chunk holds everything about its patch of ground: terrain, trees, roads, buildings, all together. The world is just “the set of chunks that exist”. If a chunk doesn’t exist yet, that part of Australia is simply unbuilt (ocean, fog, an invisible edge, whatever).

Example:
```
world/
  chunks/
    412_-873/
      terrain.bin     (height grid for this chunk)
      objects.ron     (trees, buildings, roads, etc.)
    413_-873/
      ...
```

Chunks are addressed by integer grid coordinates tied to real-world position. Chunk (412, -873) always means the same real place, so the map stays 1:1 as it grows, and chunks made months apart will still line up.





We'll need a 'chunk claim tool' too.
So you can specify a chunk (or a selection of chunks maybe?) based on a real area in australia, and then it will somhow fetch it.
Most likely from Geoscience Australias DEM data (DEM-s?)

And it will download its data for that 1x1 chunk specified (Should be only a few KB at most?)

and create an empty objects.ron, that will save any objects added via the World Editor.
Oh and when you add a chunk, it will appear in the world editor, and you'll be able to see its terrain.

also neighbouring chunks must agree on their shared edge, or we'll get cracks and little cliffs at the borders probbably...