# Game3D LAN Multiplayer

Game3D supports local-network sessions for up to four players, including the
host. The host runs the game and is authoritative for connected players'
on-foot movement, catalog wheeled vehicles, vehicle collisions, the world
clock, fog settings, and server-wide name-tag rules. Multiplayer is a staged
feature, and most gameplay systems are not synchronized yet.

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

- The host simulates connected players' walking, sprinting, and jumping and
  sends authoritative movement snapshots to every client. Joined players
  predict their own movement immediately and reconcile it against acknowledged
  host inputs; other players are smoothed by blending buffered snapshots.
- Catalog wheeled vehicles, including the Ford F-150 and Chevrolet pickup, are
  shared with clients. Joined players can enter and drive unoccupied cars with
  **E** or the gamepad **West** button; vehicle movement and car-to-car
  collisions are simulated by the host.
- The host's day/night clock and fog settings are shared with clients. The
  lighting and weather controls are read-only for joined players.
- Floating player name tags follow the host's visibility and distance settings,
  while each client can hide tags locally.
- Other players appear as coloured, facing-direction arrows on the GPS Map
  Device when they are within its mapped area; each player can hide those arrows
  locally in the device settings.
- The legacy Kei Truck and excavator, inventory, shops, jobs, tools, placed
  objects, chat, and other gameplay actions are not synchronized yet.
- Clients receive the host's generated-world definition, but do not download
  terrain-chunk edits or other modified world data. A client renders its own
  temporary terrain cache and removes that cache when it exits.
- A joined client cannot save the host's world. Local client saves are
  disabled for the session.

LAN discovery uses a local-network broadcast and gameplay uses a direct
connection to the host. This feature does not provide Internet matchmaking or
a relay service.

For the Game3D system-facing multiplayer API and synchronization guidance, see
[Game3D Multiplayer API](game3d_multiplayer_api.md).
