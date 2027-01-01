# Game3D Inventory

Press `I` to open or close the Game3D Inventory menu when you're not typing in
a text field; while searching, `I` is entered as text instead. Press `Esc` or
use the window's close button to close it. The menu has two side-by-side
panels: your inventory on the left and nearby inventories on the right.
Opening the menu releases the mouse and pauses walking.

Aim at a placed object within 3 m and hold **Right Mouse Button** to hold it.
Keep holding the button while looking around to move it; use the scroll wheel
to adjust its distance, and release the button to drop it. Dropped items fall
and collide with the world before locking in place again. A hard collision can
knock an object free from your hold. Connected electrical items and filled
Storage Containers must be disconnected or emptied before they can be held.
See the [Game3D World Interaction guide](game3d_world_interaction.md) for
details and authoring options.

The player can carry up to 50 kg; weights come from `data/items.xml`. Items in
general storage and all five active slots count toward that limit. Search by
item name or type in the left panel. Items are colour-coded by their catalogue
category, including green food, orange tools and red weapons. Press the **X**
beside the search box to clear the filter. Drag items from general storage
onto an active slot, or drag an active item to general storage or another
compatible active slot. Each drag moves one item; a slot won't replace a
different item type. **Drop 1** still discards one item.

The right panel provides simulated item pickups from the catalogue, a
temporary nearby stash, and any placed Storage Containers within 3 m. Drag an
item from the catalogue or stash onto general storage to pick it up, or drop
it directly onto an active slot. Stash transfers still obey the 50 kg carry
limit. Drag an item from general storage or an active slot onto a Storage
Container to store it; drag it back to retrieve it. Each container holds up to
150 kg, and its weight meter updates as items move. Valid drop areas highlight
while dragging.

The inventory window can be resized, and long item lists scroll inside each
panel instead of forcing the window to fill the screen.

Your inventory, active slots, nearby stash and placed objects are included in
the world's saves. Loading restores their positions and rotations, storage
container contents, liquid mixtures, and adjustments such as the Total
Station's angle. A drone returns to its saved ground position. Older saves
without placed-object records return those tools to general inventory. Open Configuration with
`F3`, choose **Save Games**, and save or load a game. Placed tools appear in
inventory as **Currently Placed** and cannot be moved, dropped or used until
picked up.

On foot, press `X` to open the centered, semi-transparent circular Radial
Menu. Its top half has five selectable active-item segments; the lower half
shows segments for the selected item's options. A nearby placed Total Station,
Survey Prism Pole or Surveyor Peg adds its pickup option, even when the
selected active slot is empty. The placed tool's owner can choose
**Adjust Total Station** to tilt with **Up/Down** and rotate with
**Left/Right**; scroll for faster rotation or hold **Shift** while scrolling
for faster tilt. The on-screen
gauges show the angle and full rotation. For a nearby pole, its owner can
choose **Adjust Prism Pole**. A nearby Total Station also offers **Activate
Total Station**, which opens its controller. Select a pole in range to switch
on the visible laser and read its measurements; use the controller sliders or
arrow keys to aim. **Up/Down** changes pole height by 1 cm, **Left/Right**
rotates by 0.25 degrees, the mouse wheel changes height by 5 cm, and
**Shift+wheel** rotates by 5 degrees. Both adjustment modes pause walking;
press `Enter` or `Esc` to finish. `Esc` closes the radial menu.

Buy Surveyor Pegs for **$10 each**, move a stack to an active slot and choose
**Place Surveyor Pegs** from the radial menu. Walk with **WASD** and look
around while the hologram is active; right-click to place each peg. Keep
placing from the stack or press `Enter`/`Esc` to finish.

Buy a Walkie Talkie from the **P** Shop for **$130**, move it into an active
slot, then choose **Turn On Walkie Talkie** from the radial menu. Tune a radio
band and channel and press `Enter` in the chat field to transmit a message.

Buy the **GPS Map Device** from the **P** Shop for **$160**, move it into an
active slot and choose **Equip Map Device**. Its circular topographic minimap
appears in the lower-right corner and follows the terrain around you. With the
device selected, choose **Adjust Settings** to change its size or, in
multiplayer, show or hide other players on your map. Use **Unequip Map Device**
to hide it.

Buy a Storage Container for **$250**, move it into an active slot and select
**Place Storage Container** from the radial menu. Walk and look around while
placing; right-click to set it down. When you are within 3 m, its inventory
appears in **Nearby inventories**. A container must be empty before you can
pick it up from the radial menu.

Buy Wire Cable for **$30 each**, move it into an active slot and choose
**Place Wire** from the radial menu. Left-click to mark points along the
terrain, walk and look around between points, then press **Enter** or **Esc**
to finish. Right-click a Car Battery or Solar Panel terminal to connect a
cable end; each connection uses one cable. The Wire Remover costs **$15**; equip it from its
radial option, aim at a wire section and right-click to remove just that
section. See the [Game3D Wire guide](game3d_wires.md) for colours and save
details.

Buy the **Car Battery** from the **P** Shop for **$200**, move it into an
active slot and choose **Place Car Battery**. Right-click to place it. Look
at a placed battery to see its charge; new batteries start empty with a
capacity of 100 Ah. While placing wire, right-click either battery terminal to
attach the cable end. The **Medium Solar Panel** costs **$350** and produces
up to 2 Ah per in-game daylight hour. Connect its positive and negative
terminals to the matching battery terminals to charge it; output fades at
dawn/dusk and stops at night. Look at the panel to see its output and charging
status. Both device identities, their terminal connections and battery charge
are saved with the world. See the
[Game3D Electrical guide](game3d_electrical.md) for details.

The 200-litre **Oil Barrel** is another placeable item. Look at it to see the
fill level and mixture percentages. Its liquid contents affect its physical
mass and are saved with the world; a non-empty barrel must be emptied before
returning it to inventory from the Radial Menu. Player-facing filling and
pouring controls are not available yet. See the
[Game3D Liquids guide](game3d_liquids.md) for the liquid definitions and API.

Each successful Shop checkout also adds a light **Paper Receipt** to your
inventory. It can be moved to an active slot or stored in a nearby container.
Choose **View Receipt** from the **X** Radial Menu to read its purchase date
and time, item names and IDs, quantities, prices, total and unique asset IDs.
See the [Game3D Ownership guide](game3d_ownership.md) for how receipts relate
to registered ownership.

Items define their radial options in `data/items.xml`:

```xml
<radial_options>
    <option id="drink" label="Drink"/>
</radial_options>
```

Choosing an option emits an `ItemRadialActionSelected` message with the item,
slot, option ID and optional target entity for a gameplay system to handle.
The map generator and elevation palette are documented in the
[Game3D Topographic Map guide](game3d_topographic_map.md).
