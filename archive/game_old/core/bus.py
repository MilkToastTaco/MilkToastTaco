"""
MTT Central Command Bus — decoupled system-to-system pub/sub.

Systems "shout into the void" via emit()/post(); other systems listen via
subscribe(). Nobody imports anybody — the bus is the only shared import:

    from game.core.bus import emit, subscribe

    def _on_move(event):
        print(event.payload)

    subscribe("player.move", _on_move)
    emit("player.move", {"player_id": 1, "pos": [10, 0, 5]})

Features (all opt-in, all standalone — no legacy system is modified):
- Exact + wildcard topics: `*` = one segment, `**` = any remainder.
  `player.*` matches `player.move`, not `player.move.fast`;
  `player.**` matches everything under `player`; `**` matches all.
- Priorities: higher runs first; ties break by subscribe order.
- One bad listener never crashes emit()/drain() (warn + continue).
- Deferred delivery: post() enqueues, drain() delivers FIFO (for fixed ticks).
- Sticky events: latest event per topic replays to late subscribers.
- History ring buffer (256) with query + replay() for debugging/dashboards.
- XML event definitions in data/bus_events.xml (warn-only validation).
- ECS hook: attach_world(world) emits ecs.entity_created/destroyed etc.
  without editing any ecs file; WorldBusSystem emits ecs.tick per update.
- Output bridge: optionally forward bus events to the output bus for UI.

Design mirrors command_registry.py / output.py / save_registry.py:
pure Python, thread-safe (RLock so listeners may re-emit), graceful errors.
"""

from __future__ import annotations

import collections
import datetime
import threading
import time
from copy import deepcopy
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Tuple

# ---------------------------------------------------------------------------
# Event object
# ---------------------------------------------------------------------------

@dataclass
class Event:
    """One bus delivery. Payload should be JSON-like (dict/str/num/bool/list)."""
    event_id: int = 0
    topic: str = ""
    payload: Any = field(default_factory=dict)
    source: str = "system"
    timestamp: str = ""
    sticky: bool = False
    replay: bool = False
    queued: bool = False

    def as_dict(self) -> Dict[str, Any]:
        """Return a JSON-safe copy for dashboards / history queries."""
        try:
            payload = deepcopy(self.payload)
        except Exception:
            payload = self.payload
        return {
            "id": self.event_id,
            "topic": self.topic,
            "payload": payload,
            "source": self.source,
            "timestamp": self.timestamp,
            "sticky": self.sticky,
            "replay": self.replay,
            "queued": self.queued,
        }


# ---------------------------------------------------------------------------
# Internal state (all guarded by _lock; RLock so listeners may emit/post)
# ---------------------------------------------------------------------------

@dataclass
class _Subscription:
    """One registered listener (kept internal; unsubscribe via handle)."""
    seq: int
    pattern: str
    callback: Callable[[Event], None]
    priority: int = 0


@dataclass
class _FieldDef:
    """One expected payload field from bus_events.xml."""
    name: str
    type: str = "str"
    required: bool = False


@dataclass
class _EventDef:
    """Known topic definition from bus_events.xml (docs + warn-only checks)."""
    topic: str
    description: str = ""
    fields: List[_FieldDef] = field(default_factory=list)


_lock = threading.RLock()
_subscriptions: List[_Subscription] = []
_queue: collections.deque = collections.deque()  # pending Events from post()
_history: collections.deque = collections.deque(maxlen=256)  # recent Events
_sticky: Dict[str, Event] = {}  # exact topic -> latest sticky Event
_next_id: int = 1
_next_seq: int = 1

# XML definition cache (like inventory_loader / ecs prefabs).
_EVENT_DEFS: Dict[str, _EventDef] = {}
_DEFS_PATH: Optional[str] = None

# Output-bridge handles (so disable_output_bridge() can remove them).
_bridge_unsubs: List[Callable[[], None]] = []


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def _warn(message: str) -> None:
    """Warn without ever crashing the caller (orchestrator -> print fallback)."""
    try:
        from game.core.systems.orchestrator import warning as _orch_warn
        _orch_warn(str(message))
    except Exception:
        try:
            print(f"WARNING: {message}")
        except Exception:
            pass


