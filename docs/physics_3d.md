# Experimental 3D physics

The 3D game uses Avian 0.7 with Bevy 0.19 and a 120 Hz fixed physics
schedule. Avian owns dynamic body transforms, gravity, contact resolution
and spatial queries. The on-foot player remains kinematic; this change does
not add physics to the 2D game.

Map and persistent-world terrain colliders are generated from the same
Surface Nets meshes used for rendering. When an editor job or terrain
regeneration replaces a mesh, the collider is rebuilt after the asset change;
empty chunks have no collider. Physics pauses while the World Editor is open
and resumes when it closes. Background mesh jobs may finish after closing,
so their colliders update as each new mesh becomes available.

Map marker cubes have static box colliders. Invisible walls bound maps and
the exposed edges of loaded persistent chunks, while shared edges stay
open. A missing or malformed mesh is reported and does not create a
success-shaped fallback collider.

The starter vehicle is the first dynamic body: four suspension rays query
these colliders, then apply springs and tyre forces to the chassis. The
wheel graphics are not separate physical bodies, and wheel contact is an
approximation rather than a full tyre/drivetrain model. See
`vehicle_3d.md` for controls, tuning and current limitations.
