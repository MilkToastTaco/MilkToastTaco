# Game3D Shop and Tool Placement

Press **P** to open the Game3D Shop. Products are listed by the categories in
`data/shop3d.xml`, with prices in game dollars. The shop currently sells one
item: the Surveyor's Total Station for **$1,200**. Choose one of your open
personal bank accounts at checkout, then confirm the purchase. Debit purchases
use the balance loaded onto that card; credit purchases add to the account's
debt. Debit cards can be funded from wallet cash in the **B** Finances menu.
Purchases also check the player's carry-weight limit before adding the item to
general inventory.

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
    </category>
</shop>
```

An item product references an item in `data/items.xml`. That item definition
supplies its inventory name, weight, radial actions and controls, plus an
optional `placement_model` path relative to the shared `assets/` directory.
The shop loader skips malformed products while retaining valid entries.
Product types are open identifiers; item purchases are supported now, while
other product types are reserved for future shop additions.

## Using the Total Station

1. Buy it from **P** Shop.
2. Open **I** Inventory and drag it into an active slot.
3. Open **X** Radial Menu, select the Total Station slot, then choose
   **Place Total Station**. Its controls are shown below the radial menu.
4. In first person, aim the translucent preview at the ground and
   right-click to leave the static model there. Press **Esc** to cancel;
   cancelling restores the previous camera mode.

The placement flow is groundwork only: the placed model has no surveying
behavior, and placed models are not saved between sessions yet.
