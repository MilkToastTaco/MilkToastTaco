# The wallet

`game/src/wallet.rs` — the player's money.

The money itself lives in the reusable bank/wallet sim
(`game/src/gameplay/bank_wallet_system/`): one balance per owner,
plus bank cards, term loans and membership fees. The game only ever
touches it through the thin bridge in `game/src/wallet.rs`, so a future
shop, fuel stop, wage or fine just calls `credit` / `debit` instead of
growing its own money handling.

## Owners

Each player slot maps to an owner id under the profile selected in the
Launcher:

```
profile_7:player_1   ← P1 on profile 7
profile_7:player_2   ← P2
```

That is the same convention the bank system documents for local play
(`mp:<peer>:<name>` is the future netplay shape), so a networked session
just uses a different owner string — no other system has to change.

The game loads the bank section from the selected profile's `save.xml` at
startup and saves the wallet state back to that profile when the game exits.
Each couch player's balance is stored separately.

## What moves money today

| Event | Effect |
|---|---|
| Completing a delivery | The payout lands in the completing player's wallet (`delivery.rs` credits it when the job finishes). |
| Going down (zero health) | The hospital fee ($50) is taken — but only what the player can afford. The wallet never goes into debt. |
| The `V` vehicle menu, shops, fuel | Not wired yet. |

## Rules

- Balances are never negative: `debit` refuses an overdraft (`Ok(false)`,
  nothing taken) instead of going into debt.
- Garbage amounts (NaN, infinities, negatives) are refused, and they
  never move money.
- Every balance change is announced on the central bus
  (`bank.balance_changed` — see `data/bus_events.xml`), so future systems
  can react to money moving without importing the wallet.

## In the HUD

Each player card shows their balance next to the health and the speed
(`$1,250`). The delivery notice says how much the job paid.

## Where the code lives

- `game/src/gameplay/bank_wallet_system/` — the sim (balances, cards,
  loans, fees, save state).
- `game/src/wallet.rs` — the Bevy bridge: the `Wallet` resource, the
  owner mapping, `credit` / `debit` / `balance`, and the bus wiring.
- `game/src/delivery.rs` — pays the delivery payout into the wallet.
- `game/src/downed.rs` — charges the hospital fee.
