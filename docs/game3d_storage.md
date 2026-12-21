# Game3D Storage Containers

Storage Containers are placeable inventories that let players keep items in
the world. Buy one in the **P** Shop for **$250**, move it to an active slot,
open the **X** Radial Menu and choose **Place Storage Container**. The normal
hologram follows the player's view; movement and mouse-look remain available
while placing. Press **Q** or **E** to rotate the hologram in 15-degree steps,
then right-click to place the container.
When its hologram is over uneven ground, the container automatically tilts to
match the nearby slope and lifts slightly to avoid clipping into higher ground.

When a player is within 3 m, the container appears in the **Nearby inventories**
panel of the **I** Inventory menu. Drag an item from general inventory or an
active slot onto the container to store it. Drag a stored item onto general
inventory or an active slot to take it back. Transfers move one item at a time
and check the player's carry limit and the container's capacity before changing
either inventory. Each container holds up to **150 kg**.

Use the nearby container's radial **Pick Up Storage Container** option to
retrieve an empty crate. Containers with any contents cannot be picked up; the
game displays a warning notification until they have been emptied.

Placed tools and Storage Containers keep their positions and rotations in
named saves. When a save is loaded, they are restored using the current item
catalogue; invalid saved entries are skipped with a warning. Storage Containers
also retain their contents.

The item definition in `data/items.xml` sets its model, price, placement
controls and storage capacity. The shop listing in `data/shop3d.xml` controls
its purchase price.