def _now_iso() -> str:
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def _normalize_topic(topic: Any) -> str:
    """Lowercase + strip topic; raise ValueError when empty/not a string."""
    if not isinstance(topic, str) or not topic.strip():
        raise ValueError("bus topic must be a non-empty string")
    return topic.strip().lower()


def _normalize_pattern(pattern: Any) -> str:
    """Lowercase + strip subscription pattern; raise ValueError when empty."""
    if not isinstance(pattern, str) or not pattern.strip():
        raise ValueError("bus pattern must be a non-empty string")
    return pattern.strip().lower()


def _match(pattern: str, topic: str) -> bool:
    """Wildcard match: `*` = exactly one segment, `**` = zero or more segments."""
    p_segs = pattern.split(".")
    t_segs = topic.split(".")

    def _rec(pi: int, ti: int) -> bool:
        while pi < len(p_segs):
            p = p_segs[pi]
            if p == "**":
                # `**` swallows zero or more segments (try fewest first).
                for skip in range(len(t_segs) - ti + 1):
                    if _rec(pi + 1, ti + skip):
                        return True
                return False
            if ti >= len(t_segs):
                return False
            if p != "*" and p != t_segs[ti]:
                return False
            pi += 1
            ti += 1
        return ti == len(t_segs)

    return _rec(0, 0)


def _next_event_id() -> int:
    """Allocate the next event id (caller must hold _lock)."""
    global _next_id
    eid = _next_id
    _next_id += 1
    return eid


def _deliver(event: Event, subs: List[_Subscription]) -> None:
    """Call each subscriber; one failure warns and continues (never raises)."""
    for sub in subs:
        try:
            sub.callback(event)
        except Exception as exc:
            _warn(f"Bus listener for '{sub.pattern}' failed on '{event.topic}': {exc}")


def _matching_subs(topic: str) -> List[_Subscription]:
    """Snapshot of subscriptions matching topic, sorted (-priority, seq)."""
    with _lock:
        hits = [s for s in _subscriptions if _match(s.pattern, topic)]
    hits.sort(key=lambda s: (-s.priority, s.seq))
    return hits


# ---------------------------------------------------------------------------
# Core pub/sub — immediate delivery
# ---------------------------------------------------------------------------

def subscribe(
    pattern: str,
    callback: Callable[[Event], None],
    priority: int = 0,
    receive_sticky: bool = False,
) -> Callable[[], None]:
    """Listen for topics matching `pattern` (wildcards `*` / `**` allowed).

    Args:
        pattern: e.g. "player.move", "player.*", "player.**", "**" (all).
        callback: fn(event) — receives the Event object.
        priority: higher runs first; ties keep subscribe order.
        receive_sticky: if True, immediately deliver matching stored sticky
            events to this callback (late-joiner catch-up).

    Returns:
        An unsubscribe callable removing just this subscription.
    """
    pattern = _normalize_pattern(pattern)
    if not callable(callback):
        raise ValueError("bus subscribe callback must be callable")
    try:
        prio = int(priority)
    except (TypeError, ValueError):
        prio = 0

    with _lock:
        global _next_seq
        sub = _Subscription(seq=_next_seq, pattern=pattern, callback=callback, priority=prio)
        _next_seq += 1
        _subscriptions.append(sub)
        # Snapshot matching sticky events for immediate catch-up.
        pending = [e for t, e in sorted(_sticky.items()) if _match(pattern, t)] if receive_sticky else []

    def _unsub() -> None:
        try:
            with _lock:
                if sub in _subscriptions:
                    _subscriptions.remove(sub)
        except Exception:
            pass

    # Catch-up delivery happens outside the lock (callback may re-enter bus).
    for event in pending:
        try:
            callback(event)
        except Exception as exc:
            _warn(f"Bus sticky catch-up for '{pattern}' failed: {exc}")

    return _unsub


