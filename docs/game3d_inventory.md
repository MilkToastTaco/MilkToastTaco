# Game3D Inventory

Press `I` to open the Game3D Inventory menu, or `Esc` to close it. The player
can carry up to 50 kg; weights come from `data/items.xml`. Opening the menu
releases the mouse and pauses walking. Items in general storage and all five
active slots count toward the carry limit.

The inventory starts empty. Use the catalogue's **Pick up 1** buttons to
simulate acquiring items until world pickups are implemented. Choose an active
slot, then use **Activate 1** to move an item from general storage into it.
**To inventory** moves one item back. Items can be dropped one at a time.
An active slot can stack matching items, but cannot hold a different item
until emptied.

Inventory contents and active slots are included in Game3D named saves. Open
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
