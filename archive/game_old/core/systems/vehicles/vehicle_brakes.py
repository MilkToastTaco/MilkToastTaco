"""Vehicle brakes helper (v1: ABS/bias holders; per-wheel temps later)."""

from __future__ import annotations

from typing import Any, Dict


def brakes_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the brakes spec (abs on/off, front bias)."""
    raw = def_dict.get("brakes", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        bias = max(0.0, min(1.0, float(raw.get("bias_front", 0.6))))
    except (TypeError, ValueError):
        bias = 0.6
    return {"abs": bool(raw.get("abs", True)), "bias_front": bias}


__all__ = ["brakes_spec"]
