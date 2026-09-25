"""MTT Engine providers — interfaces + null/reference implementations.

A provider is one swappable backend behind the engine loop. Real backends
(pygame input, torsion render, Rapier physics) implement the same methods;
tests and CI use the Null/Reference ones here so the engine never requires
a window or compiled extension.
"""

from __future__ import annotations

from typing import Any, Dict, List


# -- renderer ----------------------------------------------------------
class RendererProvider:
    """Present scene diffs. Diff is JSON-like: {"tick": N, "changed": [...]}."""

    name = "base"

    def present(self, diff: Dict[str, Any]) -> None:
        """Show one frame of scene changes. Never raise (warn + continue)."""
        raise NotImplementedError

    def shutdown(self) -> None:
        """Release window/resources (optional). Never raise."""
        return None


class NullRenderer(RendererProvider):
    """Headless renderer: records diffs for tests, presents nothing."""

    name = "null"

    def __init__(self) -> None:
        # Last diff handed to present(); frames counts present() calls.
        self.last_diff: Dict[str, Any] | None = None
        self.frames = 0

    def present(self, diff: Dict[str, Any]) -> None:
        try:
            self.last_diff = diff
            self.frames += 1
        except Exception:
            pass


# -- input -------------------------------------------------------------
class InputProvider:
    """Poll normalized game actions. Actions are JSON-like dicts."""

    name = "base"

    def poll(self) -> List[Dict[str, Any]]:
        """Return pending actions (e.g. {"action": "throttle", "value": 1})."""
        raise NotImplementedError


class NullInput(InputProvider):
    """Scripted input queue for tests: push actions, poll() drains them."""

    name = "null"

    def __init__(self) -> None:
        self._queue: List[Dict[str, Any]] = []

    def push(self, action: Dict[str, Any]) -> None:
        """Queue one action dict for the next poll()."""
        if isinstance(action, dict):
            self._queue.append(dict(action))

    def poll(self) -> List[Dict[str, Any]]:
        try:
            pending = list(self._queue)
            self._queue.clear()
            return pending
        except Exception:
            return []


# -- physics -----------------------------------------------------------
class PhysicsProvider:
    """Integrate one mover. ONLY the active physics owns position."""

    name = "base"

    def step_speed(self, speed_ms: float, throttle: float, brake: float,
                   accel_ms2: float, top_speed_ms: float, dt_s: float) -> float:
        """Advance scalar speed; return new speed (v1: no reverse)."""
        raise NotImplementedError

    def move_pos(self, pos: Any, heading_deg: float, distance_m: float) -> Any:
        """Move (x, y, z) along heading degrees. Returns tuple."""
        raise NotImplementedError


class PyPhysics(PhysicsProvider):
    """Reference kinematic physics (delegates to vehicle_physics helpers)."""

    name = "python"

    def step_speed(self, speed_ms: float, throttle: float, brake: float,
                   accel_ms2: float, top_speed_ms: float, dt_s: float) -> float:
        # Clamp inputs so bad data can't explode the sim (graceful).
        try:
            from engine.mtt_engine.physics_py import step_speed as _py_step
            return _py_step(speed_ms, throttle, brake, accel_ms2, top_speed_ms, dt_s)
        except Exception:
            return 0.0

    def move_pos(self, pos: Any, heading_deg: float, distance_m: float) -> Any:
        try:
            from engine.mtt_engine.physics_py import move_pos as _py_move
            return _py_move(pos, heading_deg, distance_m)
        except Exception:
            return (0.0, 0.0, 0.0)


# -- audio (stub for now; radio speech stays a Python tick) -------------
class AudioProvider:
    """Play positional/UI sounds. Stubbed until a real backend lands."""

    name = "base"

    def play(self, sound: str, **kwargs: Any) -> None:
        """Fire-and-forget sound request. Never raise."""
        return None


class NullAudio(AudioProvider):
    """Headless audio: counts play() calls for tests."""

    name = "null"

    def __init__(self) -> None:
        self.played = 0

    def play(self, sound: str, **kwargs: Any) -> None:
        try:
            self.played += 1
        except Exception:
            pass


__all__ = [
    "RendererProvider",
    "NullRenderer",
    "InputProvider",
    "NullInput",
    "PhysicsProvider",
    "PyPhysics",
    "AudioProvider",
    "NullAudio",
]
