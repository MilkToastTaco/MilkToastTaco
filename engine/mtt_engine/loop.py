"""MTT Engine loop — one fixed-step tick driving ECS + bus + scene.

Order per tick: input poll -> ECS World.update -> bus.drain (bounded) ->
scene diff -> renderer present -> engine.tick bus shout. Each stage is
warn-and-continue so one bad system/listener can't kill the loop (mirrors
World.update and bus._deliver). Headless by default (Null providers).
"""

from __future__ import annotations

from typing import Any, Callable, Dict, List, Optional

from engine.mtt_engine.providers import (
    NullAudio,
    NullInput,
    NullRenderer,
    PyPhysics,
)
from engine.mtt_engine.scene import build_snapshot, diff_snapshots

FIXED_DT = 1.0 / 60.0  # 60 Hz sim step
MAX_DRAIN_PER_TICK = 256  # bus flood guard so ecs.tick + ** can't spam


def _warn(message: str) -> None:
    """Warn without ever crashing the tick."""
    try:
        from game.core.systems.orchestrator import warning as _orch_warn
        _orch_warn(str(message))
    except Exception:
        try:
            print(f"WARNING: {message}")
        except Exception:
            pass


def _shout(topic: str, payload: Dict[str, Any]) -> None:
    """Bus emit that can never break the loop."""
    try:
        from game.core.bus import emit as _emit
        _emit(topic, payload, source="engine")
    except Exception:
        pass


class Engine:
    """Owns tick count, timescale, pause, providers, and the last snapshot."""

    def __init__(self, renderer: Any = None, input: Any = None,  # noqa: A002 (match provider naming)
                 physics: Any = None, audio: Any = None,
                 world: Any = None, timescale: float = 1.0) -> None:
        # Providers default to headless so Engine() works in tests/CI.
        self.renderer = renderer or NullRenderer()
        self.input = input or NullInput()
        self.physics = physics or PyPhysics()
        self.audio = audio or NullAudio()
        self.world = world  # None = default ECS world resolved per tick
        self.timescale = 1.0
        self.set_timescale(timescale)
        self.tick_count = 0
        self.paused = False
        self._last_snapshot: Optional[Dict[str, Any]] = None
        self.on_tick: List[Callable[[Engine, float], None]] = []  # hooks for game wiring

    # -- state ---------------------------------------------------------
    def set_timescale(self, scale: float) -> float:
        """Set sim speed multiplier (clamped 0..100, never raises)."""
        try:
            self.timescale = max(0.0, min(100.0, float(scale)))
        except (TypeError, ValueError):
            self.timescale = 1.0
        return self.timescale

    def pause(self) -> bool:
        """Pause ticking (present/input still safe). Returns paused state."""
        self.paused = True
        _shout("engine.paused", {"tick": self.tick_count})
        return True

    def resume(self) -> bool:
        """Resume ticking. Returns paused state (False)."""
        self.paused = False
        _shout("engine.resumed", {"tick": self.tick_count})
        return False

    def status(self) -> Dict[str, Any]:
        """Plain-dict status for dashboards/tests."""
        return {
            "tick": self.tick_count,
            "paused": self.paused,
            "timescale": self.timescale,
            "renderer": getattr(self.renderer, "name", "?"),
            "physics": getattr(self.physics, "name", "?"),
        }

    def to_dict(self) -> Dict[str, Any]:
        """Save shape for the 'engine' save provider (tick/timescale/paused)."""
        return {"tick": self.tick_count, "timescale": self.timescale,
                "paused": bool(self.paused)}

    def from_dict(self, data: Any) -> None:
        """Restore save shape (graceful on bad data)."""
        if not isinstance(data, dict):
            _warn(f"engine load: expected dict, got {type(data).__name__}")
            return
        try:
            self.tick_count = max(0, int(data.get("tick", 0)))
        except (TypeError, ValueError):
            pass
        try:
            self.set_timescale(data.get("timescale", 1.0))
        except Exception:
            pass
        self.paused = bool(data.get("paused", False))
        self._last_snapshot = None  # force full re-present next tick

    # -- tick ----------------------------------------------------------
    def _resolve_world(self) -> Any:
        """Return explicit world or the shared default ECS world."""
        if self.world is not None:
            return self.world
        from game.core.ecs.world import get_default_world as _default
        return _default()

    def tick(self, dt: float = FIXED_DT) -> Dict[str, Any]:
        """Advance one fixed step. Returns the scene diff (never raises)."""
        if self.paused:
            return {"tick": self.tick_count, "changed": [], "removed": [], "paused": True}
        try:
            step = max(0.0, float(dt)) * self.timescale
        except (TypeError, ValueError):
            step = FIXED_DT
        diff: Dict[str, Any] = {"tick": self.tick_count, "changed": [], "removed": []}
        try:
            # 1. Input: drain scripted/real actions (engine v0 just records;
            #    game wiring maps them to execute() calls via on_tick hooks).
            try:
                actions = self.input.poll() or []
            except Exception as exc:
                _warn(f"engine input poll failed ({exc})")
                actions = []
            # 2. ECS systems (World.update already isolates bad systems).
            try:
                self._resolve_world().update(step)
            except Exception as exc:
                _warn(f"engine world update failed ({exc})")
            # 3. Game hooks (vehicle.tick etc. wired by caller, isolated each).
            for hook in list(self.on_tick):
                try:
                    hook(self, step)
                except Exception as exc:
                    _warn(f"engine on_tick hook failed ({exc})")
            # 4. Deferred bus delivery (bounded so dashboards can't flood).
            try:
                from game.core.bus import drain as _drain
                _drain(MAX_DRAIN_PER_TICK)
            except Exception as exc:
                _warn(f"engine bus drain failed ({exc})")
            # 5. Scene snapshot + diff + present (each stage isolated).
            try:
                snap = build_snapshot(self._resolve_world())
            except Exception as exc:
                _warn(f"engine snapshot failed ({exc})")
                snap = {"entities": []}
            try:
                self.tick_count += 1
                diff = diff_snapshots(self._last_snapshot, snap, tick=self.tick_count)
                self._last_snapshot = snap
            except Exception as exc:
                _warn(f"engine diff failed ({exc})")
            try:
                self.renderer.present(diff)
            except Exception as exc:
                _warn(f"engine present failed ({exc})")
            _shout("engine.tick", {"tick": self.tick_count, "dt": step,
                                   "actions": len(actions) if isinstance(actions, list) else 0})
        except Exception as exc:
            _warn(f"engine tick failed ({exc})")
        return diff

    def run(self, ticks: int = 60, dt: float = FIXED_DT) -> int:
        """Headless run: tick N times (no sleep). Returns ticks completed."""
        try:
            n = max(0, int(ticks))
        except (TypeError, ValueError):
            n = 0
        done = 0
        for _ in range(n):
            self.tick(dt)
            done += 1
        return done


# -- process-wide default engine (commands + save provider use this) -----
_DEFAULT_ENGINE: Optional[Engine] = None


def get_engine() -> Engine:
    """Return the shared default Engine, creating it on first use."""
    global _DEFAULT_ENGINE
    if _DEFAULT_ENGINE is None:
        _DEFAULT_ENGINE = Engine()
    return _DEFAULT_ENGINE


def reset_engine() -> Engine:
    """Replace the shared default Engine (tests use this)."""
    global _DEFAULT_ENGINE
    _DEFAULT_ENGINE = Engine()
    return _DEFAULT_ENGINE


__all__ = ["Engine", "get_engine", "reset_engine", "FIXED_DT", "MAX_DRAIN_PER_TICK"]
