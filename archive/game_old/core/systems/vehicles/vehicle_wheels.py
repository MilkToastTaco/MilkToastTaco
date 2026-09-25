"""Vehicle wheels helper (v1: count + radius holder)."""

from __future__ import annotations

from typing import Any, Dict


def wheels_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the <wheels> spec block."""
    raw = def_dict.get("wheels", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        count = max(1, int(float(raw.get("count", 4))))
    except (TypeError, ValueError):
        count = 4
    try:
        radius = max(0.1, float(raw.get("radius_m", 0.33)))
    except (TypeError, ValueError):
        radius = 0.33
    return {"count": count, "radius_m": radius}


__all__ = ["wheels_spec"]
