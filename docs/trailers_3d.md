# Game3D trailers

Game3D trailers use a separate XML catalog and simulation path from powered
vehicles. The built-in small tandem trailer is listed in **V > Trailers**.
Spawn it near the player, then drive the Ford F-150 so its
`trailer_attach_point` and the trailer's `attach_point` are within 0.4 metres.
Press **G** while driving to connect or disconnect the nearest trailer.

An attached trailer uses a physics hitch at the authored points, so it can
articulate as the truck turns instead of being repositioned every physics tick.
The Avian XPBD joint solver must remain enabled for this hitch to constrain the
two bodies. It transmits forces in both forward and reverse.
Its four wheels use raycast suspension and lateral tyre grip, with no steering
or engine force; the named tire/rim pairs follow suspension travel and spin.
Unattached trailers settle onto the terrain as independent physics bodies.
Trailer position, motion, and coupling are saved with the world. In LAN play,
the host simulates the trailer and sends its suspension and wheel motion to
clients, and checks that a requesting player is driving the vehicle before
accepting a coupling change.

## Adding a trailer

Add a `<trailer>` entry to `data/trailers3d/trailers.xml`. Required attributes
are `id`, `name`, `asset`, and `hitch_node`. `wheel_nodes` and `rim_nodes`
must each name the four positions `front_left`, `front_right`, `rear_left`,
and `rear_right`. Optional collider dimensions, mass, and wheel radius use
metres and kilograms. A `<suspension>` section can set `rest_length_m`,
`travel_m`, `spring_frequency_hz`, and `damping_ratio`; `<handling>` can set
`lateral_grip`. Defaults are used when optional values are missing or invalid.
The asset's hitch and wheel names must match the XML.

The towing truck currently uses the `trailer_attach_point` node in its GLB.
The coupling threshold is 0.4 metres.
