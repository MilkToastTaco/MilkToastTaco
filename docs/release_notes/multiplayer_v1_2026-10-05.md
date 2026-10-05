# Couch Multiplayer v1 — 05/10/2026

Shared-screen local multiplayer (1–4 players) + the multiplayer-ready
architecture underneath. Solo play feels byte-identical; the couch just
works when you invite it.

## Playing it

- New `M` multiplayer lobby (top-bar `Players (M) · nP` button mirrors it):
  player count 1–4, per-player controller dropdown (Keyboard + Pad 1…N with
  live connected-pad count, away pads labelled, never a crash).
- Keyboard is one assignable slot (any player can claim it — P1 can go pad).
  Each player drives/walks/hops in-out on their own controller independently.
- Shared camera: centers on the middle of all avatars, zooms out to fit
  everyone (padded, capped 4.0x), eases back in as you regroup. Solo keeps
  the exact old follow + pace zoom.
- Per-player color tints (P1 stays plain white), per-player status-bar lines
  (`P1 ⌨`, `P2 ①`…), `R` re-parks everyone on their own spawn ring.

## Architecture (the important part)

- New `game/src/players.rs` source of truth: `PlayerId`, `PlayerInputSource`,
  `PlayersRoster` (lobby state), `Player`/`PlayerColor` components, spawn
  ring, shared-camera math (`shared_center`, `shared_zoom_target`,
  `shared_zoom_step`) — 10 unit tests.
- Bodies moved off global Resources onto player entities: `DriveState`,
  `WalkState`, `AvatarMode` are now per-player Components; drive/walk/avatar/
  camera/visibility/collision/lighting/vehicle-switch/overlay all iterate
  per-player queries. Pure feel math (`step`, `try_exit/enter`) untouched.
- Per-source input (`drive_input_for`, `walk_wish_for`, `enter_exit_for`):
  keyboard owner gets full keys, pad owners get only their pad.
- `PlayerId::save_owner` matches the bank's `profile_<p>:player_<n>` owner
  convention (net `mp:…` owners fit later, no save migration).
- Per-player headlights/lanterns/flashlights (one set per slot, unjoined
  dark); every parked car blocks everyone's feet.

## Still shared (documented next steps in `docs/multiplayer.md`)

Global garage (`V` re-tunes all cars), single inventory sack (`Tab`),
no car-vs-car collision yet, global sky switches (correct).

## Verified

- `cargo test -p mtt_game --lib`: 193 pass (10 new players tests), 3 fail —
  all 3 pre-existing at HEAD (2 stale density-8 road asserts, 1 headless
  asset-load env flake), zero new breakage.
- `cargo clippy -p mtt_game --lib`: zero new warnings (fixed 1 new
  `manual_contains` + 2 pre-existing style lints in touched files).
- Needs one in-engine visual pass (no display here): open `M`, add P2, check
  tints + camera fit; unplug/replug a pad mid-session.
