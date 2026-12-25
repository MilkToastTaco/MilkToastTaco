# Game3D Electrical System

The first electrical equipment can be bought from the **P** Shop and placed
from an active inventory slot. Electrical wires only carry solar output to
batteries; they do not power other devices yet.

## Car Battery

Buy a **Car Battery** for **$200**, move it into an active slot and choose
**Place Car Battery** from the **X** Radial Menu. Right-click to place it.
Every battery has its own identity, a capacity of **100 Ah**, and starts with
no charge. Look at a placed battery to see its current charge.

## Medium Solar Panel

Buy a **Medium Solar Panel** for **$350**, move it into an active slot and
choose **Place Medium Solar Panel**. Right-click to place it. A panel produces
up to **2 Ah per in-game daylight hour**; output fades with the sun at dawn
and dusk and is zero at night.

Use **Wire Cable** to connect the panel's positive terminal to the battery's
positive terminal, and its negative terminal to the battery's negative
terminal. Both matching-polarity cable paths are required before the battery
charges. Crossed polarity, a single connected terminal, or a panel without
sunlight produces no charge. Charging stops when the battery reaches 100 Ah.
Look at the panel to see its current output and whether it is charging a
connected battery.

Each placed battery and panel keeps a separate identity in world saves, along
with the battery's charge. An electrical item cannot be picked up while any
wire sections remain connected to it; remove those sections with the Wire
Remover first.

See the [Game3D Wire guide](game3d_wires.md) for wire placement and removal.
