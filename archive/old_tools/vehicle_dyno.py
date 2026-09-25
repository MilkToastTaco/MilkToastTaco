"""MTT Vehicle Dyno — pywebview + HTML dyno for the vehicle system.

Run with:
    python tools/vehicle_dyno.py          # launch the desktop dyno window
    python tools/vehicle_dyno.py --debug  # same, with Edge DevTools open
    python tools/vehicle_dyno.py --smoke  # headless bus check (no window)
    python tools/vehicle_dyno.py --list   # print defs table (no window)

What it is: a troubleshooting rig for the vehicle sim. Browse every def
from data/vehicles/, spawn live vehicles, and run one on the "dyno" —
drag the throttle slider with no 3D/rendering and watch the tachometer,
torque/power readouts, boost bar and fuel gauge move.

Golden rule: this tool NEVER imports vehicle_system internals or reads
XML directly. Every number on screen arrives via the command bus layer
(game.core.command_registry.execute, i.e. the same ``vehicle.*`` commands
dashboards use) plus bus events (``bus.history`` polling for vehicle.**
in the frontend, ``game.core.bus.subscribe`` in headless mode). If the
dyno shows it, the command bus served it — so a blank panel means a real
wiring/loading problem, not a tool bug. That makes it useful for:
- verifying vehicle defs actually load (list_defs count vs files on disk)
- verifying spawn/start/input/tick/get round-trip through the ECS/bus sim
- catching validator issues (vehicle.validate) and part ref problems
  (vehicle.part_info / vehicle.compatible_parts)
- watching live vehicle.* bus events (spawned/fuel_empty/damaged/...)

Dyno math (honest estimates, labelled as such): the sim is arcade (no
per-cycle crank model yet), so RPM is estimated from the fitted engine
part's idle/redline (queried via vehicle.part_info, NOT from XML) as
idle + throttle * (redline - idle) while running. Torque/power out are
rated figures (vehicle.get, boost already applied) scaled by throttle,
matching engine_spec.power_output_kw semantics. Boost bar normalises
power_boost_pct (50% boost = full bar).

Layout mirrors game/core/renderer/dashboard_v2/ (CommandBridgeMixin +
static HTML + run() with as_uri), but lives under tools/ and is all
about vehicles: tools/vehicle_dyno.py (this backend) +
tools/vehicle_dyno.html (the frontend, single file, no CDN).
"""

from __future__ import annotations

import sys
from pathlib import Path

# Repo root on sys.path so `import game.core...` works from tools/.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from typing import Any, Dict, Optional, Tuple

from game.core.command_registry import autodiscover, execute
from game.core.bus import Event, subscribe

# Frontend lives next to this backend (single file, offline-safe, no CDN).
HTML_PATH = Path(__file__).resolve().parent / "vehicle_dyno.html"


def get_dyno_html_path() -> str:
    """Absolute path to tools/vehicle_dyno.html."""
    return str(HTML_PATH.resolve())


# ---------------------------------------------------------------------------
# Bus-only access layer (the whole point of the tool).
# ---------------------------------------------------------------------------

def bus_call(cmd: str, *args, **kwargs) -> Tuple[bool, Any]:
    """Run one registered command; (ok, payload-or-message), never raises."""
    try:
        res = execute(cmd, *args, **kwargs)
    except Exception as e:  # execute() shouldn't raise, but be safe
        return (False, f"{cmd} raised: {e}")
    if not isinstance(res, dict):
        return (False, f"{cmd} returned non-dict")
    if res.get("status") == "success":
        # Most vehicle.* commands return their payload at top level
        # (e.g. {"status": ok, "defs": [...]}); hand that back minus status.
        payload = {k: v for k, v in res.items() if k not in ("status", "command")}
        if set(payload) == {"result"}:
            return (True, payload["result"])
        if not payload:
            return (True, res)
        return (True, payload)
    return (False, res.get("message", str(res)))


def fetch_defs() -> Tuple[bool, Any]:
    """All drivable defs via vehicle.list_defs (bus, not XML)."""
    return bus_call("vehicle.list_defs")


def fetch_live() -> Tuple[bool, Any]:
    """All live vehicles via vehicle.list (bus, not internals)."""
    return bus_call("vehicle.list")


def fetch_get(instance_id: str) -> Tuple[bool, Any]:
    """One live vehicle view via vehicle.get."""
    return bus_call("vehicle.get", instance_id=instance_id)


def fetch_part_info(part_key: str) -> Optional[Dict[str, Any]]:
    """Part spec dict via vehicle.part_info (None when unknown)."""
    ok, payload = bus_call("vehicle.part_info", part=part_key)
    if not ok or not isinstance(payload, dict):
        return None
    part = payload.get("part", payload)
    return part if isinstance(part, dict) else None


