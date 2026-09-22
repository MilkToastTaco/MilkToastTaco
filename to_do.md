# Fixes Needed:
- [x] Fix broken main:run → main:main entry point in pyproject.toml
- [x] Fix missing Callable import in dashboardv5.py
- [x] Fix incorrect orchestrator imports so package imports work reliably
- [x] Remove sys.exit() calls from library/module code where they can kill imports
- [x] Fix add_component() so invalid entity IDs don't unexpectedly crash
- [x] Fix set_balance() so values are validated/coerced consistently
- [x] Fix transfer_funds() so missing/invalid payment credentials can't create money
- [x] Add rollback to ECS prefab creation if component creation fails
- [x] Fix offense_severity() so unknown offences have an explicit result/error
- [ ] Fix orchestrator abort/cancel/cancle result handling so callers can distinguish the outcomes
- [x] Make corrupted individual XML fields/cards/items fail gracefully instead of destroying the whole save
- [x] Remove duplicate save providers (gametime/time, bank/bank_cards, wallet/economy) or define one clear source of truth
- [x] Stop world.to_dict() silently dropping components with a bare except
- [x] Add basic rollback/cleanup for failed save operations
- [x] Clean up stale .xml.tmp files when appropriate
- [x] Standardise save-directory handling (saves vs saves_world1)
- [x] Remove the old Launcher/launcher.py
- [ ] Fix recursive new_update() behaviour
- [ ] Remove duplicate dependency definitions where possible
- [x] Stop automatically running pip install during normal main.py import/startup
- [ ] Make subprocess calls used by the launcher fail gracefully instead of unexpectedly killing the TUI
- [ ] Fix file:// URL construction with Path.as_uri()
- [ ] Standardise project paths around Path instead of mixing os.path and Path.cwd()
- [ ] Replace important bare except: pass blocks with proper exception handling/logging
- [ ] Decide whether the root launcher/dashboard shims are actually needed and remove redundant ones
- [x] Make sure generated scan_reports/ aren't accidentally tracked
- [x] Make sure save directories are covered by .gitignore
- [ ] Payload stored by reference — caller mutation corrupts history
bus.py:288-297,331-341: payload=payload, no copy. (Central Command Bus System)
- [ ] history(limit=N) returns oldest N, not newest N (Central Command Bus System)


# Command Bus System Problems:
- [ ] inventory.changed and game.tick are in bus_events.xml but have zero emitters. Next wiring: inventory_manager -> inventory.changed, gametime_manager -> game.tick.
- [ ] list_subscriptions(include_internal=...) checks _mtt_diag_tap but nothing ever sets it — dead filter.
- [ ] load_event_defs: empty registry isn't cached (if ... and _EVENT_DEFS), so missing file re-warns every emit. attach_world double-attach silently ignores new flags
- [ ] Missing conveniences: once(pattern, cb), bus.clear_history command, sticky flag on bus.emit command (test even notes it: test_bus.py:394).
- [ ] No per-topic rate limit / spam guard — ecs.tick + ** bridge to output will flood dashboards. Keep bridge default-narrow, e.g. enable_output_bridge("player.**")