# Police

The Police menu lets you adjust each couch player's wanted level and spawn
police officers. Open it with **Ctrl+P** or the **Police** button in the HUD.
Wanted levels range from 0 to 10. Officers pursue the highest-wanted player,
steer around solid world props, and stop at pistol range to fire. Set a
player's wanted level to 0 to stop attracting officers; **Remove all**
despawns the current officers. Officers collide with each other instead of
overlapping.

Police bullets damage the targeted player's health. Reaching zero health
uses the normal downed and respawn flow.

Officers have three times a player's maximum health. Player bullets can hit
officers; their health bar shows remaining health, and a defeated officer is
removed.

Police are currently spawned and controlled from this menu; wanted levels
are session-only and are not yet persisted in profile saves.
