"""Vehicle engine helper — ratings derived from the engine simulator.

The spec usually arrives via a part reference (``<engine part="volvo/D13B" />``
resolved by the vehicle loader against data/vehicle_parts/); inline attrs
work the same and override the part. Every reported figure (power, torque,
redline, idle, fuel burn) is COMPUTED by vehicle_engine_sim from physical
inputs — displacement, compression, fuel type, boost, crank stroke — plus
the fitted sub-component parts (crankshaft, pistons, injectors). The old
hardcoded power_kw/torque_nm/fuel_per_hour_full attributes survive only
as a legacy fallback for data without displacement (and for electric
motors, which are not combustion engines).
"""

from __future__ import annotations

from typing import Any, Dict

from .vehicle_engine_sim import simulate as _simulate


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def engine_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Extract the engine spec from a loaded def dict (simulator-driven).

    Same keys as always (power_kw/power_hp/torque_nm/displacement_cc/
    cylinders/compression_ratio/idle_rpm/redline_rpm/fuel_per_hour_full)
    plus sim extras (bsfc_gpkwh/bmep_bar/bte/rated_rpm/peak_torque_rpm/
    coolant_load_kw/stroke_mm/fuel_type/engine_source). Turbo boost is
    applied separately by vehicle_turbo (post-scale on these figures).
    """
    sim = _simulate(def_dict if isinstance(def_dict, dict) else {})
    return {
        "power_kw": sim["power_kw"],
        "power_hp": sim["power_hp"],
        "torque_nm": sim["torque_nm"],
        "displacement_cc": sim["displacement_cc"],
        "cylinders": sim["cylinders"],
        "compression_ratio": sim["compression_ratio"],
        "idle_rpm": sim["idle_rpm"],
        "redline_rpm": sim["redline_rpm"],
        "fuel_per_hour_full": sim["fuel_per_hour_full"],
        # Simulator extras (dashboards, dyno, mod shop).
        "bsfc_gpkwh": sim["bsfc_gpkwh"],
        "bmep_bar": sim["bmep_bar"],
        "bte": sim["bte"],
        "rated_rpm": sim["rated_rpm"],
        "peak_torque_rpm": sim["peak_torque_rpm"],
        "coolant_load_kw": sim["coolant_load_kw"],
        "stroke_mm": sim["stroke_mm"],
        "fuel_limited": 1.0 if sim["fuel_limited"] else 0.0,
        "engine_source": sim["source"],
    }


def engine_sim_report(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Full simulator report (ratings + thermal + starter + curve summary).

    Backs the vehicle.engine_info command and the dyno. Never raises.
    """
    from .vehicle_engine_sim import (
        cooling_spec, equilibrium_temp_c, starter_spec, torque_curve,
    )
    sim = _simulate(def_dict if isinstance(def_dict, dict) else {})
    try:
        cool = cooling_spec(def_dict if isinstance(def_dict, dict) else {})
    except Exception:
        cool = {}
    try:
        start = starter_spec(def_dict if isinstance(def_dict, dict) else {})
    except Exception:
        start = {"ok": True}
    try:
        eq_temp = equilibrium_temp_c(def_dict if isinstance(def_dict, dict) else {})
    except Exception:
        eq_temp = 0.0
    try:
        curve = torque_curve(def_dict if isinstance(def_dict, dict) else {})
    except Exception:
        curve = []
    report = dict(sim)
    report["cooling"] = cool
    report["starter"] = start
    report["equilibrium_temp_c"] = eq_temp
    report["curve"] = curve
    return report


def power_output_kw(def_dict: Dict[str, Any], throttle: float, engine_on: bool) -> float:
    """Usable power in kW: rated * clamped throttle, 0 when off."""
    if not engine_on:
        return 0.0
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 0.0
    return engine_spec(def_dict)["power_kw"] * t


def fuel_rate_l_per_h(def_dict: Dict[str, Any], throttle: float, engine_on: bool,
                      fuel_penalty_pct: float = 0.0) -> float:
    """Fuel burn in L/h: idle trickle + full-load rate * throttle.

    fuel_penalty_pct (turbo thirst, 0 = NA) scales the whole rate. The
    full-load rate is the simulator's BSFC-derived figure.
    """
    if not engine_on:
        return 0.0
    spec = engine_spec(def_dict)
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 0.0
    try:
        penalty = max(0.0, float(fuel_penalty_pct))
    except (TypeError, ValueError):
        penalty = 0.0
    idle = spec["fuel_per_hour_full"] * 0.05  # idling sips ~5% of full load
    return (idle + spec["fuel_per_hour_full"] * t) * (1.0 + penalty / 100.0)


__all__ = ["engine_spec", "engine_sim_report",
           "power_output_kw", "fuel_rate_l_per_h"]
