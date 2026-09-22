"""Vehicle engine helper — pure functions over the <engine> spec block.

The spec usually arrives via a part reference (``<engine part="volvo/D13B" />``
resolved by the vehicle loader against data/vehicle_parts/); inline attrs
work the same and override the part. Power + linear throttle response drive
the sim; displacement/compression/torque/HP are carried for dashboards and
the future mod shop. Torque curves / turbo / temperature come later without
changing these names.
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
    power_kw = max(0.0, _f(eng.get("power_kw", 80.0), 80.0))
    return {
        "power_kw": power_kw,
        "power_hp": power_kw * 1.35962,  # metric horsepower, derived
        "torque_nm": max(0.0, _f(eng.get("torque_nm", 0.0), 0.0)),
        "displacement_cc": max(0.0, _f(eng.get("displacement_cc", 0.0), 0.0)),
        "cylinders": max(0, int(_f(eng.get("cylinders", 0), 0))),
        "compression_ratio": max(0.0, _f(eng.get("compression_ratio", 0.0), 0.0)),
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


def fuel_rate_l_per_h(def_dict: Dict[str, Any], throttle: float, engine_on: bool,
                      fuel_penalty_pct: float = 0.0) -> float:
    """Fuel burn in L/h: idle trickle + full-load rate * throttle.

    fuel_penalty_pct (turbo thirst, 0 = NA) scales the whole rate.
    """
    if not engine_on:
        return 0.0
    spec = engine_spec(def_dict)
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 0.0
    try:
        penalty = max(0.0, float(fuel_penalty_pct))
    except (TypeError, ValueError):
        penalty = 0.0
    idle = spec["fuel_per_hour_full"] * 0.05  # idling sips ~5% of full load
    return (idle + spec["fuel_per_hour_full"] * t) * (1.0 + penalty / 100.0)


__all__ = ["engine_spec", "power_output_kw", "fuel_rate_l_per_h"]
