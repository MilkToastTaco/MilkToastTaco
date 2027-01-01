# Game3D Police

The Game3D police system lives in its own module and reads the player's wanted
level from the saved **F3 > Police** configuration. Wanted level ranges from
0 to 10; each level adds one officer. Officers remain in the world after an
arrest and patrol while the wanted level is clear.

## Officer behaviour

- **Patrol:** officers wander near their spawn point with their pistol holstered.
- **Search:** with a wanted level active, officers move around the last known
  player position and scan the area. Their view is a 120-degree forward cone
  with a 30-metre range; terrain and physics colliders block sight.
- **Pursuit:** when an officer can see the player, they chase and draw their
  pistol. The pistol is visual only in this first implementation.
- **Arrest:** an officer within 1.8 metres clears the wanted level and shows an
  arrest notification. Officers then resume patrol.

Officers use the animated police character model: they idle while standing,
walk while patrolling or searching, and run during pursuit. The GLB's `Action`,
`walk`, and `run` clips drive those gaits. The pistol remains a separate visual
model and is shown during pursuit. Officer movement follows the active terrain
height source. Runtime police positions and behaviour are not saved; the
configured wanted level is saved with Game3D settings.
