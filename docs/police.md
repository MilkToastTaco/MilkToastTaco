# Police

The Police menu lets you adjust each couch player's wanted level and spawn
police officers. Open it with **Ctrl+P** or the **Police** button in the HUD.
Wanted levels range from 0 to 10. Officers pursue the highest-wanted player,
steer around solid world props, and stop at pistol range to fire. Set a
player's wanted level to 0 to stop attracting officers; **Remove all**
despawns the current officers. Officers collide with each other instead of
overlapping.

The Police menu can spawn standard, shield, or SWAT officers. Shield officers
fire at half the standard rate and take 70% less bullet damage. SWAT officers
have three times the health of a standard officer and carry semi-automatic
rifles.

Enable automatic dispatch in **Configuration → Police**. Dispatch grows with
the highest active wanted level: low levels send standard officers, medium
levels add shields, and high levels call in SWAT. New officers arrive over
time, and the existing 32-officer cap still applies.

Police bullets damage the targeted player's health. Reaching zero health
uses the normal downed and respawn flow.

Standard and shield officers have three times a player's maximum health.
Player bullets can hit officers; their health bar shows remaining health,
and a defeated officer is removed.

Wanted levels are session-only and are not yet persisted in profile saves.
