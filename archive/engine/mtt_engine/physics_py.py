"""MTT Engine physics helpers — pure-Python reference math.

Same formulas as game/core/systems/vehicles/vehicle_physics.py but on raw
scalars (no vehicle dicts) so the engine and the future Rust crate share one
tiny contract: step_speed() + move_pos(). Systems keep using vehicle_physics;
the engine uses these for its own movers/tests.
"""

from __future__ import annotations

import math
from typing import Any, Tuple


def _f(value: Any, default: float = 0.0) -> float:
    """Coerce to float with fallback (never raises)."""
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def step_speed(speed_ms: float, throttle: float, brake: float,
               accel_ms2: float = 5.0, top_speed_ms: float = 41.6,
               dt_s: float = 1.0 / 60.0) -> float:
    """Advance scalar speed one step; returns new speed (no reverse in v1)."""
    v = _f(speed_ms, 0.0)
    t = max(0.0, min(1.0, _f(throttle, 0.0)))
    b = max(0.0, min(1.0, _f(brake, 0.0)))
    accel = max(0.0, _f(accel_ms2, 5.0))
    top = max(0.0, _f(top_speed_ms, 41.6))
    dt = max(0.0, _f(dt_s, 0.0))
    if t > 0 and v < top:
        # Taper: full accel at standstill, ~10% left at top speed.
        taper = 1.0 - 0.9 * (max(0.0, v) / top if top > 0 else 1.0)
        v = min(v + accel * t * max(0.0, taper) * dt, top)
    v -= 10.0 * b * dt  # brakes (fixed 10 m/s^2 reference rate)
    if t <= 0 and b <= 0 and v != 0:
        v -= math.copysign(min(abs(v), 0.6 * dt), v)  # coast drag
    return max(0.0, v)


def move_pos(pos: Any, heading_deg: float, distance_m: float) -> Tuple[float, float, float]:
    """Move (x, y, z) along heading degrees (0 = +x). Never raises."""
    try:
        x, y, z = float(pos[0]), float(pos[1]), float(pos[2])
        rad = math.radians(float(heading_deg))
        d = float(distance_m)
    except (TypeError, ValueError, IndexError):
        return (0.0, 0.0, 0.0)
    return (x + math.cos(rad) * d, y + math.sin(rad) * d, z)


# Optional Rust fast path: engine/native builds `mtt_native` via PyO3 with
# identical step_speed/move_pos signatures. Import here is lazy + optional so
# the game runs fine without a compiler. Uncomment to prefer native when
# present:
# try:
#     from mtt_native import move_pos as _native_move, step_speed as _native_step
#     step_speed = _native_step; move_pos = _native_move  # type: ignore
#     NATIVE = True
# except ImportError:
#     NATIVE = False
NATIVE = False

__all__ = ["step_speed", "move_pos", "NATIVE"]
