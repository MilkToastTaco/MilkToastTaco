# Game3D Inventory

Press `I` to open the Game3D Inventory menu, or `Esc` to close it. The menu has
two side-by-side panels: your inventory on the left and nearby inventories on
the right. Opening the menu releases the mouse and pauses walking.

The player can carry up to 50 kg; weights come from `data/items.xml`. Items in
general storage and all five active slots count toward that limit. Search by
item name or type in the left panel. Items are colour-coded by their catalogue
category, including green food, orange tools and red weapons. Choose an active
slot, then use **Activate 1** to move an item from general storage into it.
**To inventory** moves one item back. **Drop 1** discards one item.

The right panel currently provides simulated item pickups from the catalogue,
plus a temporary nearby stash. Drag an item from the catalogue or stash onto
your inventory to pick it up; stash transfers still obey the 50 kg carry
limit. Drag an item from general storage or an active slot onto the nearby
panel to put it in the stash. The **Pick up 1** and **Take 1** buttons are
available as alternatives. Real world pickups and storage props are not
connected yet.

Your inventory, active slots and nearby stash are included in Game3D named
saves. Older saves that contain only player inventory still load. Open
Configuration with `F3`, choose **Save Games**, and save or load a game.

On foot, press `X` to open the centered, semi-transparent circular Radial
Menu. Its top half has five selectable active-item segments; the lower half
shows segments for the selected item's options. `Esc` closes the menu. Items
can add options in `data/items.xml`:

```xml
<radial_options>
    <option id="drink" label="Drink"/>
</radial_options>
```

Choosing an option emits an `ItemRadialActionSelected` message with the item,
slot and option ID for a gameplay system to handle. No items currently define
radial options, so their option area is empty.
