"""Vehicle electrical helper (v1: battery/voltage holder; ECU/lights later)."""

from __future__ import annotations

from typing import Any, Dict


def electrical_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the electrical spec (battery capacity + voltage)."""
    raw = def_dict.get("electrical", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        battery = max(0.0, float(raw.get("battery_ah", 60.0)))
    except (TypeError, ValueError):
        battery = 60.0
    try:
        voltage = max(0.0, float(raw.get("voltage", 12.0)))
    except (TypeError, ValueError):
        voltage = 12.0
    return {"battery_ah": battery, "voltage": voltage}


__all__ = ["electrical_spec"]
