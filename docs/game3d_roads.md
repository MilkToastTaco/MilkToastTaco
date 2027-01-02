# Game3D persistent-world roads

The expandable Game3D world builds roads from each world's saved terrain seed
and global coordinates. Road routes therefore stay in the same place as the
player streams chunks in and out. Each road region uses shared edge anchors;
the spline is sampled and its ribbon clipped into the individual terrain
chunks, so roads meet at chunk boundaries without storing duplicate local
copies of the same route.

The `country` and `paved_country` classes share one connected road layout.
Each stable world region selects one class by its configured weight, so paved
and unpaved routes meet at the same regional anchors; existing worlds receive
the new paved class without losing their saved country-road settings. The
country class uses a dirt texture, while paved country roads use
`asphalt_generic_1.jpg` and are five percent wider.

Routes use a smoothed path through a regional hub. Route search samples
generated terrain, penalizes steep grades and rough ground, and only relaxes
its grade limit when no route can otherwise be found. Road meshes are split
along the rendered terrain triangles, including saved height data, so their
surface closely follows the ground instead of bridging across terrain facets.
A one-millimetre render clearance avoids most depth fighting without a visible
gap.

New worlds copy `data/roads3d.xml` to their own `roads.xml` once. Existing
world definitions are not overwritten: edit a world's copy to tune its road
classes. Invalid entries are skipped with a warning; if the `country` class
is missing or invalid, the built-in definition is used. The versioned XML is
the profile catalog, while route geometry is derived from that catalog and
the world seed instead of being duplicated in each chunk.

Each `<road_type>` has an `id`, `width`, `region_chunks`, `path_spacing`,
`maximum_grade`, `roughness_weight`, `region_weight`, `texture_repeat`, and
`texture`. `shoulder_width` adds that many metres on each side of the road;
`shoulder_blend_width` fades the outside edge into the terrain; and
`shoulder_texture` and `shoulder_texture_repeat` set its texture and world
scale. These shoulder settings are optional in older world profiles and
default to a 1.25 m shoulder, a 0.35 m fade, a 3 m texture repeat, and Dirt 01
texture.
Set `shoulder_width` to `0` to disable shoulders. `region_weight` controls how
often a class is selected for each region; the built-in 3:1 weights produce
about one paved region in four.
Connected classes must use the same `region_chunks` and `path_spacing` so
their shared anchors line up. `region_chunks` controls the scale of route
regions; `path_spacing` sets the terrain samples used to find routes.
`maximum_grade` is the preferred grade cap, with gradual relaxation only when
a region otherwise has no route. `texture` is an asset path relative to the
game's asset root; `shoulder_texture` uses the same asset-root-relative paths.
The catalog version also identifies the route-generation rules; changing
those rules needs explicit version handling so existing worlds do not silently
switch to a different road network.

Expandable-world AI traffic follows the same sampled splines, so lane routes
share the rendered roads' stable regional hubs and edge connections. Traffic
uses two-way left-hand lanes and is available only on generated country roads;
see [Game3D expandable-world traffic](game3d_traffic.md) for its controls and
multiplayer behavior.

Road meshes fill the outside of tight bends so sharp turns do not leave gaps
between adjacent ribbon sections. Procedural trees and bushes avoid the road
deck, shoulders, and a small surrounding clearance, including near road-region
boundaries.

Roads are visual surfaces only for now: they do not change tire grip, flatten
terrain, or add separate vehicle collision. The existing authored-map road
editor remains a separate system and is unchanged.
