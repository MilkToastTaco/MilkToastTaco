"""Vehicle turbo/supercharger helper — boosters with fitment.

A fitted turbo scales the engine's rated power/torque (percentage boosts
from the part spec) and adds a fuel-burn penalty. v1 arcade mapping: the
power boost scales acceleration in tick() via physics.step(power_scale),
the fuel penalty scales the burn rate; top speed is unchanged (drag-limited).

Fitment itself lives in vehicle_parts.is_compatible() (fits_engine /
fits_family whitelists); the vehicle loader enforces it at load time, so by
tick time the fitted turbo always fits. Helpers here take a loaded def dict.
"""

from __future__ import annotations

from typing import Any, Dict


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def turbo_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <turbo> spec block (zeros/None when no turbo fitted)."""
    raw = def_dict.get("turbo", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    return {
        "kind": str(raw.get("kind", "turbo") or "turbo"),
        "power_boost_pct": max(0.0, _f(raw.get("power_boost_pct", 0.0), 0.0)),
        "torque_boost_pct": max(0.0, _f(raw.get("torque_boost_pct", 0.0), 0.0)),
        "fuel_penalty_pct": max(0.0, _f(raw.get("fuel_penalty_pct", 0.0), 0.0)),
        "redline_shift_rpm": max(0.0, _f(raw.get("redline_shift_rpm", 0.0), 0.0)),
    }


def has_turbo(def_dict: Dict[str, Any]) -> bool:
    """True when a turbo/supercharger part (or inline boost) is fitted."""
    if not isinstance(def_dict, dict):
        return False
    if def_dict.get("turbo_part"):
        return True
    spec = turbo_spec(def_dict)
    return spec["power_boost_pct"] > 0 or spec["torque_boost_pct"] > 0


def power_scale(def_dict: Dict[str, Any]) -> float:
    """Acceleration multiplier from the power boost (1.0 = naturally aspirated)."""
    return 1.0 + turbo_spec(def_dict)["power_boost_pct"] / 100.0


def fuel_penalty_pct(def_dict: Dict[str, Any]) -> float:
    """Extra fuel-burn percent from forcing more air (and fun) in."""
    return turbo_spec(def_dict)["fuel_penalty_pct"]


def effective_power_kw(def_dict: Dict[str, Any]) -> float:
    """Rated engine power after the boost (dashboards + tests)."""
    from .vehicle_engine import engine_spec
    return engine_spec(def_dict)["power_kw"] * power_scale(def_dict)


def effective_torque_nm(def_dict: Dict[str, Any]) -> float:
    """Rated engine torque after the boost."""
    from .vehicle_engine import engine_spec
    base = engine_spec(def_dict)["torque_nm"]
    return base * (1.0 + turbo_spec(def_dict)["torque_boost_pct"] / 100.0)


__all__ = [
    "turbo_spec", "has_turbo", "power_scale", "fuel_penalty_pct",
    "effective_power_kw", "effective_torque_nm",
]
