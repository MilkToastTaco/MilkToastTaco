"""MTT Vehicle entity — the runtime instance created by vehicle_system.spawn().

A Vehicle is a plain dataclass (NOT an ECS entity yet — ECS migration is
planned later). It holds live state: position, speed, inputs, fuel, damage.
Static specs (mass, power, tank size) live under data/vehicles/ (one folder
per family, one XML per model year) and are looked up by def_id; the model
year + family are snapshotted onto the instance so a def edit or rename
never mutates live vehicles.
"""

from __future__ import annotations

from dataclasses import dataclass, field, asdict
from typing import Any, Dict, List, Optional


def _f(value: Any, default: float = 0.0) -> float:
    """Coerce to float, falling back to default (save-load grace)."""
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def _clamp01(value: Any) -> float:
    """Clamp throttle/brake input into 0..1."""
    try:
        v = float(value)
    except (TypeError, ValueError):
        return 0.0
    return max(0.0, min(1.0, v))


@dataclass
class Vehicle:
    """One simulated vehicle instance."""

    instance_id: str  # unique per spawn, e.g. "veh_ab12cd34"
    def_id: str  # model id from data/vehicles/, e.g. "2020_volvo_fh"
    name: str = ""
    year: Optional[int] = None  # model year snapshot (None = unyearly/unknown)
    family: str = ""  # vehicle line/folder, e.g. "volvo_fh"
    # Kinematics (world units, same as player_manager positions).
    pos: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    heading_deg: float = 0.0  # 0 = +x, turns toward +y
    speed_ms: float = 0.0  # signed forward speed
    # Driver inputs (set via vehicle_controller / vehicle.input command).
    throttle: float = 0.0  # 0..1
    brake: float = 0.0  # 0..1
    steering: float = 0.0  # -1..1
    # Engine + fuel live state.
    engine_on: bool = False
    fuel_l: float = 0.0
    odometer_km: float = 0.0
    # Coolant temperature in C (engine simulator thermal model; spawns at
    # ambient and integrates toward equilibrium in tick()). Save-persisted.
    coolant_temp_c: float = 15.0
    # Per-part damage 0..100 (see vehicle_damage.py for weights).
    damage: Dict[str, float] = field(default_factory=dict)
    # Loaded cargo [{"cargo_id":..., "amount":...}] (m3 bulk, count units).
    # Lives here (not the cargo module) so vehicle_sim saves carry it and
    # the future delivery-job system reads one place. See cargo.py.
    cargo: List[Dict[str, Any]] = field(default_factory=list)

    def to_dict(self) -> Dict[str, Any]:
        """Return a JSON-safe snapshot (used by save provider + commands)."""
        d = asdict(self)
        d["pos"] = [float(self.pos[0]), float(self.pos[1]), float(self.pos[2])]
        return d

    @classmethod
    def from_dict(cls, data: Dict[str, Any]) -> "Vehicle":
        """Rebuild from a dict; one corrupt field falls back, never raises."""
        if not isinstance(data, dict):
            raise ValueError(f"vehicle data must be a dict, got {type(data).__name__}")
        pos = data.get("pos", [0.0, 0.0, 0.0])
        try:
            pos = [float(pos[0]), float(pos[1]), float(pos[2])]
        except (TypeError, ValueError, IndexError):
            pos = [0.0, 0.0, 0.0]
        dmg = data.get("damage", {})
        clean_dmg: Dict[str, float] = {}
        if isinstance(dmg, dict):
            for k, v in dmg.items():
                clean_dmg[str(k)] = max(0.0, min(100.0, _f(v, 0.0)))
        # Cargo rows: keep id + positive amount, drop junk (never fail load).
        clean_cargo: List[Dict[str, Any]] = []
        raw_cargo = data.get("cargo", [])
        if isinstance(raw_cargo, list):
            for row in raw_cargo:
                if not isinstance(row, dict):
                    continue
                cid = str(row.get("cargo_id", "") or "")
                try:
                    amt = float(row.get("amount", 0))
                except (TypeError, ValueError):
                    continue
                if cid and amt > 0:
                    clean_cargo.append({"cargo_id": cid, "amount": amt})
        # Year is optional (old saves predate it): coerce plausible years,
        # fall back to None rather than failing the whole row.
        year: Optional[int] = None
        raw_year = data.get("year", None)
        if raw_year is not None and str(raw_year).strip() != "":
            try:
                y = int(float(str(raw_year).strip()))
                year = y if 1886 <= y <= 2100 else None
            except (TypeError, ValueError):
                year = None
        veh = cls(
            instance_id=str(data.get("instance_id", "")),
            def_id=str(data.get("def_id", "")),
            name=str(data.get("name", "")),
            year=year,
            family=str(data.get("family", "") or ""),
            pos=pos,
            heading_deg=_f(data.get("heading_deg", 0.0)),
            speed_ms=_f(data.get("speed_ms", 0.0)),
            throttle=_clamp01(data.get("throttle", 0.0)),
            brake=_clamp01(data.get("brake", 0.0)),
            engine_on=bool(data.get("engine_on", False)),
            fuel_l=max(0.0, _f(data.get("fuel_l", 0.0))),
            odometer_km=max(0.0, _f(data.get("odometer_km", 0.0))),
            coolant_temp_c=_f(data.get("coolant_temp_c", 15.0), 15.0),
            damage=clean_dmg,
            cargo=clean_cargo,
        )
        # Steering is -1..1 (wider than _clamp01).
        try:
            veh.steering = max(-1.0, min(1.0, float(data.get("steering", 0.0))))
        except (TypeError, ValueError):
            veh.steering = 0.0
        return veh


__all__ = ["Vehicle"]
