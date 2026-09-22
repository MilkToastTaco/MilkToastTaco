# Instructions for working on Milk Toast Taco:

## Rules:
- Do not remove working functionality without a reason.
- Prefer XML for game data. CSV were necessary
- Keep existing APIs backwards compatible where practical.
- Update this document when a milestone is completed.
- Always update the Completion log when completing ANY noticeable changes or updates.
- When working in HTML for Milk Toast Taco, make all styles as consistent as possible with existing pages (Unless otherwise prompted)
- When working on Milk Toast Taco systems, prioritise Modularity. Every system should be written with the thought of Modifying, rewriting, or deprecating things in future. all errors should be handled gracefully.
- ALWAYS comment on your code with brief explanations of functionality and how functions or systems operate (if applicable)
- Data should almost never be hard coded. Wherever possible, load from xml OR csv files from the `data/` directory.
- After completion of work or a listed task on the to_do list, if your edits pass tests, commit them and write a release note under `docs/release_notes/` detailing all your changes, additions, etc.. 
- For major features, create new documentation for it under `docs/` (`.MD` files)


## Design Considerations:
- Complexity is good! its what we're aiming for. If you have to write a new system to support another new system? Go for it! Just try not to recreate what can be done with existing systems (basically don’t create overlapping systems. If you need a new system that is close to something a existing system does, and the new system is not too big, try add it to the existing system if possible. Otherwise create a new system.)


## Completion Log

```
Format: TIME/DD/MM/YYYY - [Your notes]
```
Optionally include any milestones your changes are working towards if applicable.
Never remove existing completion log entries.

