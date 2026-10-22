# Player Status (per-player live state)

`game/src/status.rs` — one [`PlayerStatus`] component per player entity,
the home for individual player state that future systems manage.

## Today: health

- Fresh players spawn at 100/100 (`MAX_HEALTH`).
- `damage(amount)` floors at 0; `heal(amount)` caps at max. Both ignore
  garbage (NaN / infinities / negatives / zero) so a buggy future caller
  can never corrupt or heal-by-NaN.
- `is_down()` reports zero health (it does NOT decide what down means —
  respawn, spectate, slow walk is a future system's call).
- `fraction()` gives a NaN-safe 0..1 bar value.
- Bullets damage players (`game/src/usable_items.rs`), and running out of
  health now has consequences — see below.

## Knockdowns (`game/src/downed.rs`)

Zero health is not a dead end any more: a player at zero health goes
**down**.

- A `Downed` component rides on the player entity (timer + the spawn
  point they come back to + the hospital fee that was charged).
- While down they cannot drive or walk (the driving and walking systems
  skip them — see `crate::drive` / `crate::walk`).
- They pay the **hospital fee** (`HOSPITAL_FEE`, $50) — but only what
  they can afford. The wallet never goes into debt, so a broke player is
  let off (the fee is 0 in that case).
- After `RESPAWN_SECONDS` (6) they are back at their own spawn point
  with full health, and their car is parked rather than rolling.
- The world is told on the central bus: `player.downed` and
  `player.respawned` (see `data/bus_events.xml`).
- The HUD shows `DOWN 4s · fee $50` on their player card.

## Tomorrow: the pattern for new arms

Say the health system lands and stamina is next. Don't build a parallel
roster or a global resource — follow the status shape:

1. One component per concern on the player entity
   (`PlayerStamina`, `PlayerBuffs`, …), keyed by `PlayerId` like everything
   else (see `docs/multiplayer.md` rule 1).
2. Mutations through small pure helpers with garbage-in clamping, covered
   by unit tests (see `status_tests`).
3. HUD only reads — it never heals, buffs, or revives.
4. Spawn it in `scene.rs` `spawn_player_bundle` next to `PlayerStatus` so
   every lobby joiner gets one; it despawns with the player for free.
