# Experimental 3D vehicle

The starter car appears near the player in both map and persistent-world
mode. Walk close and press **E** to enter; the walker is hidden and the
camera eases behind the car. **W/S** accelerate and brake/reverse, **A/D**
steer, and the arrow keys also work. Stop before pressing **E** to exit.
The previous first/third-person walking camera mode is retained.

**E** still opens the World Editor away from a car; **F2** opens it even
when standing close to one. Exit the car before opening the editor.

`data/vehicles3d/starter.xml` controls wheelbase, track, wheel radius,
acceleration, braking, speed limits, steering lock, suspension frequency
and damping. Invalid values warn and fall back individually; a missing or
malformed file uses defaults. The prototype vehicle is session-only and is
not yet connected to saves or the 2D vehicle catalogue.

Four wheel locations sample the current terrain surface, animate the wheels
and set body pitch and roll. Four damped, travel-limited springs support
the chassis in small substeps, with gravity when the wheels lose contact.
This is a kinematic approximation, not a rigid-body or raycast vehicle: it
has no tyre-force simulation, collisions with props, or suspension torque
simulation. Map mode samples the highest
density surface, so it cannot drive inside caves or under overhangs.
Persistent-world mode uses the currently loaded height grids, as the walker
does; it does not follow volumetric cave surfaces. The car stops at map
edges and missing world chunks.
