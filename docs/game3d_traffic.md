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
New vehicles spawn at least 45 metres from other traffic, with later arrivals
preferentially filling open space farther from the existing group. Each vehicle
also has a seeded cruising speed between 10 and 16 metres per second, helping
traffic spread out as it travels. F-150s and police variants with a `body_color`
material receive a varied paint colour, and LAN players see the same colour;
other vehicle materials are unchanged.
Traffic now eases its throttle to hold a steadier speed on straights and looks
ahead to gently reduce speed for bends instead of braking sharply at a fixed
speed threshold.
The steering path is a separate Catmull-Rom spline through the road-derived
lane points, sampled roughly every 3 metres. Traffic uses a distance-based
pure-pursuit target 15 metres ahead (9 metres while recovering), rather than
steering toward a point several road samples away; this helps it stay in its
lane through corners.
Traffic is not saved with the world.

In LAN multiplayer, the host creates and simulates traffic, then shares vehicle
states and removals with joined players. Each client applies its own render
distance to those replicas. The host controls whether traffic is enabled and
how many vehicles are active; client-side visibility remains local.

Traffic is limited to generated expandable-world roads. It does not navigate
the separate authored-map road editor, and an unavailable or unsafe road
spawn point can leave the population below its requested target until a clear
point is available.