def unsubscribe(callback: Callable[[Event], None]) -> bool:
    """Remove ALL subscriptions using this callback. Returns True if any removed."""
    with _lock:
        before = len(_subscriptions)
        _subscriptions[:] = [s for s in _subscriptions if s.callback is not callback]
        return len(_subscriptions) < before


def emit(
    topic: str,
    payload: Any = None,
    source: str = "system",
    sticky: bool = False,
) -> Event:
    """Shout into the void: deliver to matching subscribers immediately.

    Unknown topics and payload mismatches against data/bus_events.xml only
    warn (graceful) — delivery always proceeds. Returns the Event.
    """
    topic = _normalize_topic(topic)
    if payload is None:
        payload = {}
    src = source.strip() if isinstance(source, str) and source.strip() else "system"

    with _lock:
        event = Event(
            event_id=_next_event_id(),
            topic=topic,
            payload=payload,
            source=src,
            timestamp=_now_iso(),
            sticky=bool(sticky),
            replay=False,
            queued=False,
        )
        _history.append(event)
        if sticky:
            _sticky[topic] = event

    # Warn-only validation (never blocks gameplay or dashboards).
    ok, errors = validate(topic, payload)
    if not ok:
        _warn(f"Bus emit '{topic}' payload issue: {'; '.join(errors)}")

    _deliver(event, _matching_subs(topic))
    return event


# ---------------------------------------------------------------------------
# Deferred delivery — post now, drain on tick
# ---------------------------------------------------------------------------

def post(
    topic: str,
    payload: Any = None,
    source: str = "system",
    sticky: bool = False,
) -> Event:
    """Enqueue an event for later drain() (e.g. fixed-timestep game ticks).

    Like emit() but delivery is deferred. Returns the queued Event.
    """
    topic = _normalize_topic(topic)
    if payload is None:
        payload = {}
    src = source.strip() if isinstance(source, str) and source.strip() else "system"

    with _lock:
        event = Event(
            event_id=_next_event_id(),
            topic=topic,
            payload=payload,
            source=src,
            timestamp=_now_iso(),
            sticky=bool(sticky),
            replay=False,
            queued=True,
        )
        _queue.append(event)
        _history.append(event)
        if sticky:
            _sticky[topic] = event

    ok, errors = validate(topic, payload)
    if not ok:
        _warn(f"Bus post '{topic}' payload issue: {'; '.join(errors)}")
    return event


def drain(limit: Optional[int] = None) -> int:
    """Deliver queued events FIFO. Posts made during drain wait for next drain.

    Args:
        limit: max events to deliver (None = all queued at entry).

    Returns:
        Number of events delivered.
    """
    with _lock:
        pending = len(_queue)
        if limit is not None:
            try:
                pending = max(0, min(int(limit), pending))
            except (TypeError, ValueError):
                pass
        batch = [(_queue.popleft()) for _ in range(pending)]

    delivered = 0
    for event in batch:
        _deliver(event, _matching_subs(event.topic))
        delivered += 1
    return delivered


def queue_size() -> int:
    """Return the number of events waiting in the queue."""
    with _lock:
        return len(_queue)


def clear_queue() -> int:
    """Drop all queued events. Returns how many were dropped."""
    with _lock:
        n = len(_queue)
        _queue.clear()
        return n


# ---------------------------------------------------------------------------
# Sticky events — latest value per topic, for late joiners
# ---------------------------------------------------------------------------

def get_sticky(topic: str) -> Optional[Dict[str, Any]]:
    """Return the latest sticky event for an exact topic (dict copy) or None."""
    topic = _normalize_topic(topic)
    with _lock:
        event = _sticky.get(topic)
        return event.as_dict() if event is not None else None


def clear_sticky(topic: Optional[str] = None) -> int:
    """Clear sticky events (one exact topic, or all when None). Returns count."""
    with _lock:
        if topic is None:
            n = len(_sticky)
            _sticky.clear()
            return n
        key = _normalize_topic(topic)
        if key in _sticky:
            del _sticky[key]
            return 1
        return 0


# ---------------------------------------------------------------------------
# History + replay — ring buffer for debugging / dashboards
# ---------------------------------------------------------------------------

