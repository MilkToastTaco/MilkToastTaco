# Game3D Ownership Registry

The Game3D ownership registry is the authority for legal ownership of assets.
Its first integration is deliberately limited to items bought through the
Game3D Shop; vehicles, property and other asset classes are not registered yet.

Each purchased physical unit receives its own stable registry ID, even when
several identical items are bought together. Records retain a generic asset
type and type-specific ID, the registered owner's stable ID, extensible state,
and original purchaser, date/time, shop product and unit price. Physical
possession is a separate optional ID. Changing possession does not change the
registered owner, so future stolen or abandoned states need not rewrite title.
Each asset also has an extensible ownership state, initially **Owned**. The
registry recognizes **Stolen**, **Abandoned** and **Disputed** as well; changing
**Stolen** marks an item out of its legal owner's possession; **Abandoned**
records relinquishment; and **Disputed** marks a contested claim. State changes
do not silently rewrite the registered owner or physical possessor. Asset and
receipt IDs use UUIDs so separately created registries do not reuse the same
IDs. The registry exposes lookups for the registered owner and state, a
registered-owner check, and explicit setters for status and possession.

One Paper Receipt is added to the player's inventory for each successful shop
checkout. It records the player name and ID, in-game date and time, each
product's name and internal ID, quantity, unit and line prices, the total, and
the registry IDs for every purchased unit. Move it to an active slot and use
**View Receipt** in the **X** Radial Menu to inspect saved receipts. Paper
Receipts use ordinary inventory weight, active-slot, drop and nearby-storage
rules.

Receipts are documents, not proof used by gameplay to establish ownership.
They point to registry entries; the registry remains authoritative if a
receipt is misplaced or changed. Items outside Shop purchases are not
automatically treated as registered assets.

The ownership save provider stores asset records, purchase documents and ID
sequences in named Game3D saves. Loading replaces the registry snapshot rather
than registering units again, and malformed or duplicate records are skipped
with a warning.
