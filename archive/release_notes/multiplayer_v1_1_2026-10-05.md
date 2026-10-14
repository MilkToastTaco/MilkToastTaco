# Couch Multiplayer v1.1 — 05/10/2026

Follow-up batch on top of `multiplayer_v1_2026-10-05.md`: per-player sacks,
nametags over tint, the health-ready status component, and car-vs-car bumps.

## Per-player inventories

- `PlayerInventory` moved off the global `Resource` onto the player entity —
  every couch player owns their own sack (50 KG starter kit each).
- `Tab` window gains a "Whose sack:" picker row (defaults to P1, falls back
  when that player leaves); the top-bar button shows the focused sack's
  weight. Joiners get seeded automatically, leavers take their sack with them.

## Nametags replace vehicle tint

- Trucks wear their real paint again (no tint). Every player gets a floating
  nametag above their active avatar (`P1 ⌨`, `P2 ②`, … in player colors),
  projected through the live camera — roof while driving, head on foot,
  skipped off-screen. Walkers keep their tint; P1 stays white everywhere.

## PlayerStatus (health foundation)

- New `game/src/status.rs`: per-player `PlayerStatus` (100 HP, `damage` /
  `heal` / `is_down` / `fraction`, all garbage-clamped + unit-tested).
  Nothing damages players yet — the status bar already shows `♥100` per
  player so future hazards read instantly. `docs/player_status.md` documents
  the pattern future arms (stamina, buffs) must follow.

## Car-vs-car collision

- New `resolve_car_pair` (pure, tested): pairwise OBB resolve with 50/50
  positional split, inelastic velocity scrub, wheel-speed bite like statics.
  Parked cars get nudged without gaining wheel speed; driven cars shove feet
  (walkers already treat every car as solid). Runs between the statics and
  walker resolves.

## Housekeeping

- Overlay split in three (`overlay_ui_system` bar + readout,
  `vehicle_menu_system` with shared `VehicleMenuOpen`, `nametag_system`) —
  Bevy caps one system at 16 params and the overlay hit 19.

## Verified

- `cargo test -p mtt_game --lib`: 201 pass (8 new: 3 car-pair, 4 status,
  1 sack-independence), 3 fail — all 3 pre-existing at HEAD (2 stale
  density-8 road asserts, 1 headless asset-load env flake).
- `cargo clippy -p mtt_game --lib`: zero new warnings (all 37 remaining are
  in untouched vehicle/inventory sim files).
- Needs one in-engine visual pass (no display here): nametag placement over
  2–4 avatars at various zooms, Tab picker across players, car bump feel.
