# Game3D persistent-world roads

The expandable Game3D world builds roads from each world's saved terrain seed
and global coordinates. Road routes therefore stay in the same place as the
player streams chunks in and out. Each road region uses shared edge anchors;
the spline is sampled and its ribbon clipped into the individual terrain
chunks, so roads meet at chunk boundaries without storing duplicate local
copies of the same route.

The current `country` road class uses a smoothed path through a regional hub.
Its route search samples generated terrain, penalizes steep grades and rough
ground, and only relaxes its grade limit when no route can otherwise be
found. The rendered dirt ribbon follows the actual chunk surface, including
saved height data, and repeats `Dirt_05` along its length.

New worlds copy `data/roads3d.xml` to their own `roads.xml` once. Existing
world definitions are not overwritten: edit a world's copy to tune its road
classes. Invalid entries are skipped with a warning; if the `country` class
is missing or invalid, the built-in definition is used. The versioned XML is
the profile catalog, while route geometry is derived from that catalog and
the world seed instead of being duplicated in each chunk.

Each `<road_type>` has an `id`, `width`, `region_chunks`, `path_spacing`,
`maximum_grade`, `roughness_weight`, `texture_repeat`, and `texture`.
`region_chunks` controls the scale of its shared route regions; `path_spacing`
sets the terrain samples used to find routes. `maximum_grade` is the preferred
grade cap, with gradual relaxation only when a region otherwise has no route.
`texture` is an asset path relative to the game's asset root.
The catalog version also identifies the route-generation rules; changing
those rules needs explicit version handling so existing worlds do not silently
switch to a different road network.

Roads are visual surfaces only for now: they do not flatten terrain or add
separate vehicle collision. The existing authored-map road editor remains a
separate system and is unchanged.
