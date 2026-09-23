# Engine simulator

Ratings are computed, not stored. No engine file (and no vehicle file)
states `power_kw`, `torque_nm` or `fuel_per_hour_full` anymore — the
simulator in `game/core/systems/vehicles/vehicle_engine_sim.py` derives
every figure from physical inputs plus the fitted sub-component parts.
One engine, many builds: swap the crank, injectors, pistons, starter or
radiator and the RPM, torque, power, fuel burn and coolant load all move.

## Inputs

On the `<engine>` spec (part file or inline — inline wins):

| attr | meaning | default |
|---|---|---|
| `displacement_cc` / `cylinders` | swept volume, pot count | — (required; without it the legacy fallback applies) |
| `compression_ratio` | static compression (+ `compression_delta` from pistons) | 10.0 |
| `fuel_type` | `petrol` / `diesel` (`electric` = motor path, no combustion) | petrol |
| `boost_ratio` | stock forced-induction pressure ratio (1.0 = NA). This is the engine's *designed* boost; a bolt-on turbo part adds its arcade % on top via `vehicle_turbo.py` | 1.0 |
| `volumetric_efficiency` | breathing tuning multiplier | 1.0 |
| `bore_mm` / `stroke_mm` | geometry (stroke feeds the redline calc; omit it and the bore-square estimate applies) | estimated |
| `idle_rpm` / `redline_rpm` | explicit ratings — **override** the derivation when stated (valvetrain-limited engines: pushrod V8s, old A-series, revvy light diesels) | derived |

Sub-component part blocks on the vehicle (all optional — absent means
"stock built-in", so old vehicles simulate untouched):

| block | attrs | effect |
|---|---|---|
| `crankshaft` | `stroke_mm`, `max_piston_speed_mps`, `friction_pct`, `weight_kg` | redline via piston speed, stroke override, mechanical loss |
| `pistons` | `compression_delta`, `thermal_bonus_pct`, `friction_pct` | compression, combustion efficiency, loss |
| `injectors` | `flow_cc_min`, `efficiency_bonus_pct` | atomization (BTE) + delivery ceiling (undersized injectors cap power — `fuel_limited`) |
| `starter` | `cranking_kw` | start gate: needs ~0.45 kW/L (diesel) / 0.28 (petrol); weak starters refuse to crank |
| `radiator` | `rejection_kw`, `coolant_l` | heat rejection + thermal mass; omit `rejection_kw` and stock auto-sizes (1.35x own load) so stock never overheats |

All five fit engines through the generic system (`fits_engine` /
`fits_family` whitelists, `mount="..."` standards, `compatible_parts()`),
exactly like turbos. See `docs/vehicle_parts.md`.

## Model (v1, 4-stroke Otto/Diesel)

1. **Efficiency**: ideal Otto `1 - r^(1-gamma)` from compression ratio,
   times a per-fuel real-cycle factor (→ ~0.42 BTE diesel, ~0.33 petrol),
   times injector/piston bonuses, minus crank+piston friction.
2. **Torque**: air per cycle = displacement × 1.2 kg/m³ × VE (base ×
   boost × tuning); fuel = air / (AFR × lambda); BMEP = energy × BTE;
   `T = BMEP × V / (4π)`. VE droops quadratically past peak-torque rpm
   (hard on diesels, gentle on VVT petrols); friction MEP rises with rpm.
3. **Power**: `P = T × N / 9549` at rated rpm (0.80 × redline diesel,
   0.90 petrol). Full torque curve available (`torque_curve()`, 12 points
   in `vehicle.engine_info`).
4. **RPM**: redline = `MPS × 30000 / stroke_mm` (10 m/s truck diesel,
   21 m/s petrol, crank overrides); idle derives from fuel + cylinder
   count (thumpers idle high).
5. **Fuel**: BSFC = `3.6e9 / (BTE × LHV)` g/kWh (~195 diesel, ~250 petrol
   — honest numbers, roughly 2x the old arcade rates); burn = idle
   trickle + full-load × throttle, plus turbo thirst. **Fuel burn is real
   now — plan fuel stops.**
6. **Coolant**: waste heat = fuel thermal − brake power, 32% to coolant;
   thermostat holds ~88 °C; equilibrium past 118 °C cooks the block
   (~9 damage/min, `vehicle.overheated` bus event). Damage clogs
   rejection up to 50%.

## Fallbacks

- **Legacy**: engine block without `displacement_cc` uses stated
  `power_kw`/`torque_nm`/`fuel_per_hour_full` (validator warns
  `legacy-engine` — retune with physics inputs).
- **Electric**: `fuel_type="electric"` reports stated motor ratings, no
  combustion, no coolant load.

## Inspecting

- `vehicle.engine_info def_id="2012_volvo_fh"` — ratings, curve, cooling,
  starter verdict, fitted sub-parts (+ live rpm/temp for instances).
- Dyno (`tools/vehicle_dyno.py`): tach redline, torque/power and fuel
  all flow from the sim; `vehicle.get` carries `rpm`, `coolant_temp_c`,
  `coolant_state`, `engine_source`, `bsfc_gpkwh`.
