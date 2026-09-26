## Index:

`🟪 wip` - Work In Progress, feature is still in progress.

`🟦 od` _Outdated_ - Feature idea is outdated, needs updating, or has been superseded.

`🟫 ac` _Archived_ - Feature is archived and is not updated.

`🟥 ni` _needs issue_. - A issue should be opened dedicated to this feature.

`🟨 hp` _High Priority_ - Feature is high priority and should be implemented soon.

`🟩 lp` _Low Priority_ - Feature is low priority and more high priortiy issues should be prioritized.

`🟧 lt` _Long Term_ - a Long term feature, not to be implemented right away, reqires long term development to be completed.

`⬜ vi` _Vehicle Idea_ - An idea for a new Vehicle for Milk Toast Taco.

`💿 si` _System idea_ - An idea for a new System for Milk Toast Taco.
## List

- [ ] **Radio system** Frequencies, range, TX/RX, streamed speech. `🟪 wip` (v1: `game/core/systems/radio.py` + `data/radio.xml` + `docs/radio.md`)
- [ ] **Modding Framework** `🟧 lt`
- [ ] **Proper 3D rendering** (Via Panda3D or maybe a Rust based renderer?) `🟧 lt`
- [ ] **Forestry/Logging** Players can run a Logging bussiness. `🟩 lp` `🟥 ni`
- [ ] **Fishing System** Players can do hobby fishing, or comercial fishing `🟥 ni` `🟩 lp`
- [ ] **Job/Contract system** Job/Contract system for earning money. `🟥 ni` `🟩 lp`
- [ ] **Animal System** Detailed Animal System `🟩 lp` [details](ideas/animal-system.md)
- [ ] **Multiplayer Company System** A system for creating companies in multiplayer. `🟩 lp` [details](ideas/multiplayer-company-system.md)
- [ ] **Central Command Bus** A central command bus (Systems can shout into the void, other systems can listen). `🟨 hp` `🟪 wip` (v1: `game/core/bus.py` + `data/bus_events.xml` + `docs/bus.md`, see `docs/release_notes/bus_v1_2026-09-21.md`)
- [ ] **ECS system** A Entity Component System (ECS) for Milk Toast Taco! `🟨 hp` `🟪 wip` (v1: `game/core/ecs/` + `data/ecs_prefabs.xml` + `docs/ecs.md`, see `docs/release_notes/ecs_v1_2026-09-21.md`)
- [ ] **Vehicle system** Drivable vehicles (spawn/tick/fuel/damage/save, arcade physics). `🟨 hp` `🟪 wip` (v1: `game/core/systems/vehicles/` + `data/vehicles/` per-vehicle folders + `definitions.xml` + `docs/vehicle_sim.md`, see `docs/release_notes/vehicle_sim_v1_2026-09-22.md`)
- [ ] **Vehicle parts system** Every part its own XML (`data/vehicle_parts/<manufacturer>/<category>/`, OEM + aftermarket), vehicles reference via `part="mfr/id"`, generic `fits_*` compatibility, turbos boost power/torque/burn. `🟨 hp` `🟪 wip` (v1: `vehicle_parts.py` + `vehicle_turbo.py` + volvo/torqueworks/austin/dodge seeds + `vehicle.list_parts`/`vehicle.part_info`/`vehicle.compatible_parts` + `docs/vehicle_parts.md`)
- [ ] **Engine simulator + internals** Formula-based combustion sim (Otto efficiency, BMEP torque, piston-speed redline, BSFC fuel, coolant/overheat, starter gate) replacing all hardcoded ratings; engines are assemblies (starter/crankshaft/injectors/pistons/radiator parts, OEM + R-Sport + aftermarket). `🟨 hp` `🟪 wip` (v1: `vehicle_engine_sim.py` + `vehicle.engine_info` + `docs/engine_sim.md`, see `docs/release_notes/engine_sim_v1_2026-09-23.md`)
- [ ] **Vehicle futureproofing** Strict `vehicle.validate` + auto-tested data tree, `extends=` inheritance (vehicles + parts), mount-standard fitment, authoring guide. `🟨 hp` `🟪 wip` (v1: `vehicle_validate.py` + `test_vehicle_data.py` + `docs/vehicle_authoring.md`)
- [ ] **Cargo system** Volume + weight limits, dimensions, flatbed/box/tipper/tanker kinds, mass-scaled physics, delivery-job hooks. `🟨 hp` `🟪 wip` (v1: `cargo.py` + `data/cargo/` 11 types + `vehicle.load/unload/cargo` + `docs/cargo.md`, see `docs/release_notes/cargo_v1_2026-09-22.md`)
- [ ] **Toyota Troop Carrier (Troopy)** `⬜ vi`