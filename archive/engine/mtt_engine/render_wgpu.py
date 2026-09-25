"""MTT Engine wgpu renderer — Python side (scene handoff + launcher).

The real renderer is the Rust binary `mtt_cube` (engine/native/src/bin/).
Handoff is file-based: Python writes a scene snapshot to JSON, the binary
watches it (`mtt_cube --scene file.json`, ~2Hz reload) and draws one cube
per entity. Same polling spirit as the vehicle dyno's 4Hz loop — simple,
debuggable, no FFI. Stdlib only, import-safe, never spawns on import.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Dict

# engine/mtt_engine/render_wgpu.py -> parents[2] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[2]
_NATIVE_DIR = _PROJECT_ROOT / "engine" / "native"
_MANIFEST = _NATIVE_DIR / "Cargo.toml"
_DEBUG_BIN = _NATIVE_DIR / "target" / "debug" / (
    "mtt_cube.exe" if sys.platform.startswith("win") else "mtt_cube"
)
_RELEASE_BIN = _NATIVE_DIR / "target" / "release" / (
    "mtt_cube.exe" if sys.platform.startswith("win") else "mtt_cube"
)


def _warn(message: str) -> None:
    """Warn without ever raising."""
    try:
        from game.core.systems.orchestrator import warning as _orch_warn
        _orch_warn(str(message))
    except Exception:
        try:
            print(f"WARNING: {message}")
        except Exception:
            pass


def cube_binary() -> str | None:
    """Return the built mtt_cube path if present (release preferred), else None."""
    try:
        if _RELEASE_BIN.is_file():
            return str(_RELEASE_BIN)
        if _DEBUG_BIN.is_file():
            return str(_DEBUG_BIN)
    except Exception:
        pass
    return None


def how_to_run() -> Dict[str, Any]:
    """Dashboard-friendly run instructions (binary path + cargo fallback)."""
    binary = cube_binary()
    return {
        "binary": binary,
        "built": binary is not None,
        "run_binary": binary or "<not built yet>",
        "run_cargo": "cargo run --manifest-path engine/native --bin mtt_cube",
        "manifest": str(_MANIFEST),
    }


def launch_cube() -> Dict[str, Any]:
    """Spawn the cube window (non-blocking Popen). Never raises.

    Returns {"status": "success", "pid": N} or {"status": "error", ...}.
    Falls back to a clear build hint when the binary isn't built yet.
    """
    binary = cube_binary()
    if binary is None:
        return {
            "status": "error",
            "message": "mtt_cube not built yet. Run: cargo run --manifest-path engine/native --bin mtt_cube",
            **how_to_run(),
        }
    try:
        # DEVNULL: the window holds no pipes open, so the launcher returns
        # immediately instead of hanging until the cube window closes.
        proc = subprocess.Popen(
            [binary],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )  # non-blocking: window lives on its own
        return {"status": "success", "pid": proc.pid, "binary": binary}
    except Exception as exc:
        _warn(f"render_wgpu: launch failed ({exc})")
        return {"status": "error", "message": str(exc), "binary": binary}


def run() -> Dict[str, Any]:
    """Entry point: print status, then launch the demo cube. Returns launch result."""
    info = how_to_run()
    print(f"mtt_cube built: {info['built']} ({info['run_binary']})")
    if not info["built"]:
        print(f"Build it with: {info['run_cargo']}")
        return {"status": "error", "message": "binary not built", **info}
    print("Launching cube window (close it or press Esc to quit)...")
    result = launch_cube()
    print(f"launch: {result.get('status')} (pid {result.get('pid')})")
    return result


def default_scene_path() -> str:
    """Temp-dir scene file shared by writer + watcher (no repo pollution)."""
    return str(Path(tempfile.gettempdir()) / "mtt_scene.json")


def write_scene_file(world: Any = None, path: str | None = None) -> Dict[str, Any]:
    """Snapshot the ECS world to a scene JSON file the Rust watcher reads.

    Args:
        world: ECS World (None = shared default world).
        path: destination file (None = temp-dir mtt_scene.json).

    Returns:
        {"status": "success", "path": ..., "entities": N} (never raises).
    """
    from engine.mtt_engine.scene import build_snapshot

    dest = str(path or default_scene_path())
    try:
        snap = build_snapshot(world)
        entities = snap.get("entities", []) if isinstance(snap, dict) else []
        with open(dest, "w", encoding="utf-8") as handle:
            json.dump({"entities": entities}, handle)
        return {"status": "success", "path": dest, "entities": len(entities)}
    except Exception as exc:
        _warn(f"render_wgpu: scene write failed ({exc})")
        return {"status": "error", "message": str(exc), "path": dest, "entities": 0}


def launch_scene(world: Any = None, path: str | None = None) -> Dict[str, Any]:
    """Write the current scene, then spawn the watcher window (non-blocking).

    Returns {"status": "success", "pid": N, "path": ...} or error dict.
    """
    written = write_scene_file(world, path)
    if written.get("status") != "success":
        return written
    binary = cube_binary()
    if binary is None:
        return {
            "status": "error",
            "message": "mtt_cube not built yet. Run: cargo run --manifest-path engine/native --bin mtt_cube",
            **how_to_run(),
        }
    try:
        # Detached stdio: launcher returns at once, window lives on its own.
        proc = subprocess.Popen(
            [binary, "--scene", written["path"]],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return {"status": "success", "pid": proc.pid, "binary": binary,
                "path": written["path"], "entities": written["entities"]}
    except Exception as exc:
        _warn(f"render_wgpu: scene launch failed ({exc})")
        return {"status": "error", "message": str(exc), "binary": binary}


def follow_scene(engine: Any = None, ticks: int = 120, hz: float = 4.0,
                 path: str | None = None) -> Dict[str, Any]:
    """Drive the watcher live: tick the engine, rewrite the scene file each step.

    Blocking helper for demos/tests — open `launch_scene()` first (or pass a
    path the watcher already follows), then this keeps it fresh at `hz`.
    Returns {"status": "success", "ticks": done, "path": ...}.
    """
    from engine.mtt_engine.loop import get_engine

    eng = engine or get_engine()
    try:
        total = max(1, int(ticks))
    except (TypeError, ValueError):
        total = 120
    try:
        rate = min(30.0, max(0.5, float(hz)))
    except (TypeError, ValueError):
        rate = 4.0
    dest = str(path or default_scene_path())
    world = getattr(eng, "world", None)
    done = 0
    try:
        step = 1.0 / rate
    except ZeroDivisionError:
        step = 0.25
    for _ in range(total):
        try:
            eng.tick()
        except Exception as exc:
            _warn(f"render_wgpu: follow tick failed ({exc})")
        write_scene_file(world, dest)
        done += 1
        try:
            time.sleep(step)
        except Exception:
            break
    return {"status": "success", "ticks": done, "path": dest}


def check_scene(path: str | None = None) -> Dict[str, Any]:
    """Headless-validate a scene file via the binary (`--check`, no window).

    Returns {"status": "success", "output": ...} or error dict. Never raises.
    """
    dest = str(path or default_scene_path())
    if not Path(dest).is_file():
        return {"status": "error", "message": f"scene file not found: {dest}", "path": dest}
    binary = cube_binary()
    if binary is None:
        return {"status": "error", "message": "mtt_cube not built yet", "path": dest}
    try:
        proc = subprocess.run(
            [binary, "--check", dest],
            capture_output=True, text=True, timeout=15,
        )
        output = (proc.stdout or proc.stderr or "").strip()
        if proc.returncode == 0:
            return {"status": "success", "output": output, "path": dest}
        return {"status": "error", "message": output or f"exit {proc.returncode}", "path": dest}
    except Exception as exc:
        _warn(f"render_wgpu: check failed ({exc})")
        return {"status": "error", "message": str(exc), "path": dest}


def launch_scene_file(path: str | None = None) -> Dict[str, Any]:
    """Spawn the watcher on an existing scene file (no rewrite, non-blocking).

    Unlike launch_scene() this never touches the file — for callers like the
    launcher where no sim is running and overwriting would blank the view.
    Returns {"status": "success", "pid": N, "path": ...} or error dict.
    """
    dest = str(path or default_scene_path())
    if not Path(dest).is_file():
        return {
            "status": "error",
            "message": f"scene file not found: {dest} (write one via write_scene_file first)",
            "path": dest,
        }
    binary = cube_binary()
    if binary is None:
        return {
            "status": "error",
            "message": "mtt_cube not built yet. Run: cargo run --manifest-path engine/native --bin mtt_cube",
            **how_to_run(),
        }
    try:
        # Detached stdio: launcher returns at once, window lives on its own.
        proc = subprocess.Popen(
            [binary, "--scene", dest],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return {"status": "success", "pid": proc.pid, "binary": binary, "path": dest}
    except Exception as exc:
        _warn(f"render_wgpu: scene-file launch failed ({exc})")
        return {"status": "error", "message": str(exc), "binary": binary, "path": dest}


__all__ = ["cube_binary", "how_to_run", "launch_cube", "run",
           "default_scene_path", "write_scene_file", "launch_scene",
           "launch_scene_file", "follow_scene", "check_scene"]


if __name__ == "__main__":
    run()
