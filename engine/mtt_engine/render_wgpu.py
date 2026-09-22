"""MTT Engine wgpu renderer — Python side (thin launcher + status).

The real renderer is the Rust binary `mtt_cube` (engine/native/src/bin/).
This module only locates/launches it so dashboards and the engine can treat
"wgpu cube" like any other backend later. Stdlib only, import-safe, never
spawns anything on import. Long-term this grows into a RendererProvider that
receives scene diffs; for now it proves the binary exists and runs.
"""

from __future__ import annotations

import subprocess
import sys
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
    """Entry point: print status, then launch the cube window. Returns launch result."""
    info = how_to_run()
    print(f"mtt_cube built: {info['built']} ({info['run_binary']})")
    if not info["built"]:
        print(f"Build it with: {info['run_cargo']}")
        return {"status": "error", "message": "binary not built", **info}
    print("Launching cube window (close it or press Esc to quit)...")
    result = launch_cube()
    print(f"launch: {result.get('status')} (pid {result.get('pid')})")
    return result


__all__ = ["cube_binary", "how_to_run", "launch_cube", "run"]


if __name__ == "__main__":
    run()
