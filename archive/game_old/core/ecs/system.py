"""
MTT ECS — System base class.

Systems hold logic; components hold data. A System declares which
component types it needs and implements `update(world, dt)`:

    from game.core.ecs.system import System

    class MovementSystem(System):
        required = ("Position", "Velocity")
        def update(self, world, dt):
            for _eid, (pos, vel) in world.query_by_name(*self.required):
                pos.x += vel.x * dt
                ...

World.update(dt) runs systems sorted by `priority` (low first).
`enabled = False` skips a system without removing it.
"""

from __future__ import annotations

from typing import Tuple


class System:
    """Base class for ECS logic systems. Subclass and override update()."""

    # Human-readable name (defaults to class name).
    name: str = ""
    # Lower runs first. e.g. movement=10, combat=20, rendering=100.
    priority: int = 0
    # Component type names this system reads/writes (documentation + filtering).
    required: Tuple[str, ...] = ()
    # Set False to skip during World.update() without unregistering.
    enabled: bool = True

    def __init__(self, name: str = "", priority: int = 0) -> None:
        if name:
            self.name = name
        elif not self.name:
            self.name = type(self).__name__
        if priority:
            self.priority = priority

    def update(self, world, dt: float = 0.0) -> None:
        """Run one tick of this system. Override in subclasses."""
        raise NotImplementedError(f"{type(self).__name__}.update() is not implemented")

    def __repr__(self) -> str:  # pragma: no cover - debug helper
        return f"{type(self).__name__}(name={self.name!r}, priority={self.priority})"


__all__ = ["System"]
