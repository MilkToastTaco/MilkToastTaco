# Game3D temperature

Game3D samples a `PlayerTemperature` component for each player. It exposes
ambient temperature in Celsius and terrain elevation in metres, so future
gameplay systems can read the same local conditions without duplicating
climate or altitude calculations. When the player is in a vehicle, readings
follow the vehicle's position.

In the expandable world, regional warmth comes from the generated world's
climate at sea level. The current model maps its normalized warmth to a
sea-level range of -20°C to 30°C, then applies a 6.5°C decrease per kilometre
of terrain elevation. This keeps regional climate and altitude effects
separate. Authored maps use a 21°C sea-level baseline and the same altitude
cooling. If terrain cannot be sampled, the player's current vertical position
is used as a fallback altitude.

The existing Temp. player stat represents thermal condition, not ambient
temperature. It starts at 50, with lower values indicating cold and higher
values indicating heat. It gradually approaches the local environment, and
its saved value is retained with the other player stats. Temperature does not
currently change health or movement.

`F3 > HUD > Show altitude reading` displays the terrain elevation above the
player stat bars. It is disabled by default and is saved with the other
Game3D configuration settings.
