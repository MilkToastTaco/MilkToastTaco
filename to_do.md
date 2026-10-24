# Current To-Do:

## 2D related:
- [x] make the configration (settings.json) in `APPDATA` use `.xml` instead of json. — done: `settings.xml` (hand-editable, lenient), legacy `settings.json` still read + migrated once.
- [x] Replace old Arcade vehicle handeling system with a new, much more realistic vehicle handeling/physics system(s) — done: the Advanced model now has tyre-force limits, load transfer (braking loads the front, the tail steps out), mass-based yaw inertia, and surface grip (sealed/gravel/dirt/off-road from `data/surfaces.xml`). Arcade stays as the simple model.
- [x] Add distant object culling. Objects (Road sections, Trees, Props, etc) dont render when off screen. Adjustable LOD distance in config menu? — done: new `View` config tab (hide distant objects + view distance slider), distance-based culling of roads/props/terrain with zoom-scaled radius + hysteresis.
- [x] Ensure new player systems support multible player IDs (Make it easier to add mulitplayer later, when none of the systems are hardcoded to think theres only one player!) — done: the last shared global (the garage) is now per-player — each couch player owns their rig (handling, art, headlight) and the `V` menu only switches the keyboard player's truck.
- [x] The top menu bar is very jittery, with the FPS reader sitting at 90-100, when the extra digit appears, the bar extends to fit it, and this happens about 15 times per second, making it constantly resize and jitter. — done: the FPS readout is a fixed-width field, so the bar never resizes.
- [x] Make the World Editor open where the player is, instead of on the other side of the map. — done: opens on the couch's shared centre (map centroid only as fallback).
- [x] Make the Speedometer HUD hide when the world editor is opened (Right now it overlaps with the editor UI) — done: the player cards hide while the editor is open.
- [x] Add a small light to where the small explosion is (when a machine gun bullet impacts somthing). Right now if its dark, you cant see the explosions unless there within the light area of the player because its dark. — done: every impact pops a small warm light (a pool of standing lights, so it shows on the frame it happens).
- [x] Add a new category to the `C` Configuration menu called `Time`, so you can configure default time speed, default time (the time the game starts at when you first load), etc. — done: start time, minutes per in-game day, auto day/night cycle, live clock + "jump to start time".
- [x] Fix zoom in world editor. Right now you can zoom out but cant zoom back in. — done: one wheel notch was zooming 3x (the `.exp()` was bound to the wrong term), which slammed the zoom to its max so zooming back in was impossible. Now a gentle 13% per notch, and the zoom anchors on the cursor.
- [x] fix Lag when moving objects in the world editor. — done: the preview re-stamped ALL layers (8000+ road tiles) on every drag frame. Now each layer re-stamps on its own, a prop drag just moves its sprite, and a road drag only re-stamps that road.
- [x] Fix on-foot players flashlight flickering when walking (i think it might be the light colliding with the player itself?) — done: you were right — the walker's own body was a shadow caster sitting inside their own lantern, so the shadow edge shimmered. Walkers no longer cast shadows.
- [x] Make the machine gun flash (the light flash around the player that is, not the bullet) less fast (its quite flickery, hard on the eyes.) Should make it more like the Bullet explosion light that is softer. — done: a longer, dimmer pop with an eased fade (the linear one read as a strobe).
- [x] Make somthing happen when the player loses all there health. — done: you go DOWN — you stop moving, the HUD counts down, you pay the hospital fee (if you can afford it) and respawn at the start with full health.
- [x] Add a wallet system (modular! so future systems can use it) so you actually earn money from deliveries. — done: the reusable bank/wallet sim is wired in as one wallet per player; deliveries pay into it and the HUD shows the balance.
- [ ] Make player wallet balance save to the profile save system (Which gets selected in the launcher) and load when the game profile is loaded again.
- [x] Fix lag in world editor (Just opening the editor makes the FPS drop to 4fps??) — done: the live preview was re-stamping the WHOLE map every frame (the "editor owns the preview" flag was never set → ~10k entity spawns per frame, 240ms/frame). It now re-stamps only the layer you changed, and the preview layers are culled against the screen (not drawn off-screen). Measured in-engine: 4 FPS → 60 FPS with the editor open.
- [x] Add new vehicle handling configuration options to the config menu. (EG. Deceleration, etc) — done: coasting deceleration is configurable, persisted, and scales rolling/speed drag.
- [ ] Add Configuration Presets to the config menu, so you can save configs (to a new `\AppData\Roaming\MilkToastTaco\configuration_presets.xml`), and then load any of your saved configs.
- [ ] Revamp Milk Toast Taco installation/save/userdata systems. Milk Toast Taco will now be installed in `C:\Users\[username]\Documents\My Games\MilkToastTaco`. And under that directory we will have a `users\`, and under that we will have all the diffrent MTT Profiles. (Which are created/loaded by the launcher!) For example: `C:\Users\[username]\Documents\My Games\MilkToastTaco\users\profile_1\`, `\profile_2\`, etc. And under each profile we would have a `profile.xml` which defines all sorts of information about the profile. And also under the profile folder we would have directories for `mods/`, `plugins/`, `save/`, `creations/`, etc.
- [x] Add the Traffic Bollard to the world editor props. (art is made for it! same sized collision as traffic cone.) — done: added to the data-driven prop catalog with the cone's collision radius.
- [ ] Make the World Editor UI much better. Right now all the tools live on the single left panel, no-matter what tool you actually have selected at that moment. Should make the editor UI much cleaner and streamlined, alongwith only showing the reqired information and options for the tool you currently have selected.


## Misc (Rust):
- [ ] Cleanup `docs/` (Archive old Python related docs)
- [x] Remove the 10 saves per profile in the launcher. Each profile has one save, no selection needed, profiles are bassically saves. — done: one profile = one save (`saves/profile_<id>/save.xml`); the launcher's 10-slot Career Saves window is gone (Play (Classic) jumps straight into the active profile's save, and each profile row has its own Play/Select/Rename/Delete), the save system lost its slot API, the game's auto-save moved to its own `autosave.xml`, and old slot saves migrate automatically.

## Launcher Related:
- [ ] Improve the Launchers Mod Repository section (Currently just placeholders)












# Abandoned:



## 3D related: (Not under development anymore! DO NOT USE!!)
- [x] Should improve the player controller. (Smoother movement, better physics, etc) — done: accel/decel velocity smoothing, jump + gravity, camera-relative steering, click-capture mouse look, V-toggle first/third person.
- [ ] Should make the sky more realistic, instead of just a blue color.
- [ ] Ability to place static objects in the Map Editor.
- [ ] A better interface for Saving/Loading maps. Possibly a new 'M' Map menu (EGUI window) where you can view all avalible maps and load diffrent ones.

- [ ] Improve the chunk system with LOD (An adjustable chunk view distance, changes the ammount of chunks around the player that are loaded, any other chunks outside that are not loaded?)






## Old To-Do (Python Era ~) (DO NOT USE! Python is dead.):

### Fixes Needed:
- [x] Fix broken main:run → main:main entry point in pyproject.toml
- [x] Fix missing Callable import in dashboardv5.py
- [x] Fix incorrect orchestrator imports so package imports work reliably
- [x] Remove sys.exit() calls from library/module code where they can kill imports
- [x] Fix add_component() so invalid entity IDs don't unexpectedly crash
- [x] Fix set_balance() so values are validated/coerced consistently
- [x] Fix transfer_funds() so missing/invalid payment credentials can't create money
- [x] Add rollback to ECS prefab creation if component creation fails
- [x] Fix offense_severity() so unknown offences have an explicit result/error
- [x] Fix orchestrator abort/cancel/cancle result handling so callers can distinguish the outcomes (InputCancelled(reason) + allow_cancel flag; bool no longer coerces cancel-words to True; financepurchase returns None on cancel)
- [x] Make corrupted individual XML fields/cards/items fail gracefully instead of destroying the whole save
- [x] Remove duplicate save providers (gametime/time, bank/bank_cards, wallet/economy) or define one clear source of truth
- [x] Stop world.to_dict() silently dropping components with a bare except
- [x] Add basic rollback/cleanup for failed save operations
- [x] Clean up stale .xml.tmp files when appropriate
- [x] Standardise save-directory handling (saves vs saves_world1)
- [x] Remove the old Launcher/launcher.py
- [x] Fix recursive new_update() behaviour (resolved: recursive Launcher/launcher.py removed; no new_update remains in the tree; empty Launcher/ dir + stale gitignore entry cleaned up)
- [x] Remove duplicate dependency definitions where possible (torsion_full now reuses milk-toast-taco[torsion]; _FALLBACK_REQUIREMENTS synced with requirements.txt; files cross-reference each other)
- [x] Stop automatically running pip install during normal main.py import/startup
- [ ] Make subprocess calls used by the launcher fail gracefully instead of unexpectedly killing the TUI
- [ ] Fix file:// URL construction with Path.as_uri()
- [ ] Standardise project paths around Path instead of mixing os.path and Path.cwd()
- [ ] Replace important bare except: pass blocks with proper exception handling/logging
- [x] Decide whether the root launcher/dashboard shims are actually needed and remove redundant ones (removed dashboard.py dashboard_v2/v3/v4/v5.py output.py — all pure re-exports; canonical modules have run()+__main__. Kept xmb.py: sole desktop entry with unique run()/create_window logic. Kept main.py: real launcher)
- [x] Make sure generated scan_reports/ aren't accidentally tracked
- [x] Make sure save directories are covered by .gitignore
- [ ] Payload stored by reference — caller mutation corrupts history
bus.py:288-297,331-341: payload=payload, no copy. (Central Command Bus System)
- [ ] history(limit=N) returns oldest N, not newest N (Central Command Bus System)


### Command Bus System Problems:
- [ ] inventory.changed and game.tick are in bus_events.xml but have zero emitters. Next wiring: inventory_manager -> inventory.changed, gametime_manager -> game.tick.
- [ ] list_subscriptions(include_internal=...) checks _mtt_diag_tap but nothing ever sets it — dead filter.
- [ ] load_event_defs: empty registry isn't cached (if ... and _EVENT_DEFS), so missing file re-warns every emit. attach_world double-attach silently ignores new flags
- [ ] Missing conveniences: once(pattern, cb), bus.clear_history command, sticky flag on bus.emit command (test even notes it: test_bus.py:394).
- [ ] No per-topic rate limit / spam guard — ecs.tick + ** bridge to output will flood dashboards. Keep bridge default-narrow, e.g. enable_output_bridge("player.**")


### Rust <-> Python Bridge (`launcher/`)
- [ ] Confirm what happens if the python bridge dies. Should handle it gracefully and possibly auto restart it? :D