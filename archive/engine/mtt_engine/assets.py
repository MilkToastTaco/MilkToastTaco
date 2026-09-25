"""MTT Engine assets — thin data access over game/core/xml_loader.

The engine never parses XML directly; it goes through the shared loader so
all files get the same graceful-fallback behaviour as every other MTT data
file. No hardcoded specs live here.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any, Dict, List, Optional
import xml.etree.ElementTree as ET

# engine/mtt_engine/assets.py -> parents[2] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[2]
_DATA_DIR = _PROJECT_ROOT / "data"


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


def data_dir() -> str:
    """Return the data/ directory path (string, for dashboards)."""
    return str(_DATA_DIR)


def load_xml(rel_path: str, strict: bool = False) -> Optional[ET.Element]:
    """Load a data/ XML file (e.g. "bus_events.xml"). None on failure."""
    try:
        from game.core.xml_loader import load_xml_file as _load
        path = str(_DATA_DIR / rel_path) if not Path(rel_path).is_absolute() else rel_path
        return _load(path, strict=strict)
    except Exception as exc:
        _warn(f"engine assets: load {rel_path} failed ({exc})")
        return None


def list_data_files(pattern: str = "*.xml") -> List[str]:
    """List top-level data/ files matching pattern (sorted names)."""
    try:
        return sorted(p.name for p in _DATA_DIR.glob(pattern) if p.is_file())
    except Exception as exc:
        _warn(f"engine assets: list failed ({exc})")
        return []


def info() -> Dict[str, Any]:
    """Dashboard-friendly asset summary (data dir + file count)."""
    files = list_data_files()
    return {"data_dir": str(_DATA_DIR), "files": len(files), "names": files[:50]}


__all__ = ["data_dir", "load_xml", "list_data_files", "info"]
