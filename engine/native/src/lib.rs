/// mtt_native — optional Rust fast paths behind identical Python signatures.
///
/// Rule: every function here mirrors engine/mtt_engine/physics_py.py exactly,
/// so Python runs fine without this crate (see NATIVE flag). Build with:
///   pip install maturin && maturin develop --manifest-path engine/native/Cargo.toml
/// Phase 0 needs NOTHING here — this is scaffolding for Phase 2 benchmarks.
use pyo3::prelude::*;
use std::f64::consts::PI;

/// Advance scalar speed one step (mirrors physics_py.step_speed).
#[pyfunction]
#[pyo3(signature = (speed_ms, throttle, brake, accel_ms2=5.0, top_speed_ms=41.6, dt_s=1.0/60.0))]
fn step_speed(
    speed_ms: f64,
    throttle: f64,
    brake: f64,
    accel_ms2: f64,
    top_speed_ms: f64,
    dt_s: f64,
) -> f64 {
    let t = throttle.clamp(0.0, 1.0);
    let b = brake.clamp(0.0, 1.0);
    let accel = accel_ms2.max(0.0);
    let top = top_speed_ms.max(0.0);
    let dt = dt_s.max(0.0);
    let mut v = speed_ms;
    if t > 0.0 && v < top {
        let taper = if top > 0.0 {
            1.0 - 0.9 * (v.max(0.0) / top)
        } else {
            1.0
        };
        v = (v + accel * t * taper.max(0.0) * dt).min(top);
    }
    v -= 10.0 * b * dt;
    if t <= 0.0 && b <= 0.0 && v != 0.0 {
        let drag = v.abs().min(0.6 * dt);
        v -= drag.copysign(v);
    }
    v.max(0.0)
}

/// Move (x, y, z) along heading degrees, 0 = +x (mirrors physics_py.move_pos).
#[pyfunction]
fn move_pos(pos: (f64, f64, f64), heading_deg: f64, distance_m: f64) -> (f64, f64, f64) {
    let rad = heading_deg * PI / 180.0;
    (
        pos.0 + rad.cos() * distance_m,
        pos.1 + rad.sin() * distance_m,
        pos.2,
    )
}

/// Clamp helper used by input normalization (0..1).
#[pyfunction]
fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

/// mtt_native Python module (import mtt_native).
#[pymodule]
fn mtt_native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(step_speed, m)?)?;
    m.add_function(wrap_pyfunction!(move_pos, m)?)?;
    m.add_function(wrap_pyfunction!(clamp01, m)?)?;
    Ok(())
}
