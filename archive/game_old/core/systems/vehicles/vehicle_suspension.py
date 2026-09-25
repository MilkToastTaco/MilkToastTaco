"""Vehicle suspension helper (v1: type holder, geometry/travel later)."""

from __future__ import annotations

from typing import Any, Dict


def suspension_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the suspension spec (defaults to a generic setup)."""
    raw = def_dict.get("suspension", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    return {"type": str(raw.get("type", "generic") or "generic")}


__all__ = ["suspension_spec"]
