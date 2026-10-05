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
- Nothing damages players yet (no hazards exist). The status bar already
  shows `♥100` per player, so the day something does, regressions read
  instantly.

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
