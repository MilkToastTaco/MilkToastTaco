# Game3D expandable-world traffic

AI traffic runs in expandable worlds that have generated country roads. The
traffic manager samples the same seed-derived road splines used to render the
roads, then follows their shared region hubs and edge anchors as routes cross
between regions. Opposing directions use separate lanes on the left side of
the road, matching Australian road rules.

Open **F3 > Traffic** to turn traffic on or off and choose a population from
1–15 vehicles. Traffic is enabled by default with a target population of five.
**F3 > Performance > AI Vehicle Render Distance** sets the local visibility
range from 100–2,000 metres (600 metres by default). Traffic outside that range
is removed by the host or hidden on a joined client, as appropriate.

Traffic can use the Ford F-150, 1995 Chevrolet pickup, and Ford F-150 police
variant. Vehicles use the normal wheeled vehicle physics and collision bodies;
impacts can push them away from their routes. The route follower steers back
toward its lane when a vehicle is displaced, then continues along the road.
Traffic is not saved with the world.

In LAN multiplayer, the host creates and simulates traffic, then shares vehicle
states and removals with joined players. Each client applies its own render
distance to those replicas. The host controls whether traffic is enabled and
how many vehicles are active; client-side visibility remains local.

Traffic is limited to generated expandable-world roads. It does not navigate
the separate authored-map road editor, and an unavailable or unsafe road
spawn point can leave the population below its requested target until a clear
point is available.
