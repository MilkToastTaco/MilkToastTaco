"""MTT engine simulator — formula-based combustion model (v1).

Replaces the old hardcoded power_kw/torque_nm/fuel_per_hour_full ratings:
every figure the sim reports (peak torque, rated power, redline, idle,
fuel burn, coolant load) is DERIVED from physical inputs — displacement,
bore/stroke (or the crankshaft part), compression ratio, fuel type,
boost, and the fitted sub-component parts (starter, crankshaft,
injectors, pistons, radiator).

Model (4-stroke Otto/Diesel, deliberately simple and documented):
- Ideal Otto efficiency from compression ratio: eta = 1 - r^(1-gamma).
- Brake thermal efficiency = eta * combustion factor (per fuel) *
  injector efficiency * piston thermal bonus * (1 - friction losses).
- Air per cycle = displacement * air density * volumetric efficiency
  (VE = base * boost_ratio * tuning). Fuel per cycle = air / (AFR*lambda).
- BMEP = energy-per-cycle * BTE / displacement; torque = BMEP*V/(4*pi).
- Torque curve: VE falls off quadratically above peak-torque rpm and
  friction (FMEP) rises with rpm. Power(rpm) = T(rpm)*rpm/9549.
- Redline from mean-piston-speed limit: N = MPS*30000/stroke_mm
  (explicit redline_rpm always wins — some engines are valvetrain
  limited, not piston-speed limited).
- BSFC = 3.6e6/(BTE*LHV) g/kWh; fuel burn follows from power.
- Coolant: waste heat = fuel thermal - brake power, ~32% to coolant;
  radiator capacity vs that load sets equilibrium temperature.

Sub-component parts plug in as modifiers (all optional — missing parts
mean "stock built-in", so old data keeps simulating):
- crankshaft: stroke_mm override, max_piston_speed_mps (redline),
  friction_pct (mechanical loss).
- pistons: compression_delta (adds to ratio), thermal_bonus_pct,
  friction_pct.
- injectors: efficiency_bonus_pct (atomization -> BTE),
  flow_cc_min (delivery ceiling -> caps power when undersized).
- starter: cranking_kw (start gate in vehicle_system, not power).
- radiator: rejection_kw + coolant_l (thermal model in tick).

Electric motors (fuel_type="electric", zero displacement) bypass
combustion and report their stated ratings (source="electric").

Nothing here ever raises on bad data — garbage in, code defaults out.
"""

from __future__ import annotations

import math
from typing import Any, Dict, List, Optional

# ---------------------------------------------------------------------------
# Fuel properties (all numbers are public textbook values or stated tuning).
# ---------------------------------------------------------------------------

# afr: stoichiometric air-fuel ratio (mass).
# lhv_J_kg: lower heating value. rho_kg_L: fuel density.
# gamma: effective specific-heat ratio for the Otto efficiency.
# lambda_full: equivalence at full load (diesel runs lean, petrol rich).
# mps_limit: default mean-piston-speed limit (m/s) for redline calc.
# ve_base: naturally-aspirated volumetric efficiency at peak torque
#   (modern 4-valve petrols breathe well; diesels slightly less).
# combust_k: real-cycle factor (heat loss, blowdown, pumping) mapping
#   ideal Otto efficiency to brake thermal efficiency.
# droop: VE falloff strength toward redline (diesels fall off hard past
#   their narrow torque band; VVT petrols hold on longer).
# pow_frac/tq_frac: rated-power rpm and peak-torque rpm as fractions of
#   redline. idle_base: default idle rpm.
FUELS: Dict[str, Dict[str, float]] = {
    "petrol": {
        "afr": 14.7, "lhv_J_kg": 44.0e6, "rho_kg_L": 0.745,
        "gamma": 1.32, "lambda_full": 0.88, "mps_limit": 21.0,
        "ve_base": 0.95, "combust_k": 0.62, "droop": 0.15,
        "pow_frac": 0.90, "tq_frac": 0.55, "idle_base": 750.0,
    },
    "diesel": {
        "afr": 14.5, "lhv_J_kg": 42.8e6, "rho_kg_L": 0.85,
        "gamma": 1.35, "lambda_full": 1.40, "mps_limit": 10.0,
        "ve_base": 0.82, "combust_k": 0.68, "droop": 0.32,
        "pow_frac": 0.80, "tq_frac": 0.50, "idle_base": 600.0,
    },
}

