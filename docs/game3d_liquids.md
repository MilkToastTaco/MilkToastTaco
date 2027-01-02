# Game3D Liquids

Game3D liquids are defined in `data/liquids.xml` and can be stored as mixtures
in any placed item with a `<liquid_capacity_liters>` value in
`data/items.xml`. The shared API supports adding and removing individual
liquids, reporting total volume and mixture percentages, and calculating the
container's total mass from each liquid's density.

Liquid definitions use a stable lowercase ID, a display name, density in
kilograms per litre, flammability and explosivity values from 0 to 1, an
optional extreme-heat threshold in Celsius, and a drinkable flag. These
properties are data for current mass calculations and future fire, explosion,
and player-needs systems; those future interactions are not implemented yet.
Malformed definitions are warned about and skipped.

```xml
<liquids>
    <liquid id="water">
        <name>Water</name>
        <density_kg_per_liter>1.0</density_kg_per_liter>
        <flammability>0</flammability>
        <explosivity>0</explosivity>
        <drinkable>true</drinkable>
    </liquid>
</liquids>
```

Add `<liquid_capacity_liters>` to a placed item to give it a container
component. Its empty mass comes from `<hold_mass_kg>`; each filled litre adds
the configured liquid density to the placed object's holdable and physics
mass. The liquid API rejects unknown liquid IDs, non-positive or non-finite
volumes, and additions that would exceed capacity. Contents are stored as
litres per liquid ID, so percentages describe each liquid's share of the
mixture's total volume.
Future systems can read `LiquidCatalog::get`/`iter` and use
`LiquidContainer::new`, `add_liquid`, `remove_liquid`, `contents`,
`total_liters`, `fill_percent` and `total_mass_kg` without depending on the
barrel item.

The **Oil Barrel** is the first example: it holds 200 litres, uses the barrel
model, and can be bought from the **P** Shop for **$150**. Aim at a placed
barrel to see its total fill level and the percentages of each liquid. The
barrel currently has no player-facing filling or pouring interaction; systems
can use the `LiquidContainer` component API to change contents. Non-empty
barrels cannot be returned to inventory through the Radial Menu, which
preserves their contents; physical holding and moving the placed barrel still
works.

Placed liquid contents are included in Game3D world saves. Save data stores
litres by liquid ID, while item definitions remain the source of container
capacity and liquid definitions remain the source of density and properties.

## Vehicle fuel tanks

Game3D vehicles can use the same liquid containers for their fuel tanks. Add
`<fuel capacity_l="87" />` inside a vehicle's `vehicledata.xml` to give it an
87-litre tank. Its model must also contain a `fuel_filler` visual and a
`fuel_filler_point` marker. Aim at the filler to see the tank's volume and
mixture; its contents are saved with the vehicle and sent to multiplayer
clients. New tanks start empty.

The Ford F-150 has an 87-litre petrol tank. Its `<fuel>` element declares both
capacity and fuel type, so a vehicle can only use a bowser that dispenses its
declared fuel. The placeable Fuel Bowser is configured in `data/items.xml` with
a fuel type, flow rate, and price per litre; it currently dispenses petrol at
50 litres per minute for $2.00 per litre.
Generated roadside Pickup Depots also include a diesel bowser, configured with
the same rate and price. It only fuels vehicles whose declared fuel type is
diesel.

Release the nozzle near the vehicle's filler point to attach it. Fuel flows
while the nozzle is attached, stopping at tank capacity or as soon as the
nozzle is picked up. Releasing it away from the filler returns it to the
bowser and creates an invoice for only the amount delivered. Choose a personal
bank account and press **Pay** to complete the purchase. The optional receipt
checkbox adds a Paper Receipt to inventory and records the fuel purchase in
the receipt viewer. Active refuelling and unpaid invoices are saved with the
world. Fuel consumption and effects on driving are not implemented yet.
