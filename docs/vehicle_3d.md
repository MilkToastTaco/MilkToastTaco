# Experimental 3D vehicle

New worlds start without vehicles. Press **V** to open the Vehicles menu and
spawn the Kei Truck, Ford F-150, or excavator when you want one. The Kei Truck
appears in the starter area, the F-150 spawns beside the player, and the
excavator spawns nearby. You can spawn multiple F-150s; each one is saved with
its position and motion and records the stable player ID of its owner. Saved
Kei Truck state is still restored when loading a save.
Walk close and press **E** to enter; the walker is hidden and the camera eases
behind the car. **W/S** accelerate and
brake/reverse, **A/D** steer, and the arrow keys also work. Stop before
pressing **E** to exit. When you leave, the car's physics pauses: it stays
put and no longer presses or digs into soft ground. Enter again to reactivate
its physics.
On a controller, use the left stick to drive and the right stick to look around.
Moving the right stick switches to the free follow camera; press **C** or the
controller's **North** button to return to the fixed view.
An exit needs enough clear space beside the vehicle.
While driving, press **R** to lift the car upright and stop its motion. The
vehicle HUD shows your horizontal speed in km/h. Press **Esc** first if the
mouse is captured.
The low-poly Kei Truck and Ford F-150 use separate models. The updated F-150
keeps the same size and wheelbase while exposing its doors, hood, tailgate,
body panels, tires, and rims as separate named parts for future interactions.
Its tire and rim pairs steer, spin, and follow the suspension together without
becoming separate rigid bodies. The F-150 keeps the proportions and wheel
placement authored in its model; its wheelbase, track, and tyre radius are
matched to that geometry, with the suspension moving around the model's wheel
height. Its body is also aligned to the midpoint between the model's axles so
the tyres sit beneath their arches. The pickup can now reach about 150 km/h,
with gentler acceleration, firmer suspension, and calmer cornering to help keep
it planted at speed.
The previous first/third-person walking camera mode is retained.
Press **C** while driving to switch between the fixed follow camera and a
free follow camera. Click to capture the mouse and look around the car;
the free view stays where you leave it when stopped and slowly returns
behind the car while travelling forwards or backwards. Press **C** again
to return to the fixed follow view.

**F2** is the only World Editor shortcut. Exit the car before opening it;
**E** is reserved for entering and exiting vehicles.

`data/vehicles3d/starter.xml` continues to tune the legacy Kei Truck and
excavator physics defaults. The F-150 is configured by
`data/vehicles3d/ford_f150/vehicledata.xml`: its model and named wheel/rim
nodes, wheel geometry, handling, suspension, chassis collision box, and mass
are data-driven. Its simulation mass is explicitly set there to retain the
existing F-150 driving feel; the rated curb mass remains separate vehicle
metadata. Invalid optional values warn and use defaults. The current
`wheeled` runtime supports the F-150; other catalog definitions remain
unspawnable until a matching runtime handler exists. The new F-150 world-save
entry preserves multiple instances and player ownership. This does not yet
connect the new runtime to the separate 2D vehicle catalogue or synchronize
vehicles over LAN. The Kei Truck and excavator remain on their existing paths.

Steering moves gradually toward the direction held. Releasing the controls
leaves the wheels where they are when stopped; moving forward or backward
returns them toward centre faster as speed increases. `steering_rate` and
`steering_center_rate` set the maximum turn and return rates in degrees per
second; `steering_center_speed` sets the speed in metres per second at which
the return reaches its maximum rate. Speeds at or below 0.1 m/s do not
self-centre, avoiding drift from stationary physics jitter. For a catalog
vehicle, the `<handling>` section configures its acceleration, braking, speed
limits, steering, and grip, while `<suspension>` configures rest height,
travel, spring frequency, and damping.

Driving leaves dirt-textured tyre tracks on soft natural terrain. Repeated
passes darken them; roads and rocky ground do not collect tracks. The marks
follow the rendered surface and disappear when the game closes. They also
work on loaded world chunks.
`data/tire_tracks3d.xml` controls the texture, width, accumulation,
maximum opacity and darkening. Missing or invalid settings warn and use
defaults. Marks are reprojected after terrain edits where the original
contacted surface remains nearby; storage is bounded for long sessions.
Track projection uses a cached terrain spatial index so wheel contacts and
mesh updates only examine nearby triangles. The index is rebuilt when terrain
meshes change. Index and track-page rebuilds run in the background; the last
available index remains in use until its replacement is ready.
Wheelspin also kicks up short-lived dust and soil puffs on soft ground; the
effect responds to wheel slip and load, skips rocky ground, and works on loaded
world chunks. The **Enable dirt particles** switch is in **F3 → Terrain** and
is saved with the other Game3D settings. The puffs are session-only and share
one capped, batched render mesh. `data/dirt_particles3d.xml` tunes their slip
threshold, emission, lifetime, size and maximum count; invalid values fall
back to defaults.

On regular maps the wheels also deform soft ground: their load and travel
create ruts, while wheelspin digs deeper. Soft ground has less grip; roads
and rock do not deform. These changes are session-only and are not saved
with maps. Persistent-world chunks do not yet deform. See
`docs/terrain_deformation_3d.md` for tuning and limitations.

The chassis is an Avian rigid body. Four downward raycasts hit the
actual terrain and prop colliders; damped, travel-limited springs apply
forces at the wheel mounts, and grip-limited driving, braking and lateral
forces act at each contact. Gravity, collisions, and the resulting body
pitch, roll and torque are solved by Avian. The visible wheels steer, rotate
and move with suspension travel, but are not independent rigid bodies.
Only the occupied car runs dynamic physics. Unoccupied cars are fixed in place
and do not deform terrain. At startup the car is placed at suspension rest
height above the highest sampled terrain under its footprint. Righting it
uses nearby collision
surfaces and preserves its horizontal heading; space is still required above
and around the vehicle.

Terrain colliders follow the rendered heightfield meshes and terrain updates.
Boundaries block the edge of a map and the exposed edges
of loaded world chunks. In world mode no car is spawned if there is no
loaded terrain at the spawn point. The walker still uses height-based ground
sampling, so exiting inside a cave is not yet supported reliably. Tyre
forces are simplified rather than a full tyre or drivetrain simulation.
See `docs/physics_3d.md` for the shared physics integration.
