"""Vehicle transmission helper (v1: spec holder + gear estimate).

Real shift logic / clutch / torque-converter sim comes later; v1 only needs
the gearbox type + a plausible current gear for dashboards.
"""

from __future__ import annotations

from typing import Any, Dict


def transmission_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <transmission> spec block."""
    raw = def_dict.get("transmission", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        gears = max(1, int(float(raw.get("gears", 6))))
    except (TypeError, ValueError):
        gears = 6
    return {"type": str(raw.get("type", "automatic") or "automatic"), "gears": gears}


def estimate_gear(speed_ms: Any, def_dict: Dict[str, Any], top_speed_ms: float = 0.0) -> int:
    """Rough gear from speed fraction (1..gears, 1 at standstill)."""
    spec = transmission_spec(def_dict)
    try:
        v = max(0.0, float(speed_ms))
        top = float(top_speed_ms) or 1.0
    except (TypeError, ValueError):
        return 1
    frac = max(0.0, min(1.0, v / max(top, 0.001)))
    return max(1, min(spec["gears"], 1 + int(frac * spec["gears"])))


__all__ = ["transmission_spec", "estimate_gear"]