def run_validator() -> Tuple[bool, Any]:
    """Whole data tree check via vehicle.validate (always status success)."""
    return bus_call("vehicle.validate")


# ---------------------------------------------------------------------------
# Dyno math — pure function over command-bus payloads (testable, no I/O).
# The HTML frontend mirrors this in JS (see vehicle_dyno.html); keep the
# two in sync: rpm = idle + throttle*(redline-idle) while running.
# ---------------------------------------------------------------------------

def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def dyno_numbers(live: Dict[str, Any],
                 engine_spec: Optional[Dict[str, Any]] = None) -> Dict[str, float]:
    """Derive dyno readouts from a vehicle.get view + engine part spec.

    live: the {"vehicle": {...}} payload's inner dict (or the view itself).
    engine_spec: the part_info "spec" dict (idle_rpm/redline_rpm) or None.
    Returns rpm, torque_out_nm, power_out_kw, boost_pct, throttle, running.
    """
    v = live.get("vehicle", live) if isinstance(live, dict) else {}
    if not isinstance(v, dict):
        v = {}
    spec = engine_spec if isinstance(engine_spec, dict) else {}
    throttle = max(0.0, min(1.0, _f(v.get("throttle", 0.0))))
    running = bool(v.get("engine_on", False))
    idle = _f(spec.get("idle_rpm", 800.0), 800.0) or 800.0
    redline = _f(spec.get("redline_rpm", 6000.0), 6000.0)
    if redline < idle + 100:
        redline = idle + 100
    rpm = (idle + throttle * (redline - idle)) if running else 0.0
    rated_torque = _f(v.get("torque_nm", 0.0))  # boost already applied by sim
    rated_power = _f(v.get("power_kw", 0.0))
    return {
        "rpm": rpm,
        "idle_rpm": idle,
        "redline_rpm": redline,
        "torque_out_nm": rated_torque * throttle if running else 0.0,
        "rated_torque_nm": rated_torque,
        "power_out_kw": rated_power * throttle if running else 0.0,
        "rated_power_kw": rated_power,
        "boost_pct": max(0.0, _f(v.get("power_boost_pct", 0.0))),
        "throttle": throttle,
        "brake": max(0.0, min(1.0, _f(v.get("brake", 0.0)))),
        "speed_kmh": _f(v.get("speed_kmh", 0.0)),
        "fuel_pct": _f(v.get("fuel_pct", 0.0)),
        "fuel_l": _f(v.get("fuel_l", 0.0)),
        "gear": _f(v.get("gear", 1), 1.0),
        "condition": _f(v.get("condition", 100.0), 100.0),
        "running": 1.0 if running else 0.0,
    }


def bar_text(frac: float, width: int = 20) -> str:
    """Text fallback bar for --smoke logs: [######------] 62% (cp1252-safe)."""
    try:
        f = max(0.0, min(1.0, float(frac)))
    except (TypeError, ValueError):
        f = 0.0
    fill = int(round(f * width))
    return "[" + "#" * fill + "-" * (width - fill) + f"] {f * 100:.0f}%"


# ---------------------------------------------------------------------------
# Headless modes (CI / quick troubleshooting without a window).
# ---------------------------------------------------------------------------

def smoke_test() -> int:
    """Spawn -> start -> throttle -> tick -> get -> validate -> cleanup."""
    autodiscover(force=True)
    print("== vehicle dyno smoke (all via vehicle.* commands) ==")
    ok, defs = fetch_defs()
    if not ok:
        print(f"FAIL list_defs: {defs}")
        return 1
    rows = defs.get("defs", []) if isinstance(defs, dict) else []
    print(f"defs: {len(rows)} loaded")
    if not rows:
        print("FAIL: zero defs — check data/vehicles/ + vehicle.validate")
        return 1
    first = rows[0]["id"]
    ok, spawned = bus_call("vehicle.spawn", def_id=first)
    if not ok:
        print(f"FAIL spawn {first}: {spawned}")
        return 1
    iid = spawned["vehicle"]["instance_id"]
    print(f"spawned {first} as {iid}")
    ok, msg = bus_call("vehicle.start", instance_id=iid)
    print(f"start: {'ok' if ok else 'FAIL ' + str(msg)}")
    if not ok:
        bus_call("vehicle.despawn", instance_id=iid)
        return 1
    bus_call("vehicle.input", instance_id=iid, throttle=0.8)
    bus_call("vehicle.tick", dt=1.0)
    ok, got = fetch_get(iid)
    if not ok:
        print(f"FAIL get: {got}")
        bus_call("vehicle.despawn", instance_id=iid)
        return 1
    view = got.get("vehicle", {})
    eng_part = next((d.get("engine_part") for d in rows if d["id"] == first), None)
    info = fetch_part_info(eng_part) if eng_part else None
    spec = info.get("spec", {}) if info and isinstance(info.get("spec"), dict) else {}
    nums = dyno_numbers(view, spec)
    print(f"throttle={nums['throttle']:.2f} rpm={nums['rpm']:.0f} "
          f"torque={nums['torque_out_nm']:.0f}Nm power={nums['power_out_kw']:.1f}kW "
          f"boost={nums['boost_pct']:.0f}% speed={nums['speed_kmh']:.1f}km/h "
          f"fuel={nums['fuel_pct']:.1f}%")
    print(f"bars throttle {bar_text(nums['throttle'])} boost {bar_text(nums['boost_pct'] / 50.0)}")
    ok, rep = run_validator()
    if ok:
        print(f"validate: clean={rep.get('clean')} errors={rep.get('error_count')} "
              f"warnings={rep.get('warning_count')} vehicles={rep.get('vehicles')}")
    else:
        print(f"validate FAIL: {rep}")
    bus_call("vehicle.despawn", instance_id=iid)
    if not HTML_PATH.exists():
        print("WARN: tools/vehicle_dyno.html missing — window mode will fail")
        return 1
    print("despawned dyno mule. SMOKE OK")
    return 0


