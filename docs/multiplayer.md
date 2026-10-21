# Couch Multiplayer (shared-screen, 1–4 players)

Local shared-screen multiplayer for the Bevy game (`mtt_game`): open the
lobby with `M` (or the top-bar `Players` button), pick 1–4 players, point
each player at a controller, and play. The camera centers on the middle of
everyone and zooms out to keep the whole couch on screen.

This doc covers what's live today plus the architecture contract every
future system must follow so online / splitscreen land later without a
rewrite. The long-term server-authority vision still lives in
`docs/Multiplayer_system.md` — this is the foundation it will build on.

## Playing it

- `M` opens/closes the lobby (typing in a text field still wins — renaming
  a road never opens it). The top-bar shows `▸ Players (M) · nP` as a
  second entry point.
- Player count buttons `1`–`4`. Growing the couch spawns the new players on
  a ring around the origin; shrinking despawns them (P1 always survives).
- Each row has a controller dropdown: `Keyboard` + one entry per connected
  pad (`Pad 1`, `Pad 2`, …). A pad that's since been unplugged reads
  `Pad N (away)` and that player stands still — never a crash, plug it back
  in and it works.
- The keyboard is ONE assignable slot: whoever holds it gets the full
  WASD + arrows + `E`. Claiming it pulls it off the previous holder (they
  fall back to their pad slot). P1 is not stuck on keyboard — point P1 at a
  pad and hand the keyboard to P2 if you like.
- Every player hops in/out with their own enter key (`E` for the keyboard
  owner, `X`/West on their own pad), drives/walks independently (pad
  stick-right steers right, D-pad covers pedals + steering), and reads
  their own status-bar line (`P1 ⌨ ♥100 …`, `P2 ① ♥100 …` — hearts come from
  each player's own [`PlayerStatus`](player_status.md)).
- Pad `Y`/North toggles that player's lights: headlights while driving,
  flashlight on foot (Auto → On → Off). Switches are per-player
  (`PlayerLights` on the player entity); the `L` window sets everyone's at
  once. Keyboard owners use `L` (no pad button).
- Trucks wear their real paint (no tint); every player gets a floating
  nametag above their active avatar (`P1 ⌨`, `P2 ②`, … in their player
  color — P1 white, P2 blue, P3 green, P4 pink, same colors as the walker
  tint, HUD chips, and lobby rows). Solo screenshots look exactly like
  before.
- `R` re-parks every driving car (each on its own spawn ring) and every
  walking player (same rule as solo, applied per player).
- `Tab` sacks are per-player: the window has a "Whose sack:" picker row
  (defaults to P1, falls back when that player leaves); the top-bar button
  shows the focused sack's weight. New lobby joiners spawn with the starter
  kit (2x bread + water), and sacks despawn with their player.
- Couch cars bump each other (pairwise OBB resolve, speed-weighted —
  whoever closes harder shoves further: a full-speed rammer plows through
  while the parked victim takes the whole push + a 60% velocity shove and
  glides to a stop on friction; equal head-ons split and rock both back).
  Inelastic, wheel-speed bite like wall hits, headings untouched. Driven
  cars also shove walkers (feet already treat every car as solid).

## Shared camera

- Solo (`1P`) is pixel-identical to before: follow smoothing + pace-based
  zoom (`DRIVE_ZOOM_BASE`–`DRIVE_ZOOM_MAX`).
- With 2–4 players the camera targets the middle of all avatars
  (`shared_center`: car pos while driving, walker pos on foot) and picks a
  zoom that fits the bounding box plus padding (`shared_zoom_target`,
  capped at `SHARED_ZOOM_MAX` = 4.0). Zoom eases out lazily and back in
  snappily (`shared_zoom_step`) — same feel as the solo speed zoom.
- All three are pure functions in `game/src/players.rs`, unit-tested.

## Architecture contract (read this before adding a system)

Single-player is just a 1-roster. These rules keep it that way:

1. **Bodies live on the player entity, never in a global `Resource`.**
   Each live player is one entity with `Player { id }`, `PlayerInputSource`,
   `PlayerColor`, `AvatarMode`, `DriveState` (car pose), `WalkState` (feet).
   Systems iterate `Query<…, With<Player>>` and skip whoever isn't relevant
   (driving vs. on foot, editor open). `DriveState::step` / `WalkState::step`
   / `try_exit` / `try_enter` stay pure math — multiplayer changed none of
   their feel, only who calls them.
2. **Input is per-source.** Read a player's controller with
   `drive_input_for` / `walk_wish_for` / `enter_exit_for` (`game/src/input.rs`),
   passing that player's `PlayerInputSource`. Never read "the first pad"
   for gameplay again (the legacy `drive_input` / `walk_wish` /
   `enter_exit_pressed` stay only for menus). Pad `n` = nth connected pad in
   sorted entity order — stable while the set is stable.
3. **Key per-player state off `PlayerId` (0–3).** Save owners already use
   this shape: `PlayerId::save_owner(profile)` emits
   `profile_<p>:player_<n>` (local) — the bank system accepts opaque owners
   including future `mp:…` net owners, one instance per save, so saves stay
   compatible when netplay lands.
4. **Sprites and lights link by owner.** Truck/walker sprites carry
   `PlayerTruck { owner }` / `PlayerWalker { owner }`; headlight cones,
   lanterns, and flashlights carry their own `owner` (one set per slot,
   unjoined slots stay dark). `With<PlayerTruck>` still matches every truck.
5. **Collision is per body.** Each driving car resolves against statics +
   every other player's car (`resolve_car_pair` — speed-weighted split +
   60% shove transfer, parked cars glide via `parked_slide_step`); each
   on-foot walker resolves against statics + EVERY player's car — driven or
   parked (no phasing through anyone's doors, and driven cars shove feet).
   Hidden walkers lose their `Occluder2d` (no ghost blobs under headlights).
6. **State arms are per-player components.** `PlayerStatus` (health) rides
   on the player entity — see [`player_status.md`](player_status.md). Future
   arms (stamina, buffs, …) follow the same shape: one component per
   concern, pure garbage-clamped helpers, HUD only reads.
7. **The garage is per-player too.** `PlayerVehicle` (which rig, how it
   drives, how it looks, where its headlight hangs) rides on the player
   entity; the `V` menu switches the rig for the keyboard player only. The
   game-wide `CurrentVehicle` is just the default a player starts with.
8. **Overlay stays under the 16-param system cap by splitting.** Session
   bar + readout (`overlay_ui_system`), vehicle window (`vehicle_menu_system`
   sharing `VehicleMenuOpen`), nametags (`nametag_system`) — split again
   rather than stuffing one system.

## Still shared (next steps, in order)

- **Lighting prefs:** `DayNightCycle` switches stay global (one world, one
  sky) — correct as-is; only bodies/lights are per-player.
- **Netplay:** roster + `PlayerId` + owner strings are the seam: a net
  session is a roster whose bodies are remote-driven. Splitscreen later is
  one camera per player instead of the shared fit-all (singletons must stay
  dead — see rule 1).
