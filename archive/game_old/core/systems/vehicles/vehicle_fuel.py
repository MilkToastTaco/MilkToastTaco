"""Vehicle fuel helper — tank capacity/type + consume/refuel math."""

from __future__ import annotations

from typing import Any, Dict


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def fuel_unit_for(fuel_type: Any) -> str:
    """Display/parse unit for a fuel type ("electric" -> "kWh", else "L")."""
    if str(fuel_type or "").strip().lower() == "electric":
        return "kWh"
    return "L"


def is_electric(fuel_type: Any) -> bool:
    """True when the fuel type stores energy as charge, not liquid."""
    return fuel_unit_for(fuel_type) == "kWh"


def fuel_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <fuel> spec block (capacity, unit, type, usage).

    Electrics prefer capacity_kwh / usage_kwh_per_100km but fall back to
    the legacy capacity_l / usage_l_per_100km attributes (interpreted as
    kWh) so old data files keep parsing.
    """
    fuel = def_dict.get("fuel", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(fuel, dict):
        fuel = {}
    fuel_type = str(fuel.get("type", "petrol") or "petrol")
    unit = fuel_unit_for(fuel_type)
    if is_electric(fuel_type):
        if "capacity_kwh" in fuel:
            capacity = _f(fuel.get("capacity_kwh"), 50.0)
        else:
            capacity = _f(fuel.get("capacity_l"), 50.0)
        if "usage_kwh_per_100km" in fuel:
            usage = _f(fuel.get("usage_kwh_per_100km"), 8.0)
        else:
            usage = _f(fuel.get("usage_l_per_100km"), 8.0)
    else:
        capacity = _f(fuel.get("capacity_l"), 50.0)
        usage = _f(fuel.get("usage_l_per_100km"), 8.0)
    return {
        "capacity": max(0.0, capacity),
        "unit": unit,
        "type": fuel_type,
        "usage_per_100km": max(0.0, usage),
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


__all__ = ["fuel_spec", "fuel_unit_for", "is_electric", "consume", "refuel", "fuel_pct", "is_starved"]