RHO_AIR_KG_M3 = 1.2  # sea-level air density for the air-mass calc
COOLANT_SHARE = 0.32  # fraction of waste heat rejected to coolant
AMBIENT_C = 15.0  # ambient air temperature for the thermal model
THERMOSTAT_C = 88.0  # coolant regulates to at least this when running
OVERHEAT_C = 118.0  # sustained equilibrium above this = overheat damage
FRICTION_MEP_BAR = (0.6, 0.12)  # fmep = base + slope*rpm/1000 (bar)


def _f(value: Any, default: float = 0.0) -> float:
    """Coerce to float, falling back to default (never raises)."""
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def _block(def_dict: Dict[str, Any], name: str) -> Dict[str, Any]:
    """One spec block from a loaded def dict ({} when absent/garbage)."""
    try:
        blk = def_dict.get(name, {})
    except AttributeError:
        return {}
    return dict(blk) if isinstance(blk, dict) else {}


def fuel_props(fuel_type: Any) -> Dict[str, float]:
    """Fuel property row (diesel when unknown-but-combustion, else petrol).

    Unknown strings fall back to petrol (never raises, never errors).
    """
    key = str(fuel_type or "petrol").strip().lower()
    if key in FUELS:
        return FUELS[key]
    return FUELS["petrol"]


def is_electric(def_dict: Dict[str, Any]) -> bool:
    """True when this engine is an electric motor (no combustion model).

    Explicit fuel_type="electric" only: a legacy combustion block without
    displacement must fall through to the legacy path, never the motor one.
    """
    eng = _block(def_dict, "engine")
    return str(eng.get("fuel_type", "")).strip().lower() == "electric"


# ---------------------------------------------------------------------------
# Geometry + speed inputs (displacement, stroke, redline, idle).
# ---------------------------------------------------------------------------

def stroke_mm(def_dict: Dict[str, Any]) -> float:
    """Effective stroke in mm: crankshaft part > engine attr > bore estimate.

    The estimate assumes a square (bore == stroke) cylinder, which lands
    within ~15% of real strokes — close enough for the redline calc.
    """
    crank = _block(def_dict, "crankshaft")
    val = _f(crank.get("stroke_mm", 0.0))
    if val > 0:
        return val
    eng = _block(def_dict, "engine")
    val = _f(eng.get("stroke_mm", 0.0))
    if val > 0:
        return val
    disp_cc = max(1.0, _f(eng.get("displacement_cc", 2000.0), 2000.0))
    cyls = max(1, int(_f(eng.get("cylinders", 4), 4)))
    v_cyl_m3 = (disp_cc / 1000.0 / cyls) / 1000.0
    return max(20.0, ((4.0 * v_cyl_m3 / math.pi) ** (1.0 / 3.0)) * 1000.0)


def redline_rpm(def_dict: Dict[str, Any]) -> float:
    """Rated redline: explicit rating wins, else piston-speed limit."""
    eng = _block(def_dict, "engine")
    explicit = _f(eng.get("redline_rpm", 0.0))
    if explicit >= 1000.0:
        return explicit
    crank = _block(def_dict, "crankshaft")
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    mps = _f(crank.get("max_piston_speed_mps", 0.0))
    if mps <= 0:
        mps = fuel["mps_limit"]
    return max(1000.0, mps * 30000.0 / max(20.0, stroke_mm(def_dict)))


