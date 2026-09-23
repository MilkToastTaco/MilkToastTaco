# Engine simulator v1 + engine internals (23/09/2026)

Hardcoded `power_kw`/`torque_nm`/`fuel_per_hour_full` are gone from every
data file. All ratings are computed by the new
`game/core/systems/vehicles/vehicle_engine_sim.py` from physical inputs,
and engines are assemblies now: one engine part + swappable
starter/crankshaft/injectors/pistons/radiator parts that move RPM,
torque, power, economy and coolant load.

## Simulator (`vehicle_engine_sim.py`)

- Otto-cycle model: `1 - r^(1-gamma)` from compression ratio × per-fuel
  real-cycle factor (→ ~0.42 BTE diesel, ~0.33 petrol) × injector/piston
  bonuses − crank/piston friction.
- Torque from BMEP (air mass × VE × boost, AFR × lambda fueling):
  `T = BMEP × V / (4π)`; VE droops past peak-torque rpm (hard on diesels,
  gentle on VVT petrols); `P = T × N / 9549` at rated rpm.
- Redline derives from mean piston speed (`MPS × 30000 / stroke_mm`);
  idle derives from fuel + cylinder count. Explicit `idle_rpm` /
  `redline_rpm` override (valvetrain-limited mills).
- Honest BSFC (~195 g/kWh diesel, ~250 petrol) → honest fuel burn
  (roughly 2x the old arcade rates — plan fuel stops).
- Coolant model: waste-heat share vs radiator rejection, thermostat at
  ~88 °C, overheat past 118 °C cooks the block (~9 dmg/min,
  `vehicle.overheated` event). Damage clogs rejection up to 50%.
- Fallbacks: legacy path for data without displacement (validator warns
  `legacy-engine`), electric path for `fuel_type="electric"` motors.
- `vehicle_engine.py` keeps its API (`engine_spec`, `power_output_kw`,
  `fuel_rate_l_per_h`) on simulated figures + sim extras.

## Engine internals (5 new part kinds)

- `starter` (`cranking_kw` — weak starters refuse to crank),
  `crankshaft` (stroke override, piston-speed redline, friction),
  `injectors` (efficiency + `flow_cc_min` delivery ceiling → capped
  builds report `fuel_limited`), `pistons` (compression, thermal bonus,
  friction), `radiator` (`rejection_kw`, `coolant_l`; omitted capacity
  auto-sizes so stock never overheats).
- Generic fitment throughout (`fits_engine` / `fits_family` / mounts):
  volvo stock set (neutral, full assembly on the 2012 FH), volvo R-Sport
  OEM line (D17A-whitelist-only — 2020 flagship makes 464 kW / 3072 Nm),
  TorqueWorks universal aftermarket set for the mod shop.
- All 14 engines retuned to physics inputs (fleet lands within ~10% of
  old ratings; fuel burn honest). 2012 FH: 376.5 kW / 2381 Nm (+12%
  turbo = 421.7); sim sedan 2.0L: 100 kW.

## Integration

- `vehicle.start` starter gate, per-tick coolant integration (sub-stepped,
  stable at any dt), overheat damage + `vehicle.overheated` bus topic,
  `rpm` / `coolant_temp_c` / `coolant_state` / `engine_source` /
  `bsfc_gpkwh` on `vehicle.get`, new `vehicle.engine_info` command
  (ratings + 12-point torque curve + cooling + starter + fitted parts).
- `Vehicle.coolant_temp_c` persisted in `vehicle_sim` saves.
- Validator: new blocks/attrs in `KNOWN_ATTRS`, `legacy-engine` warnings
  for hardcoded ratings without displacement. Tree validates clean.

## Tests / docs

- 32 new tests in `game/core/tests/test_engine_sim.py` (combustion math,
  RPM derivation, sub-part effects, thermal, registry, tick integration);
  existing part/sim tests re-pinned to simulated figures. 304 pass in
  `game/core/tests` (+ `tests/` player-manager; torsion failures are a
  pre-existing missing module in this env).
- New `docs/engine_sim.md`; `vehicle_parts.md` (internals section),
  `vehicle_sim.md` (tick model), `vehicle_authoring.md` updated.
- Dyno (`tools/vehicle_dyno.py --smoke`) verified end to end, no changes
  needed (everything flows through `vehicle.*` commands).