def list_defs_text() -> int:
    """Print defs table to stdout (no window)."""
    autodiscover(force=True)
    ok, payload = fetch_defs()
    if not ok:
        print(f"list_defs failed: {payload}")
        return 1
    rows = payload.get("defs", [])
    print(f"{'ID':<22} {'YR':<6} {'FAMILY':<16} {'kW':>7} {'TOP':>7} FUEL")
    for d in rows:
        print(f"{d.get('id',''):<22} {str(d.get('year') or '-'):<6} "
              f"{str(d.get('family') or '-'):<16} {float(d.get('power_kw') or 0):>7.1f} "
              f"{float(d.get('top_speed_kmh') or 0):>7.1f} {d.get('fuel_capacity','?')}"
              f"{d.get('fuel_unit','L')}")
    print(f"({len(rows)} defs)")
    return 0


# ---------------------------------------------------------------------------
# pywebview API — exposed to tools/vehicle_dyno.html as pywebview.api.*.
# Same bridge shape as dashboard_v2 (call_command/call_function/list_commands
# via game.core.renderer.bridge) so the frontend needs no special casing.
# ---------------------------------------------------------------------------

class VehicleDynoAPI:
    """Python backend for the dyno frontend (pywebview JS bridge)."""

    def call_command(self, name: str, args=None):
        """Dispatch any registered command (vehicle.*, bus.*, ...)."""
        from game.core.renderer.bridge import bridge_call_command as _bcc

        return _bcc(name, args)

    def call_function(self, function_id, args=None):
        """Alias for call_command (list-wrapped ids supported)."""
        from game.core.renderer.bridge import CommandBridgeMixin as _CBM

        return _CBM.call_function(self, function_id, args)

    def list_commands(self, category=None, refresh: bool = False):
        """List registered commands (the dyno console uses this)."""
        from game.core.renderer.bridge import bridge_list_commands as _blc

        return _blc(category, refresh=refresh)

    def get_commands(self, category=None, refresh: bool = False):
        """Alias for list_commands."""
        return self.list_commands(category, refresh=refresh)

    def quit_dashboard(self):
        """Close the dyno window (Quit button)."""
        try:
            import webview

            if webview.windows:
                for w in list(webview.windows):
                    try:
                        w.destroy()
                    except Exception:
                        pass
        except Exception:
            pass
        return {"status": "success", "message": "vehicle dyno quit"}


def run(debug: bool | None = None):
    """Start the dyno desktop window (DevTools hidden unless --debug)."""
    try:
        import webview
    except ImportError:
        print(
            "Error: pywebview is not installed.\n"
            "Install it with: pip install -e '.[xmb]'  or  pip install pywebview\n"
            "Headless checks still work: python tools/vehicle_dyno.py --smoke",
            file=sys.stderr,
        )
        sys.exit(1)

    if debug is None:
        import os

        debug = "--debug" in sys.argv or os.environ.get("MTT_DEBUG") == "1"
    else:
        debug = bool(debug)

    html_path = get_dyno_html_path()
    if not Path(html_path).exists():
        print(f"Vehicle dyno HTML not found at {html_path}", file=sys.stderr)
        sys.exit(1)

    autodiscover(force=True)
    api = VehicleDynoAPI()
    # as_uri() handles spaces/encoding per RFC 8089 (same as xmb.py).
    webview.create_window(
        title="MTT Vehicle Dyno",
        url=Path(html_path).resolve().as_uri(),
        js_api=api,
        min_size=(1280, 800),
    )
    webview.start(debug=debug)


def main() -> int:
    """CLI entry: --smoke / --list headless, otherwise launch the window."""
    if "--smoke" in sys.argv[1:]:
        return smoke_test()
    if "--list" in sys.argv[1:]:
        return list_defs_text()
    run()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
