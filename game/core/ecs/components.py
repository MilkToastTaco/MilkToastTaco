"""
MTT ECS — built-in component types.

Small generic set so prefabs, tests, and future systems have something
concrete to use. All are dataclasses auto-registered by type name.
Game code can add more via `@register_component` without touching this file.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import List

from game.core.ecs.component import register_component


@register_component
@dataclass
class Name:
    """Human-readable entity label."""
    value: str = "unnamed"


@register_component
@dataclass
class Position:
    """World position in meters."""
    x: float = 0.0
    y: float = 0.0
    z: float = 0.0


@register_component
@dataclass
class Velocity:
    """Velocity in meters per second."""
    x: float = 0.0
    y: float = 0.0
    z: float = 0.0


@register_component
@dataclass
class Health:
    """Simple hit-point pool."""
    current: int = 100
    maximum: int = 100


@register_component
@dataclass
class Tags:
    """Free-form string tags for queries / prefab grouping."""
    tags: List[str] = field(default_factory=list)


@register_component
@dataclass
class Description:
    """Optional longer text blurb (shown in dashboards / inspectors)."""
    text: str = ""


__all__ = ["Name", "Position", "Velocity", "Health", "Tags", "Description"]
