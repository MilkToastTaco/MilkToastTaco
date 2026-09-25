"""
MTT Python <-> Rust bridge — JSON Lines over stdin/stdout.

The Rust launcher spawns this as a child process and talks to the whole
Python backend (command registry + event bus) without PyO3 or embedding:

    python game/core/bridge.py          # cwd = project root (MilkToastTaco/)

Wire protocol (v1, UTF-8, one JSON object per line):

  Rust -> Python (requests, always carry an "id"):
    {"id": 1, "op": "ping"}
    {"id": 2, "op": "list", "category": "player"}            # list commands
    {"id": 3, "op": "call", "command": "player.move",
     "args": {"player_id": 1, "pos": [10, 0, 5]}}            # run a command
    {"id": 4, "op": "emit", "topic": "save.game_saved",
     "payload": {...}}                                      # emit bus event
    {"id": 5, "op": "subscribe", "pattern": "save.**"}       # forward bus events
    {"id": 6, "op": "unsubscribe", "pattern": "save.**"}
    {"id": 7, "op": "history", "pattern": "**", "limit": 50} # bus history
    {"id": 8, "op": "shutdown"}                              # clean exit

  Python -> Rust:
    {"type": "ready", "backend": "mtt-python", "version": 1}  # first line on boot
    {"id": 3, "status": "success", "result": ..., "command": "player.move"}
    {"id": 3, "status": "error", "message": "..."}
    {"type": "event", "topic": "...", "payload": ...,        # forwarded bus event
     "source": "...", "timestamp": "...", "id": ...}
    {"type": "error", "message": "..."}                      # malformed input line

Rules:
- Every request gets exactly one response frame with the same "id".
- Event frames never carry an "id" (ids are strictly request/response).
- stdout is RESERVED for protocol frames. MTT systems print to stdout
  freely, so dispatch runs with sys.stdout redirected to stderr; only the
  bridge's framed writer touches the real stdout. All logs go to stderr.
- JSON encoding uses default=str, so exotic command results degrade to
  strings instead of killing the stream.
"""

from __future__ import annotations

import contextlib
import io
import json
import sys
import threading
from pathlib import Path
from typing import Any, Dict, List, Optional

BRIDGE_VERSION = 1

# -- path bootstrap: allow `python game/core/bridge.py` from the project root
# as well as `python -m game.core.bridge` (both end up with the root on path).
_PROJECT_ROOT = Path(__file__).resolve().parents[2]
if str(_PROJECT_ROOT) not in sys.path:
    sys.path.insert(0, str(_PROJECT_ROOT))


def _log(msg: str) -> None:
    print(f"[bridge] {msg}", file=sys.stderr, flush=True)


