"""MTT Engine commands — thin @command wrappers over the default Engine.

Dashboards/tools call these via execute()/call_command like any other
system. All dispatch is graceful (execute() already returns error dicts).
Categories: engine.status/tick are player-safe; pause/step/config are dev.
"""

from __future__ import annotations

from typing import Any, Dict, List

from game.core.command_registry import command


@command("engine.status", "Engine tick/paused/timescale/providers", category="player")
def _engine_status() -> Dict[str, Any]:
    """Return the default engine status dict."""
    from engine.mtt_engine.loop import get_engine
    return get_engine().status()


@command("engine.tick", "Advance the engine fixed steps", category="player")
def _engine_tick(steps: int = 1, dt: float = 1.0 / 60.0) -> Dict[str, Any]:
    """Tick N fixed steps headlessly. Returns last scene diff."""
    from engine.mtt_engine.loop import get_engine
    try:
        n = max(1, int(steps))
    except (TypeError, ValueError):
        n = 1
    eng = get_engine()
    diff: Dict[str, Any] = {}
    for _ in range(n):
        diff = eng.tick(dt)
    return diff


@command("engine.pause", "Pause the engine loop (dev)", category="dev")
def _engine_pause() -> bool:
    """Pause ticking. Returns True."""
    from engine.mtt_engine.loop import get_engine
    return get_engine().pause()


@command("engine.resume", "Resume the engine loop (dev)", category="dev")
def _engine_resume() -> bool:
    """Resume ticking. Returns False (paused state)."""
    from engine.mtt_engine.loop import get_engine
    return get_engine().resume()


@command("engine.set_timescale", "Set sim speed multiplier (dev)", category="dev")
def _engine_timescale(scale: float = 1.0) -> float:
    """Set timescale 0..100. Returns the clamped value."""
    from engine.mtt_engine.loop import get_engine
    return get_engine().set_timescale(scale)


@command("world.list", "List Position entities in the ECS world", category="player")
def _world_list() -> List[Dict[str, Any]]:
    """Return snapshot entity rows (id/pos/vel/label)."""
    from engine.mtt_engine.scene import build_snapshot
    from engine.mtt_engine.loop import get_engine
    return build_snapshot(get_engine()._resolve_world()).get("entities", [])


@command("scene.snapshot", "Full scene snapshot (dev)", category="dev")
def _scene_snapshot() -> Dict[str, Any]:
    """Return the full scene snapshot dict."""
    from engine.mtt_engine.scene import build_snapshot
    from engine.mtt_engine.loop import get_engine
    return build_snapshot(get_engine()._resolve_world())


__all__: list = []
