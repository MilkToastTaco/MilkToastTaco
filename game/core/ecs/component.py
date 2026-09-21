"""
MTT ECS — Component base + type registry.

Components are plain dataclasses holding data only (no logic).
New component types register themselves so XML prefabs, save/load,
and the `ecs.*` commands can resolve them by string name:

    from dataclasses import dataclass
    from game.core.ecs.component import register_component

    @register_component
    @dataclass
    class Position:
        x: float = 0.0
        y: float = 0.0
        z: float = 0.0

The registry maps "Position" -> class. Built-in components live in
game/core/ecs/components.py. Custom game/mod components follow the
same pattern — no central list to keep in sync.
"""

from __future__ import annotations

import dataclasses
from typing import Any, Dict, List, Optional, Type

# type name -> component class (must be a dataclass).
COMPONENT_REGISTRY: Dict[str, Type] = {}


def register_component(cls: Optional[Type] = None, *, name: Optional[str] = None):
    """Register a dataclass as an ECS component type.

    Usable as bare `@register_component` or `@register_component(name="Foo")`.
    Emits a warning (via orchestrator) on duplicate names and overwrites.
    """
    def _do_register(target: Type) -> Type:
        key = name or target.__name__
        if key in COMPONENT_REGISTRY and COMPONENT_REGISTRY[key] is not target:
            try:
                from game.core.systems.orchestrator import warning as _warn
                _warn(f"Component '{key}' registered twice, overwriting previous registration")
            except Exception:
                pass
        COMPONENT_REGISTRY[key] = target
        return target

    if cls is not None:
        return _do_register(cls)
    return _do_register


def get_component_type(type_name: str) -> Optional[Type]:
    """Return the component class for `type_name`, or None if unknown."""
    if not isinstance(type_name, str):
        return None
    return COMPONENT_REGISTRY.get(type_name.strip())


def list_component_types() -> List[str]:
    """Return sorted names of all registered component types."""
    return sorted(COMPONENT_REGISTRY.keys())


def unregister_all_components() -> None:
    """Clear the registry. Useful for test isolation (built-ins re-register on import)."""
    COMPONENT_REGISTRY.clear()


def component_to_dict(comp: Any) -> Dict[str, Any]:
    """Convert a dataclass component instance to plain dict fields."""
    if dataclasses.is_dataclass(comp):
        return dict(dataclasses.asdict(comp))
    # Fallback: public attributes only.
    try:
        return {k: v for k, v in vars(comp).items() if not k.startswith("_")}
    except Exception:
        return {}


def component_from_dict(type_name: str, data: Optional[Dict[str, Any]] = None) -> Any:
    """Instantiate a registered component from plain dict fields.

    Unknown fields are ignored with a warning so old saves/prefabs with
    extra fields still load. Missing fields fall back to dataclass defaults.
    Raises ValueError for unknown component types.
    """
    cls = get_component_type(type_name)
    if cls is None:
        raise ValueError(f"Unknown component type '{type_name}'")
    data = dict(data or {})
    if dataclasses.is_dataclass(cls):
        try:
            field_names = {f.name for f in dataclasses.fields(cls)}
        except Exception:
            field_names = set(data.keys())
        unknown = [k for k in data.keys() if k not in field_names]
        if unknown:
            try:
                from game.core.systems.orchestrator import warning as _warn
                _warn(f"Component '{type_name}' got unknown fields {unknown}, ignoring")
            except Exception:
                pass
        filtered = {k: v for k, v in data.items() if k in field_names}
        try:
            return cls(**filtered)
        except TypeError:
            # Coerce each value to the annotated field type and retry.
            coerced = {}
            try:
                hints = _field_hints(cls)
            except Exception:
                hints = {}
            for k, v in filtered.items():
                coerced[k] = coerce_value(v, hints.get(k))
            return cls(**coerced)
    # Non-dataclass fallback: set attributes directly.
    try:
        obj = cls()
    except Exception:
        obj = cls.__new__(cls)
    for k, v in data.items():
        try:
            setattr(obj, k, v)
        except Exception:
            continue
    return obj


def _field_hints(cls: Type) -> Dict[str, Any]:
    """Best-effort type hints for a dataclass (empty dict on failure)."""
    try:
        import typing
        return typing.get_type_hints(cls)
    except Exception:
        return getattr(cls, "__annotations__", {}) or {}


def coerce_value(raw: Any, field_type: Any = None) -> Any:
    """Coerce a raw XML/save value to a dataclass field type.

    Handles int/float/bool/str plus List[...] / Optional[...] wrappers.
    Unknown/complex types pass through unchanged.
    """
    import typing

    if raw is None or field_type is None:
        return raw
    try:
        origin = typing.get_origin(field_type)
        args = typing.get_args(field_type)
        # Optional[X] / X | None -> unwrap to X when raw is not None.
        if origin is typing.Union or str(origin) == "typing.Union":
            non_none = [a for a in args if a is not type(None)]
            if len(non_none) == 1:
                return coerce_value(raw, non_none[0])
            return raw
        # List[X] -> coerce each item.
        if origin in (list, List) or field_type is list:
            item_type = args[0] if args else None
            if isinstance(raw, str):
                # "a,b,c" or "1, 2, 3" comma-separated form from XML.
                items = [p.strip() for p in raw.split(",") if p.strip() != ""]
                raw_list = items
            elif isinstance(raw, (list, tuple)):
                raw_list = list(raw)
            else:
                raw_list = [raw]
            if item_type is None:
                return raw_list
            return [coerce_value(v, item_type) for v in raw_list]
        # Tuple[X, ...] -> coerce to tuple.
        if origin is tuple:
            item_type = args[0] if args else None
            seq = list(raw) if isinstance(raw, (list, tuple)) else [raw]
            if item_type is None:
                return tuple(seq)
            return tuple(coerce_value(v, item_type) for v in seq)
        if field_type is bool:
            if isinstance(raw, bool):
                return raw
            return str(raw).strip().lower() in ("true", "1", "yes", "y")
        if field_type is int:
            return int(float(str(raw).strip())) if isinstance(raw, str) else int(raw)
        if field_type is float:
            return float(str(raw).strip()) if isinstance(raw, str) else float(raw)
        if field_type is str:
            return str(raw)
    except Exception:
        pass
    return raw


__all__ = [
    "COMPONENT_REGISTRY",
    "register_component",
    "get_component_type",
    "list_component_types",
    "unregister_all_components",
    "component_to_dict",
    "component_from_dict",
    "coerce_value",
]
