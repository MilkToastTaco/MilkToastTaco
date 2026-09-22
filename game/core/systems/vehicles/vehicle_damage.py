"""Vehicle damage helper — per-part 0..100 damage + weighted condition.

Design-doc rule: parts have weights, so a blown engine tanks the overall
condition while a busted fender (body) barely moves it. Weights come from
the <damage_weights> block in vehicle_defs.xml; missing blocks use fallback
weights below.
"""

from __future__ import annotations

from typing import Any, Dict

# Part ids tracked per vehicle in v1.
PARTS = ("engine", "transmission", "fuel", "wheels", "body", "electrical", "suspension")

# Fallback weights (must sum ~100; normalized at runtime anyway).
_FALLBACK_WEIGHTS = {
    "engine": 35.0,
    "transmission": 15.0,
    "fuel": 15.0,
    "wheels": 10.0,
    "body": 10.0,
    "electrical": 8.0,
    "suspension": 7.0,
}


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def damage_weights(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Weight per part from the def (falls back gracefully)."""
    raw = def_dict.get("damage_weights", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    out: Dict[str, float] = {}
    for part in PARTS:
        out[part] = max(0.0, _f(raw.get(part, _FALLBACK_WEIGHTS[part]), _FALLBACK_WEIGHTS[part]))
    if sum(out.values()) <= 0:
        out = dict(_FALLBACK_WEIGHTS)
    return out


def blank_damage() -> Dict[str, float]:
    """Fresh undamaged damage table."""
    return {p: 0.0 for p in PARTS}


def apply_damage(damage: Dict[str, float], part: str, amount: float) -> Dict[str, float]:
    """Add damage to one part, clamped 0..100. Unknown parts are stored too."""
    if not isinstance(damage, dict):
        damage = {}
    key = str(part or "").strip().lower() or "body"
    try:
        delta = float(amount)
    except (TypeError, ValueError):
        delta = 0.0
    current = _f(damage.get(key, 0.0), 0.0)
    damage[key] = max(0.0, min(100.0, current + delta))
    return damage


def overall_condition(damage: Dict[str, float], def_dict: Dict[str, Any]) -> float:
    """Overall health 0..100 (100 = pristine). Weighted by part weights."""
    weights = damage_weights(def_dict)
    total_w = sum(weights.values()) or 1.0
    if not isinstance(damage, dict):
        return 100.0
    dent = 0.0
    for part, w in weights.items():
        dent += max(0.0, min(100.0, _f(damage.get(part, 0.0), 0.0))) * w
    return max(0.0, min(100.0, 100.0 - dent / total_w))


def is_destroyed(damage: Dict[str, float], def_dict: Dict[str, Any]) -> bool:
    """True when condition hits 0 (vehicle is a wreck, engine forced off)."""
    return overall_condition(damage, def_dict) <= 0.0


__all__ = ["PARTS", "damage_weights", "blank_damage", "apply_damage", "overall_condition", "is_destroyed"]
