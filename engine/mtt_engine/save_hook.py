"""MTT Engine save hook — one provider ("engine": tick/timescale/paused).

Everything else reuses existing providers (state/gametime/ecs/vehicle_sim).
Load order: systems first, engine snapshot last (engine only stores its own
counters, so order barely matters — documented for future scene refs).
"""

from __future__ import annotations

from typing import Any, Dict


def _save_engine() -> Dict[str, Any]:
    """Snapshot the default engine (import here to avoid cycles)."""
    from engine.mtt_engine.loop import get_engine
    return get_engine().to_dict()


def _load_engine(state: Any) -> None:
    """Restore the default engine (graceful on bad data)."""
    from engine.mtt_engine.loop import get_engine
    get_engine().from_dict(state)


try:
    from game.core.systems.save_registry import register_save_provider as _reg
    _reg("engine", _save_engine, _load_engine)
except Exception:
    pass

__all__: list = []
