# Experimental 3D vehicle

New worlds start without vehicles. Press **V** to open the Vehicles menu and
spawn the Kei Truck, Ford F-150, 1995 Chevrolet pickup, or excavator when you
want one. The Kei Truck appears in the starter area, catalog vehicles spawn
beside the player, and the excavator spawns nearby. You can spawn multiple
catalog vehicles; each one is saved with its position and motion and records
the stable player ID of its owner. Saved Kei Truck state is still restored
when loading a save. Vehicles saved while driven now return about a metre
above their saved position, giving physics room to settle them safely.
Walk close and press **E** to enter; the walker is hidden and the camera eases
behind the car. **W/S** accelerate and
brake/reverse, **A/D** steer, and the arrow keys also work. Hold **Space** or
press **A** on a controller to use the handbrake. It brakes harder and locks
the rear wheels, so it can bring the car to a stop faster but may make it
slide. Stop before pressing **E** to exit. When you leave, the car's physics
pauses: it stays put and no longer presses or digs into soft ground. Enter
again to reactivate its physics.
On a controller, use the left stick to drive and the right stick to look around.
Moving the right stick switches to the free follow camera; press **C** or the
controller's **North** button to return to the fixed view.
An exit needs enough clear space beside the vehicle.
While driving, press **R** to lift the car upright and stop its motion. The
vehicle HUD replaces the player needs bars and shows your speed in large
text, plus the fuel amount, tank capacity and percentage. Engine temperature
is shown as unavailable until it is simulated. If **Show altitude reading** is
enabled in **F3**, altitude remains visible while driving. The old driving
key reminders are no longer shown. Press **Esc** first if the mouse is captured.
The Ford F-150 starts with a full tank and uses fuel as it travels. Below 2%
fuel it gradually loses power, and with an empty tank it cannot accelerate.
Refuel it at a compatible Fuel Bowser.
The low-poly Kei Truck, Ford F-150, and single-cab 1995 Chevrolet pickup use
separate models. Both catalog pickups expose their tires and rims as named
parts; those pairs steer, spin, and follow the suspension together without
becoming separate rigid bodies. Each model's wheelbase, track, tyre radius,
and authored wheel height are tuned to its geometry. The Chevrolet seats three
and uses the F-150's handling and suspension tuning.
The previous first/third-person walking camera mode is retained.
Press **C** while driving to switch between the fixed follow camera and a
free follow camera. Click to capture the mouse and look around the car;
the free view stays where you leave it when stopped and slowly returns
behind the car while travelling forwards or backwards. Press **C** again
to return to the fixed follow view.

In a LAN multiplayer world, catalog wheeled vehicles such as the Ford F-150
and Chevrolet pickup are shared with everyone. The host can add them from the
Vehicles menu; joined players can enter an unoccupied car with **E** or the
gamepad **West** button. The host simulates driving and vehicle-to-vehicle
collisions, so players see the same parked cars, movement and impacts.

Expandable worlds can also have AI traffic on generated roads. The Ford F-150,
1995 Chevrolet pickup, and Ford F-150 police variant use dynamic vehicle
physics and can be pushed by collisions; the host synchronizes their movement
and removal in LAN sessions. Traffic population and local render distance are
configured in **F3 > Traffic** and **F3 > Performance**. See
[Game3D expandable-world traffic](game3d_traffic.md).

**F2** is the only World Editor shortcut. Exit the car before opening it;
**E** is reserved for entering and exiting vehicles.

`data/vehicles3d/starter.xml` continues to tune the legacy Kei Truck and
excavator physics defaults. The F-150 and Chevrolet are configured by their
packages under `data/vehicles3d/`; each definition maps its model, named
wheel/rim nodes, wheel geometry, handling, suspension, chassis collision box,
and mass. Their simulation mass is explicitly set to retain their driving
feel; rated curb mass remains separate vehicle metadata. Invalid optional
values warn and use defaults. The `wheeled` runtime supports both pickups and
can be extended by adding another catalog package. The world-save entries
preserve multiple instances and player ownership. This does not connect the
new runtime to the separate 2D vehicle catalogue. LAN replication is for
catalog wheeled vehicles; the legacy Kei Truck and excavator remain on their
existing, unsynchronized paths.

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