class Bridge:
    """One stdio session: request loop + bus-event forwarding."""

    def __init__(self) -> None:
        from game.core import bus as _bus
        from game.core import command_registry as _commands

        self._bus = _bus
        self._commands = _commands
        self._out = sys.stdout  # real stdout; sys.stdout may be swapped during dispatch
        self._write_lock = threading.Lock()
        self._patterns: List[str] = ["**"]
        self._running = True
        # Forward every bus event; filter by our pattern set per event.
        _bus.subscribe("**", self._on_bus_event)

    # -- framing --------------------------------------------------------

    def send(self, obj: Dict[str, Any]) -> None:
        """Write one protocol frame to the real stdout (never raises)."""
        try:
            line = json.dumps(obj, default=str)
        except Exception as e:
            try:
                line = json.dumps({"type": "error", "message": f"encode failed: {e}"})
            except Exception:
                return
        try:
            with self._write_lock:
                self._out.write(line + "\n")
                self._out.flush()
        except Exception as e:
            _log(f"stdout write failed: {e}")
            self._running = False

    @contextlib.contextmanager
    def _stdout_guarded(self):
        """Redirect stray print()s to stderr so they can't corrupt the stream."""
        old = sys.stdout
        sys.stdout = sys.stderr  # type: ignore[assignment]
        try:
            yield
        finally:
            sys.stdout = old

    # -- bus forwarding --------------------------------------------------

    def _on_bus_event(self, event) -> None:
        try:
            for pattern in list(self._patterns):
                try:
                    if self._bus.matches(pattern, event.topic):
                        break
                except Exception:
                    continue
            else:
                return
            frame = event.as_dict()  # JSON-safe copy with id/topic/payload/...
            frame["type"] = "event"
            frame.pop("queued", None)  # transport noise; sticky flag stays
            frame.pop("replay", None)
            self.send(frame)
        except Exception as e:
            _log(f"event forward failed: {e}")

    # -- request handling -------------------------------------------------

    def handle(self, req: Dict[str, Any]) -> Optional[Dict[str, Any]]:
        """Dispatch one request dict. Returns the response frame (None = no reply)."""
        req_id = req.get("id")
        op = req.get("op")
        if not isinstance(op, str) or not op.strip():
            return {"id": req_id, "status": "error", "message": "missing 'op'"}
        op = op.strip().lower()

        if op == "ping":
            return {"id": req_id, "status": "success",
                    "result": {"backend": "mtt-python", "version": BRIDGE_VERSION}}
        if op == "shutdown":
            self._running = False
            return {"id": req_id, "status": "success", "result": "bye"}
        if op == "list":
            try:
                with self._stdout_guarded():
                    cmds = self._commands.list_commands(category=req.get("category"))
                return {"id": req_id, "status": "success", "result": {"commands": cmds}}
            except Exception as e:
                return {"id": req_id, "status": "error", "message": str(e)}
        if op == "call":
            command = req.get("command")
            args = req.get("args", {})
            if not isinstance(command, str) or not command.strip():
                return {"id": req_id, "status": "error", "message": "missing 'command'"}
            if not isinstance(args, dict):
                return {"id": req_id, "status": "error",
                        "message": "'args' must be an object"}
            try:
                with self._stdout_guarded():
                    result = self._commands.execute(command, **args)
                if not isinstance(result, dict):
                    result = {"status": "success", "result": result}
                return {"id": req_id, **result}
            except Exception as e:
                return {"id": req_id, "status": "error", "message": f"bridge call failed: {e}"}
        if op == "emit":
            topic = req.get("topic")
            if not isinstance(topic, str) or not topic.strip():
                return {"id": req_id, "status": "error", "message": "missing 'topic'"}
            payload = req.get("payload", {})
            try:
                with self._stdout_guarded():
                    event = self._bus.emit(topic, payload, source="bridge.rust")
                return {"id": req_id, "status": "success", "result": event.as_dict()}
            except Exception as e:
                return {"id": req_id, "status": "error", "message": str(e)}
        if op == "subscribe":
            pattern = req.get("pattern")
            if not isinstance(pattern, str) or not pattern.strip():
                return {"id": req_id, "status": "error", "message": "missing 'pattern'"}
            try:
                # Validate via a throwaway subscription (raises on bad pattern).
                self._bus.subscribe(pattern, lambda e: None)()
            except Exception as e:
                return {"id": req_id, "status": "error", "message": str(e)}
            pattern = pattern.strip().lower()
            if pattern not in self._patterns:
                self._patterns.append(pattern)
            return {"id": req_id, "status": "success",
                    "result": {"patterns": list(self._patterns)}}
        if op == "unsubscribe":
            pattern = req.get("pattern")
            if not isinstance(pattern, str) or not pattern.strip():
                return {"id": req_id, "status": "error", "message": "missing 'pattern'"}
            pattern = pattern.strip().lower()
            self._patterns = [p for p in self._patterns if p != pattern]
            # An empty set is valid: forward nothing (poll via history instead).
            return {"id": req_id, "status": "success",
                    "result": {"patterns": list(self._patterns)}}
        if op == "history":
            try:
                with self._stdout_guarded():
                    events = self._bus.history(pattern=req.get("pattern") or "**",
                                               limit=req.get("limit") or 50)
                return {"id": req_id, "status": "success", "result": {"events": events}}
            except Exception as e:
                return {"id": req_id, "status": "error", "message": str(e)}
        return {"id": req_id, "status": "error", "message": f"unknown op '{op}'"}

    # -- main loop --------------------------------------------------------

    def run(self) -> int:
        self.send({"type": "ready", "backend": "mtt-python", "version": BRIDGE_VERSION})
        _log("ready, reading requests from stdin")
        stdin = sys.stdin
        while self._running:
            try:
                line = stdin.readline()
            except Exception as e:
                _log(f"stdin read failed: {e}")
                break
            if line == "":
                _log("stdin EOF, exiting")  # Rust closed the pipe
                break
            line = line.strip()
            if not line:
                continue
            try:
                req = json.loads(line)
            except json.JSONDecodeError as e:
                self.send({"type": "error", "message": f"invalid JSON: {e}"})
                continue
            if not isinstance(req, dict):
                self.send({"type": "error", "message": "request must be a JSON object"})
                continue
            try:
                resp = self.handle(req)
            except Exception as e:
                resp = {"id": req.get("id"), "status": "error",
                        "message": f"bridge handler crashed: {e}"}
            if resp is not None:
                self.send(resp)
        return 0


def main() -> int:
    # Import here so the ready-frame contract holds even on slow first import.
    bridge = Bridge()
    return bridge.run()


if __name__ == "__main__":
    sys.exit(main())
