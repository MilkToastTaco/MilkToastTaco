# Game3D Shop and Tool Placement

Press **P** to open the Game3D Shop. Products are listed by the categories in
`data/shop3d.xml`, with prices in game dollars. The shop sells the Surveyor's
Total Station for **$1,200**, the Survey Prism Pole for **$130**, Surveyor Pegs
for **$10 each**, Walkie Talkies for **$130**, and Storage Containers for
**$250**, Wire Cable for **$30 each**, Wire Removers for **$15**, the GPS
Map Device for **$160**, the Car Battery for **$200**, and the Medium Solar
Panel for **$350**, the 200-litre Oil Barrel for **$150**, and the Fuel Bowser
for **$1,000**. Choose **Add to Cart** on each product to build your order. The cart
shows each item's quantity and price; choose **Remove one** to remove a single
unit. Select a personal bank account and choose **Buy Cart** to purchase
everything together.
Debit purchases use the balance loaded onto that card; credit purchases add to
the account's debt. Debit cards can be funded from wallet cash in the **B**
Finances menu. Checkout checks the combined cart against the player's
carry-weight limit before charging the selected account and adding the items
to general inventory. Each completed checkout registers every purchased unit
separately and adds one Paper Receipt to general inventory. Move the receipt
into an active slot and use **View Receipt** in the **X** Radial Menu to see
the in-game time, purchaser, item IDs, quantities, prices and registered asset
IDs. Your cart stays available if you close and reopen the shop.

The receipt is a document for reference; gameplay reads legal ownership from
the separate registry, not from the receipt or the current inventory contents.
The first ownership integration covers purchasable inventory items only. See
the [Game3D Ownership guide](game3d_ownership.md).

## Shop data

The shop catalog keeps product categories and prices separate from the item
catalog:

```xml
<shop>
    <category id="tools" label="Tools">
        <product id="surveyors_total_station"
                 type="item"
                 item_id="9003"
                 price="1200"/>
        <product id="survey_prism_pole"
                 type="item"
                 item_id="9004"
                 price="130"/>
        <product id="surveyor_peg"
                 type="item"
                 item_id="9005"
                 price="10"/>
    </category>
</shop>
```

An item product references an item in `data/items.xml`. That item definition
supplies its inventory name, weight, radial actions and controls, plus an
optional `placement_model` path relative to the shared `assets/` directory.
Placeable items can also define `placement_adjustable_node` and
`placement_max_tilt_degrees` together to identify a named model node and its
allowed tilt limit; `placement_rotating_node` identifies its rotating frame.
Items with `placement_height_default_meters`, minimum, maximum, step, and an
action label can adjust their placed model's vertical scale from its base;
the base remains at the placement point. `placement_allow_movement` keeps
walking enabled during placement, while `placement_repeat` keeps the preview
active as long as the selected slot still contains the item. Set
`placement_autolevel` to `true` for objects that should tilt to the local
terrain surface; the preview samples nearby ground and lifts the object enough
to avoid clipping at its support points. It defaults to `false`, which keeps
precision tools such as the Total Station and Survey Prism Pole upright.
The shop loader skips malformed products while retaining valid entries.
Product types are open identifiers; item purchases are supported now, while
other product types are reserved for future shop additions.

Wire Cable and the Wire Remover are described in the
[Game3D Wire guide](game3d_wires.md).
The Car Battery and Medium Solar Panel are described in the
[Game3D Electrical guide](game3d_electrical.md).
The Oil Barrel's liquid mixtures, density-based mass and XML definitions are
described in the [Game3D Liquids guide](game3d_liquids.md).

## Using the Fuel Bowser

Buy the **Fuel Bowser** from **P** Shop for **$1,000**, move it into an active
slot, and choose **Place Fuel Bowser** from the **X** Radial Menu. Aim the
preview and right-click to place it. While nearby, use the radial menu to pick
up the bowser and return it to your inventory.

Right-click or hold the controller's left trigger on the fuel nozzle to lift
it from its holder. The hose follows the nozzle as it moves. Release the
button or trigger near a vehicle's fuel filler to attach the nozzle; otherwise
it returns to its holder. Pick up the attached nozzle to disconnect it. Look
at the filler to see the tank's contents. Fuel transfer is not available yet.