def history(
    pattern: str = "**",
    limit: int = 50,
    since_id: int = 0,
) -> List[Dict[str, Any]]:
    """Query recent events (newest last).

    Args:
        pattern: only events whose topic matches (wildcards allowed).
        limit: max entries (1..500).
        since_id: only events with id > since_id.
    """
    pattern = _normalize_pattern(pattern)
    try:
        lim = max(1, min(int(limit), 500))
    except (TypeError, ValueError):
        lim = 50
    try:
        sid = int(since_id)
    except (TypeError, ValueError):
        sid = 0

    with _lock:
        buf = list(_history)

    out: List[Dict[str, Any]] = []
    for event in buf:
        if event.event_id <= sid:
            continue
        if not _match(pattern, event.topic):
            continue
        out.append(event.as_dict())
        if len(out) >= lim:
            break
    return out


def replay(pattern: str = "**", limit: Optional[int] = None) -> int:
    """Re-deliver matching history events to current subscribers.

    Replayed deliveries get fresh ids with replay=True and are NOT
    re-appended to history (repeated replays can't grow the buffer) nor
    stored as sticky. Returns the number delivered.
    """
    pattern = _normalize_pattern(pattern)
    with _lock:
        buf = [e for e in _history if _match(pattern, e.topic)]
        if limit is not None:
            try:
                buf = buf[-max(0, int(limit)):] if int(limit) > 0 else []
            except (TypeError, ValueError):
                pass
        copies: List[Event] = []
        for event in buf:
            copies.append(Event(
                event_id=_next_event_id(),
                topic=event.topic,
                payload=deepcopy(event.payload),
                source=event.source,
                timestamp=_now_iso(),
                sticky=False,
                replay=True,
                queued=False,
            ))

    for event in copies:
        _deliver(event, _matching_subs(event.topic))
    return len(copies)


def clear_history() -> int:
    """Drop buffered history. Returns how many entries were dropped."""
    with _lock:
        n = len(_history)
        _history.clear()
        return n


# ---------------------------------------------------------------------------
# Introspection — what dashboards need
# ---------------------------------------------------------------------------

def listener_count(topic: Optional[str] = None) -> int:
    """Count subscriptions (matching exact topic, or all when None)."""
    with _lock:
        if topic is None:
            return len(_subscriptions)
        key = _normalize_topic(topic)
        return sum(1 for s in _subscriptions if _match(s.pattern, key))


def _callback_info(callback: Callable[..., Any]) -> Dict[str, Any]:
    """Best-effort module/qualname for a subscriber (lambdas, wraps, methods)."""
    fn: Any = callback
    try:
        while hasattr(fn, "__wrapped__"):
            fn = fn.__wrapped__
    except Exception:
        fn = callback
    mod = getattr(fn, "__module__", "") or ""
    qual = getattr(fn, "__qualname__", None) or getattr(fn, "__name__", None)
    owner = getattr(fn, "__self__", None)
    if owner is not None and not isinstance(owner, type):
        try:
            mod = getattr(type(owner), "__module__", mod) or mod
            qual = f"{type(owner).__name__}.{getattr(fn, '__name__', qual or '?')}"
        except Exception:
            pass
    if not qual:
        qual = type(fn).__name__
    listener = f"{mod}.{qual}" if mod else str(qual)
    internal = bool(getattr(callback, "_mtt_diag_tap", False) or getattr(fn, "_mtt_diag_tap", False))
    return {"module": str(mod), "name": str(qual), "listener": listener, "internal": internal}


def matches(pattern: str, topic: str) -> bool:
    """True when a subscribe() pattern would receive ``topic``."""
    return _match(_normalize_pattern(pattern), _normalize_topic(topic))


