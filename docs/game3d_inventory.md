# Game3D Inventory

Press `I` to open or close the Game3D Inventory menu when you're not typing in
a text field; while searching, `I` is entered as text instead. Press `Esc` or
use the window's close button to close it. The menu has two side-by-side
panels: your inventory on the left and nearby inventories on the right.
Opening the menu releases the mouse and pauses walking.

The player can carry up to 50 kg; weights come from `data/items.xml`. Items in
general storage and all five active slots count toward that limit. Search by
item name or type in the left panel. Items are colour-coded by their catalogue
category, including green food, orange tools and red weapons. Press the **X**
beside the search box to clear the filter. Drag items from general storage
onto an active slot, or drag an active item to general storage or another
compatible active slot. Each drag moves one item; a slot won't replace a
different item type. **Drop 1** still discards one item.

The right panel currently provides simulated item pickups from the catalogue,
plus a temporary nearby stash. Drag an item from the catalogue or stash onto
general storage to pick it up, or drop it directly onto an active slot. Stash
transfers still obey the 50 kg carry limit. Drag an item from general storage
or an active slot onto the stash to put it down. Valid drop areas highlight
while dragging. All inventory transfers use drag and drop; ordinary real-world
pickups and storage props are not connected yet.

The inventory window can be resized, and long item lists scroll inside each
panel instead of forcing the window to fill the screen.

Your inventory, active slots and nearby stash are included in Game3D named
saves. Older saves that contain only player inventory still load. Open
Configuration with `F3`, choose **Save Games**, and save or load a game.
Placed tools appear in inventory as **Currently Placed** and cannot be moved,
dropped or used until picked up. Placed models are not saved yet, so loading a
save returns those tools to general inventory.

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

Items define their radial options in `data/items.xml`:

```xml
<radial_options>
    <option id="drink" label="Drink"/>
</radial_options>
```

Choosing an option emits an `ItemRadialActionSelected` message with the item,
slot, option ID and optional target entity for a gameplay system to handle.
