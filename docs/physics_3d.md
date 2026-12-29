# Experimental 3D physics

The 3D game uses Avian 0.7 with Bevy 0.19 and a 120 Hz fixed physics
schedule. Avian owns dynamic body transforms, gravity, contact resolution
and spatial queries. The on-foot player is a kinematic capsule: swept
movement stops at props, vehicles, and boundary walls and slides along
them, while the capsule also participates in vehicle contacts. It is
disabled while driving and restored only at an unobstructed exit. Terrain
walking uses height sampling. This
does not add physics to the 2D game.

Map and persistent-world terrain colliders are generated from the same
heightfield meshes used for rendering. When an editor job or terrain
regeneration replaces a mesh, collider construction runs on up to two
background tasks. Updates for the same chunk are coalesced, and an older
result cannot replace a newer mesh. Empty or removed meshes lose their
colliders. Physics pauses while the World Editor is open and remains paused
after closing until pending terrain meshes and colliders have caught up.
Collider builds are deferred during a brush stroke to leave more time for
interactive editing. Terrain meshes retain their existing triangle geometry
without running a duplicate-vertex welding pass for every collider rebuild.

Outside the editor, physics continues against the last completed collider
while an updated one is built; collision therefore trails the visible terrain
briefly. Runtime vehicle deformation batches further changes until mesh
and collider updates have caught up.

Map object placements are retained but are not rendered or collidable yet.
Invisible walls bound maps and
the exposed edges of loaded persistent chunks, while shared edges stay
open. A missing or malformed mesh is reported and does not create a
success-shaped fallback collider.

Placed item models can opt into Game3D's world interaction system. Convex
collider pieces are generated from their loaded model meshes, so each prop's
collision follows its own shape while remaining compatible with dynamic
bodies. Props are static until held or falling, then return to static once
they settle. See `game3d_world_interaction.md` for controls and item authoring.

The occupied starter vehicle is the first dynamic body: four suspension rays
query these colliders, then apply springs and tyre forces to the chassis.
Unoccupied vehicles are static and their wheel simulation is paused, so they
cannot drift or deform terrain. Entering makes the selected vehicle dynamic
again. The wheel graphics are not separate physical bodies, and wheel contact
is an approximation rather than a full tyre/drivetrain model. See
`vehicle_3d.md` for controls, tuning and current limitations.
