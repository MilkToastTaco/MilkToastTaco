# Game3D Pickup Depots

Pickup depots are generated in the expandable Game3D world from its saved
terrain seed and road definitions. Candidate sites are chosen along the same
seeded road splines used to render roads, with a short setback from the road
edge. The full building footprint is sampled before placement; steep ground
and large height changes are rejected, while the raised foundation can sink
slightly into gently uneven terrain.

Depots stream in around the player and keep their assigned number when they
stream out and back in during the same session. Numbers are not yet saved
between launches. Each depot uses the `mtt_pickup_depot1.glb` model, including
a diesel bowser with the same detachable nozzle and hose interaction as the
placeable petrol bowser. It dispenses diesel at 50 litres per minute for $2.00
per litre and only fuels compatible diesel tanks. The `pickup_spawn_area` node
is tagged for future delivery and cargo placement but does not spawn anything
yet.

Static collision is generated as a convex hull from the model's `foundation`
mesh only. The terminal and sign meshes are excluded.

On foot, aim at the small `depot_terminal` node from within reach and press
**F** or controller **X**. The **Depot Terminal** menu displays the depot
number and can be closed with **Escape**. The menu is a placeholder; accepting
orders is not implemented.

Authored maps do not generate pickup depots. In multiplayer, each client
currently generates the depot sites locally from its loaded world's seed; the
depot registry and terminal menu are not network-replicated. Diesel-bowser
nozzle interactions use stable site identities and host-authoritative fuel
transfers.
