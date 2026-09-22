"""Vehicle engine helper — pure functions over the <engine> spec block.

v1 keeps it simple: rated power + linear throttle response + fuel rate.
Torque curves / turbo / temperature come later without changing these names.
"""

from __future__ import annotations

from typing import Any, Dict


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def engine_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the engine spec from a loaded def dict (with fallbacks)."""
    eng = def_dict.get("engine", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(eng, dict):
        eng = {}
    return {
        "power_kw": max(0.0, _f(eng.get("power_kw", 80.0), 80.0)),
        "idle_rpm": max(0.0, _f(eng.get("idle_rpm", 800.0), 800.0)),
        "redline_rpm": max(1000.0, _f(eng.get("redline_rpm", 6000.0), 6000.0)),
        "fuel_per_hour_full": max(0.0, _f(eng.get("fuel_per_hour_full", 10.0), 10.0)),
    }


def power_output_kw(def_dict: Dict[str, Any], throttle: float, engine_on: bool) -> float:
    """Usable power in kW: rated * clamped throttle, 0 when off."""
    if not engine_on:
        return 0.0
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 0.0
    return engine_spec(def_dict)["power_kw"] * t


def fuel_rate_l_per_h(def_dict: Dict[str, Any], throttle: float, engine_on: bool) -> float:
    """Fuel burn in L/h: idle trickle + full-load rate * throttle."""
    if not engine_on:
        return 0.0
    spec = engine_spec(def_dict)
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 0.0
    idle = spec["fuel_per_hour_full"] * 0.05  # idling sips ~5% of full load
    return idle + spec["fuel_per_hour_full"] * t


__all__ = ["engine_spec", "power_output_kw", "fuel_rate_l_per_h"]
