"""Subprocess tests for the Python<->Rust JSONL bridge (game/core/bridge.py).

Spawns the real bridge as a child process and speaks the wire protocol:
handshake, ping/list/call/emit, event forwarding + subscribe filtering,
malformed input, history, shutdown. Every stdout line must be valid JSON.
"""

import json
import queue
import subprocess
import sys
import threading
import unittest
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[3]
BRIDGE_SCRIPT = PROJECT_ROOT / "game" / "core" / "bridge.py"


class BridgeProc:
    """Manage one bridge child + framed JSONL exchange."""

    def __init__(self):
        self.proc = subprocess.Popen(
            [sys.executable, str(BRIDGE_SCRIPT)],
            cwd=str(PROJECT_ROOT),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self._frames: "queue.Queue[dict]" = queue.Queue()
        self._bad_lines: list = []
        self._reader = threading.Thread(target=self._read_loop, daemon=True)
        self._reader.start()
        # Handshake: first frame must be ready (no id).
        ready = self.next_frame(timeout=60)
        assert ready.get("type") == "ready", f"expected ready frame, got {ready}"
        assert ready.get("backend") == "mtt-python"

    def _read_loop(self):
        try:
            for line in self.proc.stdout:
                line = line.strip()
                if not line:
                    continue
                try:
                    self._frames.put(json.loads(line))
                except json.JSONDecodeError:
                    self._bad_lines.append(line)
        except Exception:
            pass

    def next_frame(self, timeout=30):
        return self._frames.get(timeout=timeout)

    def send(self, obj: dict):
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()

    def call(self, req: dict, timeout=30) -> dict:
        """Send a request, skip async event frames, return the matching response."""
        self.send(req)
        deadline = timeout
        while True:
            frame = self.next_frame(timeout=deadline)
            if frame.get("id") == req.get("id") and "status" in frame:
                return frame
            # Async event/error frames are stashed aside, not dropped silently.
            if not hasattr(self, "_async"):
                self._async = []
            self._async.append(frame)

    def drain_async(self):
        out = list(getattr(self, "_async", []))
        self._async = []
        while True:
            try:
                out.append(self._frames.get_nowait())
            except queue.Empty:
                return out

    def close(self):
        try:
            self.send({"id": 999999, "op": "shutdown"})
            self.proc.wait(timeout=15)
        except Exception:
            self.proc.kill()
        try:
            self.proc.stdin.close()
        except Exception:
            pass

    def assert_all_json(self):
        self.assertEqual(self._bad_lines, [])


class TestBridge(unittest.TestCase):
    def setUp(self):
        self.b = BridgeProc()

    def tearDown(self):
        errs = list(self.b._bad_lines)
        self.b.close()
        self.assertEqual(errs, [], f"non-JSON lines on stdout: {errs[:3]}")

    def test_ping(self):
        resp = self.b.call({"id": 1, "op": "ping"})
        self.assertEqual(resp["status"], "success")
        self.assertEqual(resp["result"]["backend"], "mtt-python")

    def test_list_commands(self):
        resp = self.b.call({"id": 1, "op": "list", "category": "player"})
        self.assertEqual(resp["status"], "success")
        names = [c["name"] for c in resp["result"]["commands"]]
        self.assertIn("bus.topics", names)

    def test_call_and_unknown_command(self):
        resp = self.b.call({"id": 1, "op": "call", "command": "bus.topics", "args": {}})
        self.assertEqual(resp["status"], "success")
        self.assertIn("subscriptions", resp["result"])
        err = self.b.call({"id": 2, "op": "call", "command": "nope.nope", "args": {}})
        self.assertEqual(err["status"], "error")
        self.assertIn("Unknown command", err["message"])

    def test_emit_forwards_event(self):
        self.b.drain_async()
        resp = self.b.call({"id": 1, "op": "emit", "topic": "test.bridge_hello",
                             "payload": {"n": 7}})
        self.assertEqual(resp["status"], "success")
        # The forwarded event frame arrives async (default pattern "**").
        found = None
        for frame in self.b.drain_async():
            if frame.get("type") == "event" and frame.get("topic") == "test.bridge_hello":
                found = frame
        self.assertIsNotNone(found, "expected forwarded event frame")
        self.assertEqual(found["payload"], {"n": 7})

    def test_subscribe_filtering(self):
        # Narrow forwarding to save.** only.
        self.b.call({"id": 1, "op": "unsubscribe", "pattern": "**"})
        r = self.b.call({"id": 2, "op": "subscribe", "pattern": "save.**"})
        self.assertEqual(r["result"]["patterns"], ["save.**"])
        self.b.drain_async()
        self.b.call({"id": 3, "op": "emit", "topic": "test.noise", "payload": {}})
        self.b.call({"id": 4, "op": "emit", "topic": "save.game_saved",
                     "payload": {"mode": "career", "path": "x"}})
        topics = [f.get("topic") for f in self.b.drain_async()
                  if f.get("type") == "event"]
        self.assertNotIn("test.noise", topics)
        self.assertIn("save.game_saved", topics)

    def test_malformed_and_unknown_op(self):
        self.b.proc.stdin.write("this is not json\n")
        self.b.proc.stdin.flush()
        frame = self.b.next_frame(timeout=30)
        self.assertEqual(frame.get("type"), "error")
        resp = self.b.call({"id": 1, "op": "frobnicate"})
        self.assertEqual(resp["status"], "error")

    def test_history(self):
        self.b.call({"id": 1, "op": "emit", "topic": "test.hist_me", "payload": {}})
        resp = self.b.call({"id": 2, "op": "history", "pattern": "test.hist_me", "limit": 5})
        self.assertEqual(resp["status"], "success")
        self.assertTrue(any(e["topic"] == "test.hist_me"
                            for e in resp["result"]["events"]))


if __name__ == "__main__":
    unittest.main()