def list_subscriptions(include_internal: bool = True) -> List[Dict[str, Any]]:
    """Return subscription rows: pattern, priority, listener identity.

    Extra keys (module/name/listener/internal/seq) are additive — older
    callers that only read pattern/priority keep working.
    """
    with _lock:
        subs = sorted(_subscriptions, key=lambda s: (-s.priority, s.seq))
        rows = []
        for s in subs:
            info = _callback_info(s.callback)
            if not include_internal and info.get("internal"):
                continue
            rows.append({
                "pattern": s.pattern,
                "priority": s.priority,
                "seq": s.seq,
                **info,
            })
        return rows


def listeners_for(topic: str, include_internal: bool = False) -> List[Dict[str, Any]]:
    """Subscriptions that would fire for ``topic`` (diagnostics / dashboards)."""
    key = _normalize_topic(topic)
    return [
        row for row in list_subscriptions(include_internal=include_internal)
        if _match(row["pattern"], key)
    ]


# ---------------------------------------------------------------------------
# XML event definitions — data/bus_events.xml (docs + warn-only validation)
# ---------------------------------------------------------------------------

_VALID_FIELD_TYPES = {"int", "float", "bool", "str", "list"}


def _resolve_defs_path(path: str) -> str:
    """Resolve defs path relative to cwd or project root."""
    if Path(path).is_absolute() and Path(path).is_file():
        return path
    candidate = Path(path)
    if candidate.is_file():
        return str(candidate)
    project_root = Path(__file__).resolve().parents[2]
    return str(project_root / path)


def load_event_defs(path: str = "data/bus_events.xml", use_cache: bool = True) -> Dict[str, _EventDef]:
    """Load known topic definitions from XML (empty dict on failure, with warning)."""
    global _EVENT_DEFS, _DEFS_PATH
    resolved = _resolve_defs_path(path)
    if use_cache and _DEFS_PATH == resolved and _EVENT_DEFS:
        return dict(_EVENT_DEFS)

    from game.core.xml_loader import get_child_elements, load_xml_file  # lazy, avoids cycles

    root = load_xml_file(resolved, strict=False)
    if root is None:
        _warn(f"Could not load bus event definitions from {resolved}, using empty registry")
        _EVENT_DEFS, _DEFS_PATH = {}, resolved
        return {}

    defs: Dict[str, _EventDef] = {}
    for event_el in get_child_elements(root, "event"):
        raw_topic = (event_el.get("topic") or "").strip()
        if not raw_topic:
            _warn("Bus defs: <event> missing topic=, skipping")
            continue
        topic = raw_topic.lower()
        description = ""
        desc_el = event_el.find("description")
        if desc_el is not None and desc_el.text:
            description = desc_el.text.strip()
        fields: List[_FieldDef] = []
        for field_el in get_child_elements(event_el, "field"):
            name = (field_el.get("name") or "").strip()
            if not name:
                _warn(f"Bus defs: event '{topic}' has <field> missing name=, skipping")
                continue
            ftype = (field_el.get("type") or "str").strip().lower()
            if ftype not in _VALID_FIELD_TYPES:
                _warn(f"Bus defs: event '{topic}' field '{name}' has unknown type '{ftype}', using str")
                ftype = "str"
            required = (field_el.get("required") or "false").strip().lower() in ("true", "1", "yes")
            fields.append(_FieldDef(name=name, type=ftype, required=required))
        if topic in defs:
            _warn(f"Duplicate bus event definition '{topic}', overwriting previous entry")
        defs[topic] = _EventDef(topic=topic, description=description, fields=fields)

    _EVENT_DEFS, _DEFS_PATH = defs, resolved
    return dict(defs)


def get_event_def(topic: str) -> Optional[Dict[str, Any]]:
    """Return a topic's definition as plain dict, or None if unknown."""
    if not _EVENT_DEFS:
        load_event_defs()
    key = topic.strip().lower() if isinstance(topic, str) else ""
    defn = _EVENT_DEFS.get(key)
    if defn is None:
        return None
    return {
        "topic": defn.topic,
        "description": defn.description,
        "fields": [{"name": f.name, "type": f.type, "required": f.required} for f in defn.fields],
    }


def list_event_topics() -> List[str]:
    """Return sorted known topic names from the XML registry."""
    if not _EVENT_DEFS:
        load_event_defs()
    return sorted(_EVENT_DEFS.keys())


