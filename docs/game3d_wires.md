# Game3D Wires

The Game3D Wire system lets you lay visible connections over the terrain and
attach their ends to the named terminals on placed Car Batteries and Solar
Panels. Wires carry power only between a correctly wired Car Battery and
Medium Solar Panel; other devices aren't powered yet. See the
[Game3D Electrical guide](game3d_electrical.md) for the charging rules.

## Buying and placing wire

Buy **Wire Cable** from the **P** Shop for **$30 per cable**, move the cable
stack into an active inventory slot, and choose **Place Wire** from the **X**
Radial Menu. The terrain marker follows where the camera is aiming.

Left-click to set the first point, then walk and look around to place more.
Right-click a battery or solar-panel terminal to attach the route's start or
finish there. Right-clicking a terminal before adding a point starts the route
at that terminal; right-clicking one after adding points attaches the endpoint
and finishes the route. Each connection between two points uses one cable
from the active stack. Press **Enter** or **Esc** to finish and keep the path;
a path needs at least two points. While placing, press **1** for red, **2**
for black or **3** for green. The selected colour applies to the next
connection.

Points close to existing wire points snap to them, so a new path can branch
from an existing connection. The preview and finished wire follow the current
terrain surface. Wires and their points remain visible after leaving wire mode.

## Removing a section

Buy a **Wire Remover** from the **P** Shop for **$15**, move it into an active
slot, and choose **Equip Wire Remover** from the **X** Radial Menu. Aim at a
wire section; it highlights when targeted. Right-click to remove only that
section. The remaining connections and points stay in place. Choose
**Unequip Wire Remover** from its radial option when finished.

## Saving

Wire points, section endpoints, colours and electrical-terminal connections
are included in Game3D named saves. Each placed Car Battery and Solar Panel
keeps its own terminal identity, and batteries save their current charge.
Loading a save restores the network and each device. An electrical item with
connected cables cannot be picked up until those cable sections are removed.