**Completion Log Below:**
[8:23AM/18/09/2026] - This is a example completion log entry.
[5:20PM/21/09/2026] - Radio system v1: game/core/systems/radio.py (CB/VHF/UHF bands from data/radio.xml, wattage/antenna/height range, TX/RX devices, word-by-word speech via tick(), mid-message dropout, radio.* commands, bus events, save provider, optional RadioTickSystem). Tests in game/core/tests/test_radio.py, docs/radio.md. No UI.
[1:30PM/21/09/2026] - ECS system v1 done: new game/core/ecs/ package (World/Component/System/XML prefabs+archetypes with inheritance/ecs.* commands/ecs save provider), data/ecs_prefabs.xml, 30 tests in game/core/tests/test_ecs.py (98 total pass), docs/ecs.md + docs/release_notes/ecs_v1_2026-09-21.md. No legacy systems modified; migration planned later.
[2:00PM/21/09/2026] - Central Command Bus v1 done: new game/core/bus.py (pub/sub with */** wildcards, priorities, post/drain queue, sticky events, history/replay, XML defs with warn-only validation, ECS attach_world + WorldBusSystem, output bridge, bus.* commands), data/bus_events.xml (11 topics), 39 tests in game/core/tests/test_bus.py (137 total pass), docs/bus.md + docs/release_notes/bus_v1_2026-09-21.md. Standalone, no legacy systems modified.
[2:20PM/21/09/2026] - Bus emits wired into wallet path + player_manager: state.py money mutators shout economy.balance_changed (exactly once per mutation, covers wallet/bank/shops/commands), player_manager shouts player.add/move/remove; save-restore/failed-ops/reads stay quiet; defensive _shout() helpers so listeners can never break game logic. 12 tests in game/core/tests/test_bus_emit.py (149 total pass), docs/release_notes/bus_wallet_player_emit_2026-09-21.md.
[3:00PM/21/09/2026] - Launcher onboarding: main.py auto-creates main_config.xml (onboarding_run + numpad/mod/multiplayer/username/controller/crash-report keys), first-run guided setup with Welcome Yes/Skip, username validation (alphanumeric, max 30), completion panel, no-nag skip, "Re-run onboarding" menu entry; docs/onboarding.md + release-notes section appended.
[8:45AM/22/09/2026] - Save robustness fix batch done (to_do.md 17/28): per-item load grace in Inventory/BankCard/OwnedVehicle/OwnedProperty from_dict + loaders (one corrupt entry warns + skips), removed duplicate save providers (canonical: state/gametime/bank; load_game resolves legacy wallet/economy/time/bank_cards aliases), World.to_dict warns on drops, atomic writes via _atomic_write with tmp rollback + cleanup_stale_tmps on every save-dir resolve, documented saves/ vs saves_world1/ convention, scan_reports/ gitignored + untracked (4 files). Verified: 151 passed + manual checks (legacy alias load, corrupt-item skips, tmp cleanup, canonical-only fresh saves).
[8:20AM/22/09/2026] - Economy safety fix batch done (to_do.md 9/28): add_component raises TypeError on non-coercible ids/None (KeyError kept for missing entities), state money API coerced via _coerce_amount (bools/NaN/inf/negatives rejected, numeric strings ok), transfer_funds returns error dicts on bad ids/amounts and refuses loans with no credit line to track (no more free money), ECS spawn_prefab/spawn_archetype roll back partial entities + raise RuntimeError on attach failure, offense_severity returns None explicitly for unknown offences (police caller handles None). Verified: 149 passed in game/core/tests + 2 player_manager + manual sanity checks.
[8:05AM/22/09/2026] - Startup & imports fix batch done (to_do.md 4/28): pyproject entry main:run -> main:main (+ run() alias in main.py for back-compat), added missing Callable import in game/core/renderer/dashboard_v5/dashboardv5.py, replaced bare `from orchestrator import` fallbacks with absolute game.core.systems.orchestrator imports + stubs in police/phone/bank/finance_purchase/license_plates, made `import main` and `import xmb` exit-safe (no bootstrap/pip/sys.exit on import; deps ensure moved into main()/_ensure_launcher_deps(), pywebview lazy in xmb.run()). Verified: 149 passed in game/core/tests + 2 in tests/test_player_manager.
[9:15AM/22/09/2026] - Input/shim/deps fix batch done (to_do.md 4 items): orchestrator abort/cancel/cancle no longer coerce to True in bool prompts — new InputCancelled(reason) + allow_cancel flag on request_player_input, financepurchase returns None on cancel; recursive new_update() confirmed gone with deleted Launcher/launcher.py (empty Launcher/ dir + stale gitignore entry removed); torsion_full reuses milk-toast-taco[torsion] and _FALLBACK_REQUIREMENTS re-synced with requirements.txt; removed redundant root shims dashboard.py dashboard_v2/v3/v4/v5.py output.py (kept xmb.py desktop entry + main.py launcher), fixed stale python dashboard_*.py refs in V3/V5 docstrings + XMB popup. Docs: docs/release_notes/22-09-2026.md section appended. Verified: 186 passed (game/core/tests + tests/).
[10:30AM/22/09/2026] - Vehicle Sim v1 done: filled game/core/systems/vehicles/ (Vehicle entity + 14 subsystem helpers + vehicle_system.py orchestrator with spawn/tick/fuel/damage/save + 13 vehicle.* commands + bus emits + vehicle_sim save provider), new data/vehicle_defs.xml (4 starter defs), vehicle.* events in data/bus_events.xml. Standalone-first, no shop/ownership imports. 18 tests in game/core/tests/test_vehicle_sim.py (204 total pass), docs/vehicle_sim.md + docs/release_notes/vehicle_sim_v1_2026-09-22.md.
[10:45AM/22/09/2026] - Vehicle data layout migrated per request: data/vehicle_defs.xml removed -> data/vehicles/definitions.xml (shared defaults + fuel types) + one folder per vehicle (sim_sedan/sim_sedan.xml etc., e.g. data/vehicles/volvo_fh5/volvo_fh5.xml); loader rewritten dir-first (directory/single-vehicle/definitions paths, legacy single-file fallback, per-file corrupt grace, source tracked per def). 5 layout tests added (23 total pass, 209 suite pass), docs/vehicle_sim.md + release notes updated.