def clear_cache() -> None:
    """Clear cached XML definitions (useful for tests)."""
    global _EVENT_DEFS, _DEFS_PATH
    _EVENT_DEFS = {}
    _DEFS_PATH = None


def _check_type(value: Any, ftype: str) -> bool:
    """Loose type check for validation (int/float accept numeric strings)."""
    if ftype == "str":
        return isinstance(value, str)
    if ftype == "bool":
        return isinstance(value, bool)
    if ftype == "list":
        return isinstance(value, (list, tuple))
    if ftype == "int":
        if isinstance(value, bool):
            return False
        if isinstance(value, int):
            return True
        if isinstance(value, str):
            try:
                int(value.strip())
                return True
            except ValueError:
                return False
        return False
    if ftype == "float":
        if isinstance(value, bool):
            return False
        if isinstance(value, (int, float)):
            return True
        if isinstance(value, str):
            try:
                float(value.strip())
                return True
            except ValueError:
                return False
        return False
    return True


def validate(topic: str, payload: Any) -> Tuple[bool, List[str]]:
    """Check payload against the XML def (unknown topic or non-dict = no constraint).

    Returns:
        (True, []) when fine; (False, [errors]) on missing-required / bad-type.
        Callers warn but still deliver — validation never blocks.
    """
    if not _EVENT_DEFS:
        load_event_defs()
    key = topic.strip().lower() if isinstance(topic, str) else ""
    defn = _EVENT_DEFS.get(key)
    if defn is None or not isinstance(payload, dict):
        return True, []
    errors: List[str] = []
    for f in defn.fields:
        if f.name not in payload:
            if f.required:
                errors.append(f"missing required field '{f.name}'")
        elif not _check_type(payload[f.name], f.type):
            errors.append(f"field '{f.name}' should be {f.type}, got {type(payload[f.name]).__name__}")
    return (len(errors) == 0), errors


# ---------------------------------------------------------------------------
# ECS hook — attach without editing any ecs file (opt-in, fully detachable)
# ---------------------------------------------------------------------------

def attach_world(
    world,
    prefix: str = "ecs",
    emit_create: bool = True,
    emit_destroy: bool = True,
    emit_components: bool = False,
) -> Callable[[], None]:
    """Wrap a World's methods so entity changes shout onto the bus.

    Topics: `{prefix}.entity_created {entity_id}`,
    `{prefix}.entity_destroyed {entity_id}`,
    optional `{prefix}.component_added {entity_id, type}` /
    `{prefix}.component_removed {entity_id, type}`.

    No ecs file is modified — wrappers live on the instance and detach()
    restores the originals. Attaching twice returns the same detach handle.
    """
    if getattr(world, "_mtt_bus_attached", False):
        existing = getattr(world, "_mtt_bus_detach", None)
        if callable(existing):
            return existing

    pref = (prefix or "ecs").strip().lower()
    orig_create = world.create_entity
    orig_destroy = world.destroy_entity
    orig_add = world.add_component
    orig_remove = world.remove_component

    def _create_wrapped():
        eid = orig_create()
        if emit_create:
            try:
                emit(f"{pref}.entity_created", {"entity_id": eid}, source="bus.ecs")
            except Exception:
                pass
        return eid

    def _destroy_wrapped(entity_id):
        ok = orig_destroy(entity_id)
        if ok and emit_destroy:
            try:
                emit(f"{pref}.entity_destroyed", {"entity_id": int(entity_id)}, source="bus.ecs")
            except Exception:
                pass
        return ok

    def _add_wrapped(entity_id, component):
        result = orig_add(entity_id, component)
        if emit_components:
            try:
                emit(f"{pref}.component_added",
                     {"entity_id": int(entity_id), "type": type(component).__name__},
                     source="bus.ecs")
            except Exception:
                pass
        return result

    def _remove_wrapped(entity_id, comp_type):
        ok = orig_remove(entity_id, comp_type)
        if ok and emit_components:
            try:
                name = comp_type if isinstance(comp_type, str) else getattr(comp_type, "__name__", str(comp_type))
                emit(f"{pref}.component_removed",
                     {"entity_id": int(entity_id), "type": name},
                     source="bus.ecs")
            except Exception:
                pass
        return ok

    world.create_entity = _create_wrapped  # type: ignore[method-assign]
    world.destroy_entity = _destroy_wrapped  # type: ignore[method-assign]
    if emit_components:
        world.add_component = _add_wrapped  # type: ignore[method-assign]
        world.remove_component = _remove_wrapped  # type: ignore[method-assign]

    def _detach() -> None:
        try:
            world.create_entity = orig_create  # type: ignore[method-assign]
            world.destroy_entity = orig_destroy  # type: ignore[method-assign]
            world.add_component = orig_add  # type: ignore[method-assign]
            world.remove_component = orig_remove  # type: ignore[method-assign]
        except Exception:
            pass
        try:
            world._mtt_bus_attached = False  # type: ignore[attr-defined]
        except Exception:
            pass

    try:
        world._mtt_bus_attached = True  # type: ignore[attr-defined]
        world._mtt_bus_detach = _detach  # type: ignore[attr-defined]
    except Exception:
        pass
    return _detach


