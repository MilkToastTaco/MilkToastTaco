# Experimental 3D roads

Open the World Editor with **F2** and choose **Roads**. Left-click the
terrain to place points; two or more points form a smooth road. Select an
existing road to add more points, or choose **Finish road / start another**
to draw a separate one. **Ctrl+Z** undoes a point or deletion. Use the
editor's save controls to keep the roads with the map.

Roads currently use the temporary `Tile_05-512x512.png` texture and a
six-metre width. Their textured surfaces are projected onto the rendered
terrain triangles and refresh after sculpting; roads do not change the
terrain, create colliders, or level slopes. Projection affects upward-facing
surfaces below the spline, so overlapping terrain layers such as caves can
also receive the texture. Editing remains unavailable in persistent-world
mode, as with the other World Editor tools.

Road projection rebuilds in the background. Terrain changes away from roads
do not trigger a rebuild, and a newer road edit supersedes any older
in-progress result.

Maps may reference `<roads file="roads.xml" />` in `map.xml`. The separate
road file stores a `width` and ordered `point` elements with `x` and `z`
coordinates for each road. Heights come from the terrain, not the saved
points. Older maps without roads still load normally; invalid road entries
are skipped with warnings.
