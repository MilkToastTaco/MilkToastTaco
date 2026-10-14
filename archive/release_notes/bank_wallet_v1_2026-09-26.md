# Bank + Wallet v1 — 2026-09-26

## New: `game/systems/gameplay/bank_wallet_system/`

The Rust Bank + Wallet system — the single owner of player finances. Port of
the archived Python `bank.py`/`wallet.py`, extended with term loans and
time-driven interest.

- **Wallet cash** per owner (`add/deduct/set/can_afford`, validated amounts).
- **Multi-bank cards:** `join_bank` issues debit + credit pairs; debit is
  prefunded (`fund/withdraw`), credit is a debt line (`pay_credit`,
  card-to-card transfers). Leaving needs zero debt/arrears, refunds debit.
- **Term loans:** `take_loan` (member-only, `loan_limit`-capped, disbursed
  to wallet), `repay_loan` from wallet or debit (capped, auto-closes).
  Interest accrues **daily/monthly/annually** per the bank's
  `interest_schedule`; savings earn `savings_apr` the same way; credit debt
  accrues `apr/12` monthly.
- **Fees:** monthly `subscription_fee` from cash (shortfall → arrears that
  block leaving); late fees + 3-strike default tracking on missed payments
  (grace month included, strikes persist in saves).
- **Identity:** opaque `owner` strings — `profile_<p>:player_<n>` locally
  (profiles 1–20 match launcher/save folders, one instance per save),
  `mp:<peer>:<name>` later for multiplayer. Full per-owner isolation.
  Emits new `bank.*` events plus legacy `economy.balance_changed` for local
  owners so old dashboards keep working.
- **Time hook:** `handle_bus_event("game.time_tick" | "game.time_skipped")`
  — no import of the time system. Watermark diffing, backwards-clock safe,
  per-call accrual caps.
- **Saves:** key `"bank"` with `bank_cards`/`wallet`/`economy`/`bank_wallet`
  aliases; loads archived Python shapes; per-card/loan corrupt grace.
- 36 tests (168 total lib pass), zero new clippy warnings.

## Catalog: `data/banks.xml`

Backwards-compatible extension — every bank gains `savings_apr`,
`loan_apr`, `loan_limit`, `loan_term_months`, `interest_schedule`,
`late_fee`, `min_payment_pct`. Old files without them still load (defaults).

## Bus: `data/bus_events.xml`

11 new `bank.*` topics (`balance_changed`, `card_issued`, `card_closed`,
`payment`, `transfer`, `loan_created`, `interest_accrued`, `loan_payment`,
`loan_closed`, `fee_charged`, `membership_changed`).

## Game time update (additive, backwards compatible)

`game.time_tick` and `game.time_skipped` now also carry `prev_total_days`,
`days_elapsed`, `day_changed`, `month_changed`, `year_changed` so
time-driven systems don't each track watermarks from scratch.

## Save registry

`default_aliases()` gains `wallet`/`economy`/`bank_wallet` → `bank`
(`bank_cards` → `bank` already existed).

## Docs

New `docs/bank_wallet.md`. See it for the identity model, interest math,
wiring snippets, and XML reference.