# WorldBusSystem needs the ECS System base; import lazily so a broken ecs
# install can't take the whole bus down (bus core stays usable).
try:
    from game.core.ecs.system import System as _EcsSystem
except Exception:
    _EcsSystem = None  # type: ignore[assignment]


if _EcsSystem is not None:
    class WorldBusSystem(_EcsSystem):
        """ECS System that emits `{prefix}.tick {dt}` every World.update().

        Usage: world.add_system(WorldBusSystem()) — then any bus subscriber
        to "ecs.tick" runs once per tick. Priority defaults very high so it
        runs after game logic (set priority=0 to run first instead).
        """

        def __init__(self, prefix: str = "ecs", priority: int = 9999) -> None:
            super().__init__(name="WorldBusSystem", priority=priority)
            self.prefix = (prefix or "ecs").strip().lower()

        def update(self, world, dt: float = 0.0) -> None:
            try:
                emit(f"{self.prefix}.tick", {"dt": float(dt)}, source="bus.ecs")
            except Exception as exc:
                _warn(f"WorldBusSystem emit failed: {exc}")
else:  # pragma: no cover - ecs.system missing is unexpected
    class WorldBusSystem:  # type: ignore[no-redef]
        """Placeholder when game.core.ecs is unavailable (bus core still works)."""
        def __init__(self, *a: Any, **k: Any) -> None:
            raise ImportError("game.core.ecs.system is unavailable, WorldBusSystem needs ECS")


# ---------------------------------------------------------------------------
# Output bridge — forward bus events to the player-visible output bus (opt-in)
# ---------------------------------------------------------------------------

def enable_output_bridge(
    pattern: str = "**",
    level: str = "info",
    channel: str = "general",
    source_prefix: str = "bus",
) -> Callable[[], None]:
    """Forward matching bus events to game.core.output (dashboards see them).

    Off by default — call once during startup if you want bus traffic visible
    in Dashboard consoles. Returns an unsubscribe callable; keep it if you
    want to disable later (or call disable_output_bridge()).
    """
    pattern = _normalize_pattern(pattern)
    lvl = level.strip().lower() if isinstance(level, str) else "info"
    ch = channel.strip().lower() if isinstance(channel, str) else "general"
    pref = source_prefix.strip() if isinstance(source_prefix, str) and source_prefix.strip() else "bus"

    def _forward(event: Event) -> None:
        try:
            from game.core.output import print_to_user as _ptu
            _ptu(f"[{event.topic}] {event.payload}", level=lvl, channel=ch, source=f"{pref}.{event.source}")
        except Exception:
            pass

    unsub = subscribe(pattern, _forward)
    with _lock:
        _bridge_unsubs.append(unsub)

    def _disable() -> None:
        try:
            unsub()
        except Exception:
            pass
        try:
            with _lock:
                if unsub in _bridge_unsubs:
                    _bridge_unsubs.remove(unsub)
        except Exception:
            pass

    return _disable


