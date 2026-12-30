# Game3D World Interaction

Game3D's world interaction system lets players hold and move physical world
objects without adding object-specific input code. Placed items with a world
model opt in by default. Other world entities can participate by adding
`HoldableObject` with a collision radius, mass and impact force limit.

## Player controls

- Aim at a holdable object within 3 m and hold **Right Mouse Button** to pick
  it up.
- Keep holding **Right Mouse Button** to move the object with the camera aim.
- Scroll the mouse wheel to adjust its distance, from 0.5 m to 3 m.
- Hold **Ctrl** and move the mouse to rotate the held object instead of looking
  around.
- Held objects follow the aim using collision-swept movement, so they stop
  before terrain and other solid objects.
- Release **Right Mouse Button** to drop it. It falls and collides with the
  world, then returns to a static body after it settles.
- A collision whose measured contact force exceeds the item's configured
  limit releases it immediately.

Right-click captures the mouse when the game is not over a menu, so looking
around while holding an object works without a separate capture click.
Interactions are unavailable while driving, piloting the drone, editing,
placing items, or using the wire tool.

Filled Storage Containers and electrical items with connected cables cannot
be held; empty the container or disconnect its cables first. This preserves
the existing storage and electrical connection rules.
Items can opt out with `<holdable>false</holdable>`; the Total Station, prism
pole and surveyor pegs remain available through their existing placement and
nearby tool menus rather than right-click holding.

## Item authoring

An item with a `<placement_model>` is holdable unless it explicitly opts out:

```xml
<placement_model>3D/misc/example.glb</placement_model>
<holdable>true</holdable>
<hold_mass_kg>2.5</hold_mass_kg>
<hold_break_force_n>2000</hold_break_force_n>
```

The physics system builds convex collision pieces from each mesh in the loaded
model, preserving the model's proportions and major concave features while
remaining suitable for dynamic bodies. Set `<holdable>false</holdable>` for an
item that should remain fixed. `<hold_mass_kg>` tunes physical mass without
changing inventory weight; it defaults to that weight. The break-force default
is 2,000 N and accepts values from 1 N through 10,000 N. Held objects reject
rotations that would push their model colliders into the ground or other solid
objects.

For a model whose mesh hierarchy needs a simpler proxy, author a
`<hold_collider_box size_x="..." size_y="..." size_z="..." offset_x="..."
offset_y="..." offset_z="..."/>`. Sizes are full dimensions in metres and
offsets are relative to the model root; omitted offsets default to zero. This
replaces the mesh-derived colliders for that item. The car battery uses a box
proxy around its body for stable ground contact independent of its separately
scaled terminal meshes.

`HoldableObject::from_model(mass_kg, break_force_n)` opts another model-backed
entity into mesh-derived collisions. `HoldableObject::new(radius_m, mass_kg,
break_force_n)` remains available for entities without a model and uses a
spherical proxy. Either kind needs a `Transform`; the plugin creates its
initial static body. If a model's collider is still loading, wait briefly and
try picking it up again. Pickup lifts an object clear of nearby geometry if its
collider starts embedded, then switches it to a kinematic body so swept
movement controls its position without a spring pushing it through the ground.
Held objects have extra angular damping to steady them in the air; damping
returns to its normal level when released.

## Physics and saves

Holdable objects start as static Avian rigid bodies, so resting props do not
need dynamic simulation. Picking one up switches it to a kinematic body and
collision-swept movement follows the aim point. Dropping switches it back to
dynamic physics; it stays dynamic until contact and low motion persist long
enough for the system to lock it again.

World saves keep each placed object's transform. A save made while holding an
object restores it as a static, unheld object at that position.
