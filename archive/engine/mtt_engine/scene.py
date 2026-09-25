"""MTT Engine scene — read-only snapshots for renderers.

Source of truth stays in game systems (ECS World, vehicle_system, ...).
This module only *reads* via public APIs (World.query) and returns plain
JSON-like dicts so any renderer (pygame/torsion/Rust) can present without
importing game internals. Diffs keep per-frame copies tiny.
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional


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


def build_snapshot(world: Any = None) -> Dict[str, Any]:
    """Snapshot Position (+Velocity/Name when present) entities as dicts."""
    entities: List[Dict[str, Any]] = []
    if world is None:
        try:
            from game.core.ecs.world import get_default_world as _default
            world = _default()
        except Exception as exc:
            _warn(f"scene: no world available ({exc})")
            return {"entities": entities}
    try:
        rows = world.query("Position")
    except Exception as exc:
        _warn(f"scene: Position query failed ({exc})")
        return {"entities": entities}
    for eid, comps in rows:
        try:
            pos = comps[0]
            entry: Dict[str, Any] = {
                "id": int(eid),
                "pos": [float(pos.x), float(pos.y), float(pos.z)],
            }
            # Optional enrichments (best-effort, never break the row).
            try:
                vel = world.get_component(eid, "Velocity")
                if vel is not None:
                    entry["vel"] = [float(vel.x), float(vel.y), float(vel.z)]
            except Exception:
                pass
            try:
                name = world.get_component(eid, "Name")
                if name is not None:
                    entry["label"] = str(name.value)
            except Exception:
                pass
            entities.append(entry)
        except Exception as exc:
            _warn(f"scene: skipping entity {eid} ({exc})")
    entities.sort(key=lambda e: e["id"])
    return {"entities": entities}


def diff_snapshots(prev: Optional[Dict[str, Any]],
                   cur: Dict[str, Any], tick: int = 0) -> Dict[str, Any]:
    """Diff two snapshots; returns {"tick": N, "changed": [...], "removed": [...] }."""
    try:
        cur_map = {e["id"]: e for e in cur.get("entities", [])}
    except Exception:
        cur_map = {}
    try:
        prev_map = {e["id"]: e for e in (prev or {}).get("entities", [])} if prev else {}
    except Exception:
        prev_map = {}
    changed = [e for eid, e in cur_map.items() if prev_map.get(eid) != e]
    removed = sorted(set(prev_map) - set(cur_map))
    return {"tick": int(tick), "changed": changed, "removed": removed}


__all__ = ["build_snapshot", "diff_snapshots"]