def disable_output_bridge() -> int:
    """Remove all output-bridge forwarders. Returns how many were removed."""
    with _lock:
        pending = list(_bridge_unsubs)
        _bridge_unsubs.clear()
    n = 0
    for unsub in pending:
        try:
            unsub()
            n += 1
        except Exception:
            pass
    return n


# ---------------------------------------------------------------------------
# Test isolation
# ---------------------------------------------------------------------------

def _reset_for_tests() -> None:
    """Clear subscriptions, queue, history, sticky, ids, bridges (not XML defs)."""
    global _next_id, _next_seq
    with _lock:
        _subscriptions.clear()
        _queue.clear()
        _history.clear()
        _sticky.clear()
        _bridge_unsubs.clear()
        _next_id = 1
        _next_seq = 1


# ---------------------------------------------------------------------------
# Dashboard commands (bus.*) — auto-discovered via command_registry
# ---------------------------------------------------------------------------

try:
    from game.core.command_registry import command as _command

    @_command("bus.emit", "Emit a bus event immediately", category="player")
    def _bus_emit_cmd(topic: str, payload: Any = None, source: str = "dashboard") -> Dict[str, Any]:
        """Emit a bus event. Returns the event as a dict."""
        return emit(topic, payload if payload is not None else {}, source=source or "dashboard").as_dict()

    @_command("bus.post", "Queue a bus event for later drain()", category="player")
    def _bus_post_cmd(topic: str, payload: Any = None, source: str = "dashboard") -> Dict[str, Any]:
        """Queue a bus event. Returns the queued event as a dict."""
        return post(topic, payload if payload is not None else {}, source=source or "dashboard").as_dict()

    @_command("bus.drain", "Deliver queued bus events", category="player")
    def _bus_drain_cmd(limit: Optional[int] = None) -> int:
        """Deliver queued events FIFO. Returns count delivered."""
        return drain(limit)

    @_command("bus.history", "Query recent bus events", category="player")
    def _bus_history_cmd(pattern: str = "**", limit: int = 50, since_id: int = 0) -> List[Dict[str, Any]]:
        """Return recent events (newest last) as dicts."""
        return history(pattern or "**", limit, since_id)

    @_command("bus.topics", "List known event topics + live subscriptions", category="player")
    def _bus_topics_cmd() -> Dict[str, Any]:
        """Return {"events": [defs], "subscriptions": [...], "queued": n}."""
        defs = []
        for topic in list_event_topics():
            info = get_event_def(topic)
            if info is not None:
                defs.append(info)
        return {"events": defs, "subscriptions": list_subscriptions(), "queued": queue_size()}

    @_command("bus.sticky", "Get the latest sticky event for a topic", category="player")
    def _bus_sticky_cmd(topic: str) -> Optional[Dict[str, Any]]:
        """Return the sticky event dict for an exact topic, or None."""
        return get_sticky(topic)

    @_command("bus.clear_queue", "Drop all queued bus events (dev)", category="dev")
    def _bus_clear_queue_cmd() -> int:
        """Drop queued events. Returns count dropped."""
        return clear_queue()

    @_command("bus.clear_sticky", "Clear sticky bus events (dev)", category="dev")
    def _bus_clear_sticky_cmd(topic: Optional[str] = None) -> int:
        """Clear one sticky topic (or all when omitted). Returns count cleared."""
        return clear_sticky(topic)
except Exception:
    pass


__all__ = [
    "Event",
    "subscribe",
    "unsubscribe",
    "emit",
    "post",
    "drain",
    "queue_size",
    "clear_queue",
    "get_sticky",
    "clear_sticky",
    "history",
    "replay",
    "clear_history",
    "listener_count",
    "list_subscriptions",
    "listeners_for",
    "matches",
    "load_event_defs",
    "get_event_def",
    "list_event_topics",
    "clear_cache",
    "validate",
    "attach_world",
    "WorldBusSystem",
    "enable_output_bridge",
    "disable_output_bridge",
    "_reset_for_tests",
]
