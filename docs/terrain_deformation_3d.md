# Experimental 3D terrain deformation

On regular maps, loaded vehicle wheels compact soft ground as they travel.
Wheel load and distance affect rut depth; excess drive force produces wheel
slip, which digs into the ground even when the vehicle is barely moving.
Soft ground has reduced grip, while roads and rock retain normal grip and
are not deformed. This is a simplified wheel model, not a full soil or tyre
simulation.

Deformation is session-only. It is not written when saving a map in the
World Editor, and terrain regeneration discards it. Editor changes and undo
remain separate from the temporary deformation. Persistent-world chunks
retain their existing behaviour and do not yet deform.

`data/terrain_deformation3d.xml` controls soft-ground grip, rut and slip
digging rates, the slip threshold, brush radii, maximum depth and batching
interval. Invalid values warn and use defaults. Wheel spin inertia and decay
are configured in `data/vehicles3d/starter.xml`.

Wheel contacts are sampled at the fixed physics rate. Small nearby changes
are accumulated and applied in arrival order in bounded batches to the map
height grid. Brush radii are widened when needed to reach at least one grid
vertex; very coarse heightmaps therefore produce wider, less detailed ruts.
The default minimum batch interval is 0.1 seconds; mesh and
collision rebuilds can make the actual interval longer under load.
Only affected terrain chunks are remeshed, and new batches wait for terrain
mesh and collision updates to catch up. Collision uses the last completed
collider during rebuilding, so it can briefly lag behind the visible surface.
Track page meshes are also rebuilt on bounded background tasks and do not
cast shadows onto the ground.
