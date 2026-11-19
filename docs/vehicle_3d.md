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
and damping, mass and tyre grip. Invalid values warn and fall back individually; a missing or
malformed file uses defaults. The prototype vehicle is session-only and is
not yet connected to saves or the 2D vehicle catalogue.

The chassis is an Avian dynamic rigid body. Four downward raycasts hit the
actual terrain and prop colliders; damped, travel-limited springs apply
forces at the wheel mounts, and grip-limited driving, braking and lateral
forces act at each contact. Gravity, collisions, and the resulting body
pitch, roll and torque are solved by Avian. The visible wheels steer, rotate
and move with suspension travel, but are not independent rigid bodies.
The unoccupied car applies a parking brake.

Terrain colliders follow the rendered density meshes, including caves and
terrain updates. Boundaries block the edge of a map and the exposed edges
of loaded world chunks. In world mode no car is spawned if there is no
loaded terrain at the spawn point. The walker still uses height-based ground
sampling, so exiting inside a cave is not yet supported reliably. Tyre
forces are simplified rather than a full tyre or drivetrain simulation.
See `docs/physics_3d.md` for the shared physics integration.
