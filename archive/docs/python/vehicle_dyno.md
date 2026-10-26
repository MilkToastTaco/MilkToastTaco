# Vehicle Dyno (`tools/vehicle_dyno.py` + `tools/vehicle_dyno.html`)

pywebview + HTML test rig for the vehicle system. No 3D, no rendering —
just the real sim through the real wiring, with a tachometer and sliders
instead of a terminal.

## Run

- `python tools/vehicle_dyno.py` — desktop dyno window (needs
  `pip install -e '.[xmb]'` for pywebview)
- `python tools/vehicle_dyno.py --debug` — same, with DevTools open
- `python tools/vehicle_dyno.py --smoke` — headless check: list_defs,
  spawn, start, throttle 0.8, tick, get, validate, despawn (+ HTML present)
- `python tools/vehicle_dyno.py --list` — print the defs table

## Window layout

- **Garage** (left): every def via `vehicle.list_defs`, with search +
  family filter (via `vehicle.list_families`). Click a row to put that
  vehicle on the rollers (old mule is despawned, engine auto-started).
- **Dyno cell** (middle): SVG tachometer with redline zone + digital RPM
  (est), torque / power readouts, a real **throttle slider**, Start/Stop,
  Brake tap, Refuel, Repair, Despawn, auto-tick toggle, Boost / Speed /
  Fuel bars, spec + state lines, and a **parts card** (fitted engine +
  turbo specs via `vehicle.part_info`, plus what fits via
  `vehicle.compatible_parts`).
- **Right column**: live vehicles (`vehicle.list`, click to inspect),
  **bus feed** (`bus.history` polling `vehicle.**`: spawned, fuel_empty,
  damaged, … — if this stays dark while you drive the mule, the bus
  wiring is broken), and the **validator** (`vehicle.validate` with
  error/warning counts + first issues).
- **Console strip** (bottom): run any command as `name` + JSON args
  (e.g. `vehicle.get` + `{"instance_id": "…"}`) through the same bridge.

## How it ticks

The frontend polls every 250ms: `vehicle.tick` dt=0.25 (only while the
mule's engine runs and auto-tick is on — the "rolling road"), then
`vehicle.get` to re-render. Live list refreshes every 2s, bus feed every
1s. Backend shape mirrors `dashboard_v2` (`VehicleDynoAPI.call_command`
via `game.core.renderer.bridge`, `run()` with `as_uri()`).

## The golden rule

The tool never imports `vehicle_system` internals and never reads XML.
RPM math uses the engine part's idle/redline from `vehicle.part_info`
(Python `dyno_numbers()` and its JS mirror `dynoNumbers()` — keep in
sync); torque/power/boost/speed/fuel come straight from `vehicle.get`.
A blank panel = a real loading/bus problem. Confirm with Validate and
`--smoke` for CI.
