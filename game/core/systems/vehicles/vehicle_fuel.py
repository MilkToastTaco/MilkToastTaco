"""Vehicle fuel helper — tank capacity/type + consume/refuel math."""

from __future__ import annotations

from typing import Any, Dict


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def fuel_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <fuel> spec block (capacity_l, type, usage)."""
    fuel = def_dict.get("fuel", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(fuel, dict):
        fuel = {}
    return {
        "capacity_l": max(0.0, _f(fuel.get("capacity_l", 50.0), 50.0)),
        "type": str(fuel.get("type", "petrol") or "petrol"),
        "usage_l_per_100km": max(0.0, _f(fuel.get("usage_l_per_100km", 8.0), 8.0)),
    }


def consume(fuel_l: float, rate_l_per_h: float, dt_s: float) -> float:
    """Burn fuel for dt seconds; never goes below 0."""
    try:
        dt = max(0.0, float(dt_s))
        rate = max(0.0, float(rate_l_per_h))
    except (TypeError, ValueError):
        return max(0.0, _f(fuel_l, 0.0))
    return max(0.0, _f(fuel_l, 0.0) - rate * dt / 3600.0)


def refuel(fuel_l: float, amount_l: float, capacity_l: float) -> float:
    """Add fuel, clamped to [0, capacity]. Negative amounts are ignored."""
    try:
        amount = max(0.0, float(amount_l))
        cap = max(0.0, float(capacity_l))
    except (TypeError, ValueError):
        return max(0.0, _f(fuel_l, 0.0))
    return max(0.0, min(cap, _f(fuel_l, 0.0) + amount))


def fuel_pct(fuel_l: float, capacity_l: float) -> float:
    """Tank level as 0..100 (0 when capacity is 0)."""
    try:
        cap = float(capacity_l)
    except (TypeError, ValueError):
        return 0.0
    if cap <= 0:
        return 0.0
    return max(0.0, min(100.0, _f(fuel_l, 0.0) / cap * 100.0))


def is_starved(fuel_l: float) -> bool:
    """True when the tank is empty (engine cannot run)."""
    return _f(fuel_l, 0.0) <= 0.0


__all__ = ["fuel_spec", "consume", "refuel", "fuel_pct", "is_starved"]
