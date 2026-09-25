"""MTT Engine — standalone simulation loop + scene + providers.

Pure-Python reference implementation (Phase 0). No window toolkit, no Rust
required: everything runs headless via Null providers. Real backends
(pygame/torsion/Rapier) plug in later behind the same provider interfaces.

Only touches game systems through command_registry.execute() and bus —
never private system imports (dyno golden rule).
"""

from engine.mtt_engine.loop import Engine, get_engine, reset_engine
from engine.mtt_engine.providers import (
    AudioProvider,
    InputProvider,
    NullAudio,
    NullInput,
    NullRenderer,
    PhysicsProvider,
    PyPhysics,
    RendererProvider,
)
from engine.mtt_engine.scene import build_snapshot, diff_snapshots

__all__ = [
    "Engine",
    "get_engine",
    "reset_engine",
    "RendererProvider",
    "InputProvider",
    "PhysicsProvider",
    "AudioProvider",
    "NullRenderer",
    "NullInput",
    "NullAudio",
    "PyPhysics",
    "build_snapshot",
    "diff_snapshots",
]
