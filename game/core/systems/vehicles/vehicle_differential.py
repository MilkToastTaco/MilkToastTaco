"""Vehicle differential helper (v1: type holder, detailed LSD/locker later)."""

from __future__ import annotations

from typing import Any, Dict


def differential_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Extract the differential spec (defaults to open diff)."""
    raw = def_dict.get("differential", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    return {"type": str(raw.get("type", "open") or "open")}


__all__ = ["differential_spec"]
