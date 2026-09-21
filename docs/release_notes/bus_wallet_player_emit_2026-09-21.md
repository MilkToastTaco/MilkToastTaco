# Release note — bus emits for wallet + player_manager (2026-09-21)

## Changed (APIs unchanged, all backwards compatible)
- `game/core/systems/state.py` — money mutators now shout
  `economy.balance_changed {player_id, balance}` (source `"state"`):
  `update_player_money`, `add_funds`, and `deduct_funds` (success only).
  Emits live at the data-owner layer, so every path — `wallet`, `bank`,
  `realestate`, `vehicle_shop`, `economy.*` dashboard commands, and direct
  `state` callers — fires exactly one event (verified: no doubles, since
  `set_balance` delegates to `update_player_money`).
- `game/core/systems/player_manager.py` — `add_player` shouts
  `player.add {player_id, pos}`, `update_player_pos` shouts
  `player.move {player_id, pos}` (pos as list, per XML def), `remove_player`
  shouts `player.remove {player_id}` (source `"player_manager"`).
- `data/bus_events.xml` — documented optional `pos` (list) field on `player.add`.

## Deliberately quiet (no events)
- Save/load restore (`_load_state`, `_load_money_slice`, `_load_players`) —
  bulk state restore is not gameplay action.
- Failed operations (`deduct_funds` with insufficient funds, invalid
  `update_player_pos`) — nothing changed, nothing shouted.
- Reads (`get_balance`, `get_player_pos`, `can_afford`).

## Safety
- Both modules import the bus defensively (`try/except ImportError` with a
  no-op fallback) and route emits through a `_shout()` helper that swallows
  all errors — money/player logic can never break because of a listener.

## Added
- `game/core/tests/test_bus_emit.py` — 12 tests (payloads, exactly-once,
  quiet paths, bad-listener isolation, dashboard `economy.*` command path).

## Verified
- `python -m pytest game/core/tests/test_bus_emit.py -q` — 12 passed.
- `python -m pytest game/core/tests/ -q` — 149 passed (no regressions).
- flake8 criticals clean on changed + new files.
