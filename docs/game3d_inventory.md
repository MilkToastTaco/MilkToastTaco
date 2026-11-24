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

Inventory contents and active slots are session-only because Game3D does not
yet have profile saves.
