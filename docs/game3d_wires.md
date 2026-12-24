# Game3D Wires

The Game3D Wire system lets you lay visible connections over the terrain and
attach their ends to the named terminals on placed Car Batteries. Wires do not
carry power yet; battery charge is a saved readout for now.

## Buying and placing wire

Buy **Wire Cable** from the **P** Shop for **$30 per cable**, move the cable
stack into an active inventory slot, and choose **Place Wire** from the **X**
Radial Menu. The terrain marker follows where the camera is aiming.

Left-click to set the first point, then walk and look around to place more.
Right-click a battery terminal to attach the route's start or finish there.
Right-clicking a terminal before adding a point starts the route at that
terminal; right-clicking one after adding points attaches the endpoint and
finishes the route. Each connection between two points uses one cable from the
active stack. Press **Enter** or **Esc** to finish and keep the path; a path
needs at least two points. While placing, press **1** for red, **2** for black
or **3** for green. The selected colour applies to the next connection.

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

Wire points, section endpoints, colours and battery-terminal connections are
included in Game3D named saves. Each placed Car Battery also saves its unique
identity, 100 Ah capacity and current charge. Loading a save restores both the
network and each battery's charge. A battery with connected cables cannot be
picked up until those cable sections are removed.