def idle_rpm(def_dict: Dict[str, Any]) -> float:
    """Idle: explicit wins, else fuel base scaled up for few cylinders."""
    eng = _block(def_dict, "engine")
    explicit = _f(eng.get("idle_rpm", 0.0))
    if explicit > 0:
        return explicit
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    cyls = max(1, int(_f(eng.get("cylinders", 4), 4)))
    # Big multi-cylinder engines idle low and smooth; thumpers need revs
    # to stay alive (a single gets +350 over base, a twin +250).
    idle = fuel["idle_base"] * (1.0 - 0.03 * max(0, cyls - 4))
    if cyls <= 2:
        idle += 250.0
    if cyls == 1:
        idle += 100.0
    return idle


# ---------------------------------------------------------------------------
# Combustion core: BTE, BMEP, torque curve.
# ---------------------------------------------------------------------------

def brake_thermal_eff(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """BTE breakdown: Otto ideal * real-cycle * sub-part modifiers."""
    eng = _block(def_dict, "engine")
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    pistons = _block(def_dict, "pistons")
    injectors = _block(def_dict, "injectors")
    crank = _block(def_dict, "crankshaft")
    ratio = max(4.0, _f(eng.get("compression_ratio", 10.0), 10.0))
    ratio += _f(pistons.get("compression_delta", 0.0))
    ratio = max(4.0, min(24.0, ratio))
    otto = 1.0 - ratio ** (1.0 - fuel["gamma"])
    bte = otto * fuel["combust_k"]
    bte *= 1.0 + _f(injectors.get("efficiency_bonus_pct", 0.0)) / 100.0
    bte *= 1.0 + _f(pistons.get("thermal_bonus_pct", 0.0)) / 100.0
    friction = (_f(crank.get("friction_pct", 0.0)) +
                _f(pistons.get("friction_pct", 0.0))) / 100.0
    bte *= max(0.5, 1.0 - max(0.0, friction))
    return {"bte": max(0.05, min(0.55, bte)), "otto": otto,
            "compression_ratio": ratio}


def volumetric_eff(def_dict: Dict[str, Any], rpm: float = 0.0) -> float:
    """VE at an rpm: base * boost * tuning, drooping toward redline."""
    eng = _block(def_dict, "engine")
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    ve = fuel["ve_base"] * max(0.5, _f(eng.get("volumetric_efficiency", 1.0), 1.0))
    ve *= max(1.0, _f(eng.get("boost_ratio", 1.0), 1.0))
    if rpm > 0:
        red = redline_rpm(def_dict)
        tq_rpm = red * fuel["tq_frac"]
        if rpm > tq_rpm and red > tq_rpm:
            frac = min(1.0, (rpm - tq_rpm) / (red - tq_rpm))
            ve *= 1.0 - fuel["droop"] * frac * frac
    return max(0.2, ve)


def bmep_bar(def_dict: Dict[str, Any], rpm: float = 0.0) -> float:
    """Brake mean effective pressure (bar) at an rpm, before friction."""
    eng = _block(def_dict, "engine")
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    bte = brake_thermal_eff(def_dict)["bte"]
    energy_per_m3_air = (RHO_AIR_KG_M3 * fuel["lhv_J_kg"] /
                         (fuel["afr"] * fuel["lambda_full"]))
    return energy_per_m3_air * bte * volumetric_eff(def_dict, rpm) / 1e5


def friction_mep_bar(rpm: float) -> float:
    """Friction + pumping losses as mean effective pressure (bar)."""
    base, slope = FRICTION_MEP_BAR
    return base + slope * max(0.0, rpm) / 1000.0


def torque_at_rpm(def_dict: Dict[str, Any], rpm: float) -> float:
    """Net shaft torque (Nm) at an rpm: gas torque minus friction."""
    eng = _block(def_dict, "engine")
    disp_m3 = max(0.0, _f(eng.get("displacement_cc", 0.0))) / 1e6
    if disp_m3 <= 0:
        return 0.0
    net_bar = bmep_bar(def_dict, rpm) - friction_mep_bar(rpm)
    return max(0.0, net_bar * 1e5 * disp_m3 / (4.0 * math.pi))


def torque_curve(def_dict: Dict[str, Any],
                 points: int = 12) -> List[Dict[str, float]]:
    """Torque/power sweep from idle to redline (for dyno + tests)."""
    if is_electric(def_dict):
        return []
    lo, hi = idle_rpm(def_dict), redline_rpm(def_dict)
    pts = max(2, min(50, int(points)))
    out = []
    for i in range(pts):
        rpm = lo + (hi - lo) * i / (pts - 1)
        tq = torque_at_rpm(def_dict, rpm)
        out.append({"rpm": round(rpm, 1), "torque_nm": round(tq, 1),
                    "power_kw": round(tq * rpm / 9549.0, 1)})
    return out


# ---------------------------------------------------------------------------
# Rated figures (what the old hardcoded attrs used to state).
# ---------------------------------------------------------------------------

def injector_cap_l_per_h(def_dict: Dict[str, Any]) -> Optional[float]:
    """Max fuel delivery (L/h) from the injector part, None = adequate."""
    inj = _block(def_dict, "injectors")
    flow = _f(inj.get("flow_cc_min", 0.0))
    if flow <= 0:
        return None
    # Total flow at 85% duty cycle, converted to L/h.
    return flow * 60.0 / 1000.0 * 0.85


def simulate(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Full engine report: ratings, fuel, thermal, geometry + sources.

    Never raises; missing inputs fall back to code defaults. Returned
    ``source`` is "sim" (physics), "legacy" (hardcoded fallback) or
    "electric" (motor ratings). When injectors cap delivery, ratings are
    scaled and ``fuel_limited`` is True.
    """
    if not isinstance(def_dict, dict):
        def_dict = {}
    eng = _block(def_dict, "engine")
    if is_electric(def_dict):
        power = max(0.0, _f(eng.get("power_kw", 35.0), 35.0))
        return {
            "source": "electric",
            "power_kw": power, "power_hp": power * 1.35962,
            "torque_nm": max(0.0, _f(eng.get("torque_nm", 0.0))),
            "displacement_cc": 0.0, "cylinders": 0,
            "compression_ratio": 0.0,
            "idle_rpm": max(0.0, _f(eng.get("idle_rpm", 0.0))),
            "redline_rpm": max(1000.0, _f(eng.get("redline_rpm", 6000.0), 6000.0)),
            "fuel_per_hour_full": max(0.0, _f(eng.get("fuel_per_hour_full", 10.0), 10.0)),
            "bsfc_gpkwh": 0.0, "bmep_bar": 0.0, "bte": 0.0,
            "peak_torque_rpm": 0.0, "rated_rpm": 0.0, "fuel_limited": False,
            "coolant_load_kw": 0.0, "stroke_mm": 0.0,
            "fuel_type": "electric",
        }
    disp_cc = _f(eng.get("displacement_cc", 0.0))
    if disp_cc <= 0:
        # Legacy fallback: physics needs displacement; hardcoded ratings
        # (or code defaults) keep old/partial data simulating.
        power = max(0.0, _f(eng.get("power_kw", 80.0), 80.0))
        return {
            "source": "legacy",
            "power_kw": power, "power_hp": power * 1.35962,
            "torque_nm": max(0.0, _f(eng.get("torque_nm", 0.0))),
            "displacement_cc": 0.0,
            "cylinders": max(0, int(_f(eng.get("cylinders", 0), 0))),
            "compression_ratio": max(0.0, _f(eng.get("compression_ratio", 0.0))),
            "idle_rpm": max(0.0, _f(eng.get("idle_rpm", 800.0), 800.0)),
            "redline_rpm": max(1000.0, _f(eng.get("redline_rpm", 6000.0), 6000.0)),
            "fuel_per_hour_full": max(0.0, _f(eng.get("fuel_per_hour_full", 10.0), 10.0)),
            "bsfc_gpkwh": 0.0, "bmep_bar": 0.0, "bte": 0.0,
            "peak_torque_rpm": 0.0, "rated_rpm": 0.0, "fuel_limited": False,
            "coolant_load_kw": 0.0, "stroke_mm": 0.0,
            "fuel_type": str(eng.get("fuel_type", "petrol") or "petrol"),
        }
    fuel = fuel_props(eng.get("fuel_type", "petrol"))
    red = redline_rpm(def_dict)
    idle = idle_rpm(def_dict)
    tq_rpm = red * fuel["tq_frac"]
    rated_rpm = red * fuel["pow_frac"]
    peak_tq = torque_at_rpm(def_dict, tq_rpm)
    rated_tq = torque_at_rpm(def_dict, rated_rpm)
    power = rated_tq * rated_rpm / 9549.0
    bte_info = brake_thermal_eff(def_dict)
    bsfc = 3.6e9 / (bte_info["bte"] * fuel["lhv_J_kg"])  # g/kWh
    fuel_full = bsfc * power / (fuel["rho_kg_L"] * 1000.0)  # L/h
    limited = False
    cap = injector_cap_l_per_h(def_dict)
    if cap is not None and fuel_full > cap > 0:
        scale = cap / fuel_full
        power *= scale
        peak_tq *= scale
        rated_tq *= scale
        fuel_full = cap
        limited = True
    # Coolant load at rated power: waste heat share to coolant (kW).
    fuel_thermal_kw = fuel_full * fuel["rho_kg_L"] * fuel["lhv_J_kg"] / 3.6e6
    coolant_kw = COOLANT_SHARE * max(0.0, fuel_thermal_kw - power)
    return {
        "source": "sim",
        "power_kw": power, "power_hp": power * 1.35962,
        "torque_nm": peak_tq, "rated_torque_nm": rated_tq,
        "displacement_cc": disp_cc,
        "cylinders": max(0, int(_f(eng.get("cylinders", 0), 0))),
        "compression_ratio": bte_info["compression_ratio"],
        "idle_rpm": idle, "redline_rpm": red,
        "fuel_per_hour_full": fuel_full,
        "bsfc_gpkwh": bsfc, "bmep_bar": bmep_bar(def_dict, tq_rpm),
        "bte": bte_info["bte"], "otto_eff": bte_info["otto"],
        "peak_torque_rpm": tq_rpm, "rated_rpm": rated_rpm,
        "fuel_limited": limited,
        "coolant_load_kw": coolant_kw,
        "stroke_mm": stroke_mm(def_dict),
        "fuel_type": str(eng.get("fuel_type", "petrol") or "petrol"),
    }


# ---------------------------------------------------------------------------
# Thermal model (tick integration helpers).
# ---------------------------------------------------------------------------

def cooling_spec(def_dict: Dict[str, Any]) -> Dict[str, float]:
    """Radiator capacity: fitted part wins, else auto-sized stock.

    Auto-size = 1.35x the engine's own rated coolant load, so a stock
    engine never overheats but a swapped-in monster (or a tiny
    aftermarket radiator) can. Thermal mass scales with coolant volume.
    """
    sim = simulate(def_dict)
    rad = _block(def_dict, "radiator")
    eng = _block(def_dict, "engine")
    rejection = _f(rad.get("rejection_kw", 0.0))
    if rejection <= 0:
        rejection = max(5.0, sim["coolant_load_kw"] * 1.35)
    coolant_l = _f(rad.get("coolant_l", 0.0))
    if coolant_l <= 0:
        coolant_l = 2.2 * max(0.5, sim["displacement_cc"] / 1000.0) + 2.0
    return {
        "rejection_kw": rejection,
        "kw_per_C": rejection / 50.0,  # rated at a 50C coolant-ambient delta
        "coolant_l": coolant_l,
        # Coolant ~3.5 kJ/L/C plus ~60 kJ/C of iron.
        "thermal_mass_kJ_C": coolant_l * 3.5 + 60.0,
    }


def coolant_step(temp_c: float, heat_in_kw: float, def_dict: Dict[str, Any],
                 dt_s: float, engine_damage: float = 0.0) -> float:
    """Advance coolant temperature by dt seconds (never raises).

    heat_in_kw = coolant-share waste heat right now. Rejection is
    proportional to (temp - ambient); damage clogs things up to 50%.
    Thermostat v1: while the engine makes heat but is still below the
    thermostat rating, only 10% flow circulates — a cold engine warms up
    to operating temperature instead of overcooling, and a healthy rig
    regulates at ~88C.
    """
    try:
        temp = float(temp_c)
        heat = max(0.0, float(heat_in_kw))
        dt = max(0.0, float(dt_s))
    except (TypeError, ValueError):
        return _f(temp_c, AMBIENT_C)
    spec = cooling_spec(def_dict)
    clog = 1.0 - 0.5 * max(0.0, min(100.0, _f(engine_damage, 0.0))) / 100.0
    mass = max(1.0, spec["thermal_mass_kJ_C"])
    # Sub-stepped Euler (5 s slices): the game loop ticks small dt, but
    # tests/dashboards call tick(600+) — one giant step would overshoot
    # equilibrium by hundreds of degrees. Sub-stepping keeps any dt stable.
    remaining = dt
    while remaining > 0:
        h = min(5.0, remaining)
        remaining -= h
        flow = 0.1 if (heat > 0 and temp < THERMOSTAT_C) else 1.0
        rejection = spec["kw_per_C"] * max(0.0, temp - AMBIENT_C) * clog * flow
        temp += (heat - rejection) * h / mass
        temp = max(AMBIENT_C - 10.0, min(150.0, temp))
    return temp


def equilibrium_temp_c(def_dict: Dict[str, Any], throttle: float = 1.0,
                       engine_damage: float = 0.0) -> float:
    """Steady-state coolant temp at a throttle (thermostat floor applies)."""
    sim = simulate(def_dict)
    spec = cooling_spec(def_dict)
    try:
        t = max(0.0, min(1.0, float(throttle)))
    except (TypeError, ValueError):
        t = 1.0
    clog = 1.0 - 0.5 * max(0.0, min(100.0, _f(engine_damage, 0.0))) / 100.0
    heat = sim["coolant_load_kw"] * t
    if spec["kw_per_C"] * clog <= 0:
        return 150.0
    return max(THERMOSTAT_C, AMBIENT_C + heat / (spec["kw_per_C"] * clog))


def starter_spec(def_dict: Dict[str, Any]) -> Dict[str, Any]:
    """Cranking check: fitted starter vs displacement-derived demand.

    No starter block = stock built-in (adequate). Returns ok + detail.
    """
    sim = simulate(def_dict)
    st = _block(def_dict, "starter")
    fitted_kw = _f(st.get("cranking_kw", 0.0))
    if sim["source"] == "electric" or fitted_kw <= 0 and not st:
        return {"ok": True, "required_kw": 0.0, "fitted_kw": 0.0,
                "reason": "stock starter"}
    disp_L = max(0.0, sim["displacement_cc"]) / 1000.0
    per_L = 0.45 if sim["fuel_type"] == "diesel" else 0.28
    required = disp_L * per_L
    if fitted_kw <= 0:
        return {"ok": True, "required_kw": required, "fitted_kw": 0.0,
                "reason": "stock starter"}
    ok = fitted_kw >= required * 0.85
    return {"ok": ok, "required_kw": required, "fitted_kw": fitted_kw,
            "reason": ("adequate" if ok
                       else f"undersized: needs {required:.1f} kW")}


__all__ = [
    "FUELS", "RHO_AIR_KG_M3", "COOLANT_SHARE", "AMBIENT_C",
    "THERMOSTAT_C", "OVERHEAT_C",
    "fuel_props", "is_electric",
    "stroke_mm", "redline_rpm", "idle_rpm",
    "brake_thermal_eff", "volumetric_eff", "bmep_bar",
    "friction_mep_bar", "torque_at_rpm", "torque_curve",
    "injector_cap_l_per_h", "simulate",
    "cooling_spec", "coolant_step", "equilibrium_temp_c",
    "starter_spec",
]
