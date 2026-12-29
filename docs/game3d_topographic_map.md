# Game3D Topographic Map

The GPS Map Device displays a circular, north-up map of the terrain around the
player. It samples the same active terrain used by the world: generated world
chunks in expandable worlds, or the selected authored map otherwise. Elevation
is shown with a green-to-rock palette, shaded relief and contour lines. Missing
terrain samples remain transparent instead of being drawn as false land.
Elevation colours and contour spacing use the terrain's full height scale, so
a hill keeps the same map colour as you move across it. The player marker is an
arrow showing the direction the player is facing. In multiplayer, other players
inside the mapped area appear as coloured arrows that show their facing too.

## Using the device

Buy the GPS Map Device from the **P** Shop for **$160**, move it into one of the
five active slots and choose **Equip Map Device** from the **X** Radial Menu.
The map covers a 500-metre-wide circle centred on the player and refreshes as
the player moves or the terrain is edited.

With the device selected, choose **Adjust Settings** to change the map size or
toggle **Show other players on Map?**. That saved, local setting only controls
whether your map displays other players during multiplayer. Choose **Unequip
Map Device** to hide the minimap.

## Terrain map API

`maps::topographic::TopographicMap` is independent of the minimap UI. Create a
map by supplying its world-space X/Z centre, radius, raster resolution and a
height-sampling closure. Its samples are north-up, retain missing terrain as
`None`, and expose their valid elevation range. `rgba_pixels()` turns those
samples into a circular, transparent raster with elevation colours, hill
shading and contour lines. Other map displays can use the same generator and
colour output without depending on the GPS device.
