"""Vehicle tires helper (v1: kind + grip factor holder).

Per-surface grip (mud/snow/wet) and wear/temperature/pressure come later.
"""

from __future__ import annotations

from typing import Any, Dict


def tires_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the <tires> spec block."""
    raw = def_dict.get("tires", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        grip = max(0.1, min(2.0, float(raw.get("grip", 1.0))))
    except (TypeError, ValueError):
        grip = 1.0
    return {"kind": str(raw.get("kind", "road") or "road"), "grip": grip}


__all__ = ["tires_spec"]
