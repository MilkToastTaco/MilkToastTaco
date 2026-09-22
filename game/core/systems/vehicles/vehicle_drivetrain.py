"""Vehicle drivetrain helper (v1: layout + efficiency factor)."""

from __future__ import annotations

from typing import Any, Dict


def drivetrain_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <drivetrain> spec block (layout, efficiency)."""
    raw = def_dict.get("drivetrain", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        eff = max(0.1, min(1.0, float(raw.get("efficiency", 0.9))))
    except (TypeError, ValueError):
        eff = 0.9
    return {"layout": str(raw.get("layout", "fwd") or "fwd"), "efficiency": eff}


__all__ = ["drivetrain_spec"]
