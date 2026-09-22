"""Vehicle controller helper — validates/clamps driver inputs.

The future game calls this from key bindings; v1 drives it via the
``vehicle.input`` command. Steering also nudges heading in tick().
"""

from __future__ import annotations

from typing import Any, Dict


def _clamp(value: Any, lo: float, hi: float) -> float:
    try:
        return max(lo, min(hi, float(value)))
    except (TypeError, ValueError):
        return 0.0


def clamp_inputs(throttle: Any = 0.0, brake: Any = 0.0, steering: Any = 0.0) -> Dict[str, float]:
    """Clamp raw inputs: throttle/brake 0..1, steering -1..1."""
    return {
        "throttle": _clamp(throttle, 0.0, 1.0),
        "brake": _clamp(brake, 0.0, 1.0),
        "steering": _clamp(steering, -1.0, 1.0),
    }


def heading_after_steer(heading_deg: Any, steering: Any, speed_ms: Any, dt_s: Any) -> float:
    """New heading after steering (bicycles need speed to turn)."""
    try:
        h = float(heading_deg)
        s = max(-1.0, min(1.0, float(steering)))
        v = max(0.0, float(speed_ms))
        dt = max(0.0, float(dt_s))
    except (TypeError, ValueError):
        return 0.0
    # Full lock turns ~45 deg/s at speed; scaled down near standstill.
    agility = min(1.0, v / 8.0)
    return (h + s * 45.0 * agility * dt) % 360.0


__all__ = ["clamp_inputs", "heading_after_steer"]
