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

## Item authoring

An item with a `<placement_model>` is holdable unless it explicitly opts out:

```xml
<placement_model>3D/misc/example.glb</placement_model>
<holdable>true</holdable>
<hold_radius_m>0.3</hold_radius_m>
<hold_break_force_n>500</hold_break_force_n>
```

The physics proxy is a sphere resting on the item's placement origin. The
radius defaults to 0.25 m and must be between 0.03 m and 2 m. The break-force
default is 500 N and accepts values from 1 N through 10,000 N. Set
`<holdable>false</holdable>` for an item that should remain fixed.

`HoldableObject::new(radius_m, mass_kg, break_force_n)` exposes the same
interaction behavior for entities not created by item placement. Such an
entity needs a `Transform`; the plugin creates its initial static collider.

## Physics and saves

Holdable objects start as static Avian rigid bodies, so resting props do not
need dynamic simulation. Picking one up switches it to a dynamic body and a
spring force follows the aim point while collisions remain active. Dropped
objects stay dynamic until contact and low motion persist long enough for the
system to lock them again.

World saves keep each placed object's transform. A save made while holding an
object restores it as a static, unheld object at that position.
