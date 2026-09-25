"""Vehicle steering helper (v1: ratio holder; ackermann geometry later)."""

from __future__ import annotations

from typing import Any, Dict


def steering_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the steering spec (ratio only in v1)."""
    raw = def_dict.get("steering", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    try:
        ratio = max(1.0, float(raw.get("ratio", 15.0)))
    except (TypeError, ValueError):
        ratio = 15.0
    return {"ratio": ratio}


__all__ = ["steering_spec"]
