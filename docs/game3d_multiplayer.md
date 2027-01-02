# Game3D LAN Multiplayer

Game3D supports local-network sessions for up to four players, including the
host. Each player simulates their own movement, and the player driving a catalog
vehicle simulates that vehicle locally. The host relays those states and owns
the world save and durable shared-world decisions. It also approves vehicle
entry and exit, and controls shared clock, fog, and server-wide name-tag rules.
On-foot players use the animated character model, and placed holdable objects
and configured hinges are shared with every player. Multiplayer is still being
built out, so most gameplay systems are not synchronized yet.

## Host a world

1. In the Launcher, select the profile whose name you want to use in the
   session and choose **Play 3D (Experimental)**.
2. Open an expandable world, press `F3`, and select **Multiplayer**.
3. Under **Host Options**, enter a game name, choose a maximum of 2–4 players
   (including yourself), and choose **Host This World on LAN**.

The open world remains the host's world. The Multiplayer tab shows connected
player names and the session capacity. Choose **Stop Hosting** to end the LAN
session while keeping the world open. By default, the host receives a
notification when a player joins or leaves and when a multiplayer error occurs.
Turn these notices on or off in **F3 > Multiplayer**.

## Join a world

Select the profile to play as in the Launcher and choose **Play 3D
(Multiplayer)**. The browser searches the local network and lists compatible
sessions, their host and world names, player counts, and addresses. Choose
**Join** for a session with an open slot. Use **Refresh** to search again.

Joining requires network access to the host on the same local network. If the
operating system asks whether Game3D may communicate on a private network,
allow it for LAN discovery and connections. The host can stop the session at
any time. From Game3D, clients can choose **F3 > Multiplayer > Disconnect and
Return to Launcher**.
While the mouse is captured, press `Escape` to release it. Opening the F3 menu
also makes the cursor available; press `Escape` again to close that menu.

The in-game player name comes from the selected Launcher profile. Clients do
not load or save their own world data; the host owns the world save and
persists connected players' names, positions, and facing directions with it.

## Player name tags

The host can manage name tags in **F3 > Multiplayer**. **Enable Name Tags
Server Wide?** controls whether anyone in the session sees floating player
names. **Enable Distance Based Player Name Tags?** limits them to nearby
players; the distance can be set from 10 to 2,000 metres and starts at 100
metres. With distance limiting off, visible name tags can be seen from anywhere.

Joined players can turn off **Show Nametags?** to hide tags on their own screen.
This does not hide their name from other players. The host's server-wide setting
takes priority, so a client cannot turn tags on when the host has disabled them.

## Current limits

- Each player simulates their own walking, sprinting, and jumping immediately.
  Their position is sent through the host to other players, whose views smooth
  the received snapshots. Other players' characters switch between idle and
  walk animations based on that movement; the host does not replay or correct
  movement.
- Catalog wheeled vehicles, including the Ford F-150 and Chevrolet pickup, are
  shared with clients. Joined players can request to enter and exit cars with
  **E** or the gamepad **West** button. The host approves those requests, while
  the driver simulates the car locally and the host relays its accepted state.
- The host also shares spawned trailers and their movement. Coupling requests
  are checked against the driver's vehicle and the two hitch points before
  everyone sees the trailer attached.
- In expandable worlds, the host controls AI traffic and simulates its vehicle
  physics. Joined players receive traffic movement and removal updates, and
  hide distant traffic using their own **F3 > Performance > AI Vehicle Render
  Distance** setting. Traffic population and enablement are host-controlled.
- Each player simulates collisions in their own copy of the world. Because
  players and vehicles are simulated independently, collisions and close
  interactions can differ slightly between screens.
- The host's day/night clock and fog settings are shared with clients. The
  lighting and weather controls are read-only for joined players.
- Floating player name tags follow the host's visibility and distance settings,
  while each client can hide tags locally.
- The host sends placed world objects to joined players. Everyone can pick up
  and rotate holdable objects or open configured hinges; the host arbitrates
  who is interacting and relays object poses to the other players.
- Other players appear as coloured, facing-direction arrows on the GPS Map
  Device when they are within its mapped area; each player can hide those arrows
  locally in the device settings.
- The legacy Kei Truck and excavator, inventory, shops, jobs, most tool actions,
  chat, and most gameplay actions are not synchronized yet. The shared-object
  support covers physical holding and configured hinges, not every action
  involving those items.
- Clients receive the host's generated-world definition, but do not download
  terrain-chunk edits or other modified world data. A client renders its own
  temporary terrain cache and removes that cache when it exits.
- A joined client cannot save the host's world. Local client saves are
  disabled for the session.

LAN discovery uses a local-network broadcast and gameplay uses a direct
connection to the host. This feature does not provide Internet matchmaking or
a relay service.

See [Game3D expandable-world traffic](game3d_traffic.md) for traffic routes,
vehicle choices, and settings.

For the Game3D system-facing multiplayer API and synchronization guidance, see
[Game3D Multiplayer API](game3d_multiplayer_api.md).