## Using the Total Station

1. Buy it from **P** Shop.
2. Open **I** Inventory and drag it into an active slot.
3. Open **X** Radial Menu, select the Total Station slot, then choose
   **Place Total Station**. Its controls are shown below the radial menu.
4. In first person, aim the translucent preview at the ground and
   right-click to leave the static model there. Press **Esc** to cancel;
   cancelling restores the previous camera mode.
5. To retrieve it, walk within three metres, open **X** Radial Menu and choose
   **Pick Up Surveyor's Total Station**. It returns to general inventory.
6. While nearby, choose **Adjust Total Station**. Use **Up/Down** to tilt the
   optical housing in 0.25-degree steps and **Left/Right** to rotate the
   alidade frame in 0.25-degree steps through a full 360 degrees. The head
   follows the frame without losing its tilt. The on-screen gauges show both
   settings. Scroll to rotate in 5-degree steps, or hold **Shift** while
   scrolling to tilt in 1-degree steps; use the arrows for precision. Press
   **Enter** or **Esc** to finish. Walking stays disabled while adjusting.
7. Walk within three metres and choose **Activate Total Station** from the
   **X** Radial Menu. Select a Survey Prism Pole within 500 metres and press
   **Activate Laser**. The red beam shows where the instrument is pointing;
   use the controller's rotation and tilt sliders or the arrow keys to aim.
   When the beam comes within one metre of the prism, the instrument fine-aims
   onto it. The controller reports slope and horizontal distance, elevation,
   azimuth and vertical angle.

While deployed, the tool appears in **I** Inventory as **Currently Placed**;
it cannot be moved, dropped or used until picked up. The placed model itself
is restored with its position, rotation and adjustment when its world is
loaded. Older saves without placement records return the tool to general
inventory.

## Using the Survey Prism Pole

1. Buy the **Survey Prism Pole** from **P** Shop for **$130**.
2. Move it into an active slot, open **X** Radial Menu, select its slot and
   choose **Place Prism Pole**.
3. Aim the first-person hologram at the ground and right-click to place it.
   Press **Esc** to cancel.
4. While within three metres, open **X** Radial Menu and choose
   **Adjust Prism Pole**. **Up/Down** changes its height between 1 and 3 metres
   in 1 cm steps; the mouse wheel changes it in 5 cm steps. **Left/Right**
   rotates the pole in 0.25-degree steps; hold **Shift** and use the wheel to
   rotate by 5 degrees per notch. Rotation covers the full 360 degrees.
   **Enter** or **Esc** finishes. The base stays anchored while the pole
   scales upward.
5. From the same nearby radial menu, choose **Pick Up Survey Prism Pole** to
   return it to general inventory.

The pole's prism target is tracked by the Total Station controller. Its placed
position and height are restored with the world; older saves without placement
records return the pole to inventory.

## Using the Oil Barrel

Buy the **Oil Barrel** from **P** Shop for **$150**, move it into an active
slot, and choose **Place Oil Barrel** from the **X** Radial Menu. Aim its
preview and right-click to place it. Look at the barrel to see its fill level
and liquid mixture. The barrel currently has no player-facing way to add or
remove liquids; non-empty barrels cannot be returned to inventory until they
are emptied by a system using the liquid API.

## Using Surveyor Pegs

Buy pegs from **P** Shop for **$10 each**, then move a stack into an active
slot. Choose **Place Surveyor Pegs** from the **X** Radial Menu. The hologram
follows your view while **WASD** lets you walk and the mouse lets you look
around. Right-click to place each peg; placement continues until the active
stack runs out or you press **Enter**/**Esc**. A placed peg can be picked up
again from its nearby radial menu.

## Using the Walkie Talkie

Buy a Walkie Talkie for **$130**, move it into an active slot, and choose
**Turn On Walkie Talkie** from the **X** Radial Menu. Tune its band and channel,
then type a message and press **Enter** or choose **Send** to transmit it over
the radio network. Recent messages fade after the duration set in **F3** >
**Notifications**. Closing the window leaves the radio powered; use **Turn Off
Walkie Talkie** in the window to power it down. See the [Game3D Radio guide](game3d_radio.md)
for details.
