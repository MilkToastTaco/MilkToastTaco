# Game3D lighting and weather

Press **L** in the expandable Game3D world to open the Lighting menu. The
menu's **Weather** section controls distance fog on the follow camera.

Fog is enabled by default, with a starting strength of 50%. The strength
slider ranges from 0% to 100%; setting it to 0% removes the visible fog while
leaving the feature enabled. Turning **Enable Fog** off removes the effect.
Both settings are saved with the Game3D configuration.

Fog builds gradually from evening through the night, reaches its strongest
point around 06:00, then fades through the morning until it is gone by 10:00.
The game's day/night clock drives this cycle, so changing the clock in the
Lighting menu updates the fog as well. Fog colour follows the ambient light,
keeping the haze dark at night rather than washing out the scene.

In a LAN multiplayer world, the host's day/night clock and fog settings are
shared with every client. Clients see lighting and fog changes as the host
makes them, but the time and weather controls are read-only for joined players.

The **Wildlife** section controls kangaroos in expandable worlds. They are
disabled by default. When enabled, a random number of kangaroos up to the
configured maximum (0–50, 8 by default) appear in nearby loaded chunks and
stay within the tree view distance. They move and animate within 300 m of the
player, pausing farther away to reduce background work. Their limbs move as
they walk, and each hop has a push-off, tucked flight and landing phase. They
flee when the player or occupied vehicle approaches within about 15 m. The
population is created for the current session and is not saved.
