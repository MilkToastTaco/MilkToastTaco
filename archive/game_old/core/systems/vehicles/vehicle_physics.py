"""Vehicle physics helper — v1 arcade kinematics (no rigid bodies yet).

Full mass/inertia/aero simulation comes later; v1 just needs believable
straight-line accel/brake + top speed so tick() can move vehicles around.
"""

from __future__ import annotations

import math
from typing import Any, Dict, Tuple


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def physics_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the <physics> spec block (mass, top speed, accel, brake)."""
    phys = def_dict.get("physics", {}) if isinstance(def_dict, dict) else {}
    if not isinstance(phys, dict):
        phys = {}
    return {
        "mass_kg": max(1.0, _f(phys.get("mass_kg", 1500.0), 1500.0)),
        "top_speed_ms": max(0.0, _f(phys.get("top_speed_kmh", 150.0), 150.0) / 3.6),
        "accel_ms2": max(0.0, _f(phys.get("accel_ms2", 5.0), 5.0)),
        "brake_ms2": max(0.0, _f(phys.get("brake_ms2", 10.0), 10.0)),
    }


def step(
    speed_ms: float,
    throttle: float,
    brake: float,
    engine_on: bool,
    def_dict: Dict[str, Any],
    dt_s: float,
    power_scale: float = 1.0,
    mass_factor: float = 1.0,
) -> Tuple[float, float]:
    """Advance speed; returns (new_speed_ms, distance_m).

    - Throttle accelerates toward top speed (drag tapers near the top).
    - Brake decelerates hard; with no input the vehicle coasts down slowly.
    - Engine off (or starved): no throttle force, only coast/brake.
    - power_scale (turbo boost, 1.0 = NA) multiplies the accel term only;
      top speed stays drag-limited.
    - mass_factor (cargo weight, 1.0 = empty) scales accel AND braking:
      curb_mass / total_mass, so a full load pulls and stops slower.
    """
    spec = physics_spec(def_dict)
    try:
        dt = max(0.0, float(dt_s))
        v = float(speed_ms)
    except (TypeError, ValueError):
        return 0.0, 0.0
    try:
        t = max(0.0, min(1.0, float(throttle)))
        b = max(0.0, min(1.0, float(brake)))
    except (TypeError, ValueError):
        t, b = 0.0, 0.0
    top = spec["top_speed_ms"]
    try:
        scale = max(0.0, float(power_scale))
    except (TypeError, ValueError):
        scale = 1.0
    try:
        mass = max(0.05, min(1.0, float(mass_factor)))
    except (TypeError, ValueError):
        mass = 1.0
    if engine_on and t > 0 and v < top:
        # Taper: full accel at standstill, ~10% left at top speed.
        taper = 1.0 - 0.9 * (max(0.0, v) / top if top > 0 else 1.0)
        v += spec["accel_ms2"] * t * max(0.0, taper) * scale * mass * dt
        v = min(v, top)
    # Brakes always work (even engine-off — they're mechanical).
    v -= spec["brake_ms2"] * b * mass * dt
    # Coast drag when neither pedal is pressed.
    if t <= 0 and b <= 0:
        v -= math.copysign(min(abs(v), 0.6 * dt), v) if v != 0 else 0.0
    if v < 0:
        v = 0.0  # v1: no reverse yet
    return v, v * dt


def move_pos(pos: Tuple[float, float, float], heading_deg: float, distance_m: float) -> Tuple[float, float, float]:
    """Move a position along a heading (degrees, 0 = +x)."""
    try:
        x, y, z = float(pos[0]), float(pos[1]), float(pos[2])
        rad = math.radians(float(heading_deg))
        d = float(distance_m)
    except (TypeError, ValueError, IndexError):
        return (0.0, 0.0, 0.0)
    return (x + math.cos(rad) * d, y + math.sin(rad) * d, z)


__all__ = ["physics_spec", "step", "move_pos"]
