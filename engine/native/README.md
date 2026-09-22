# Build the optional Rust extension (NOT required — game runs without it).
#
#   pip install maturin
#   maturin develop --manifest-path engine/native/Cargo.toml   # local dev
#   # or: maturin build --release --manifest-path engine/native/Cargo.toml
#
# Verify (optional): python -c "import mtt_native; print(mtt_native.step_speed(0,1,0))"
# Python fallback (engine/mtt_engine/physics_py.py) is used when the .pyd/.so
# is absent — see NATIVE flag there.

# Cube demo (first renderer milestone — standalone wgpu window, no Python)
#
#   cargo run --manifest-path engine/native --bin mtt_cube
#
# Opens an 800x600 window titled "Milk Toast Taco — cube" with a spinning,
# per-corner-coloured cube (wgpu 0.20 + winit 0.29, inline WGSL, depth-tested).
# Close the window or press Esc to quit. From Python:
#
#   from engine.mtt_engine.render_wgpu import launch_cube, how_to_run
#   launch_cube()   # non-blocking spawn of the built binary
#
# Verified 22/09/2026: cargo check + cargo build clean, binary launches and
# renders continuously (20s soak, no errors). Needs a desktop + GPU drivers —
# headless CI can't open the window, so this stays a manual check.
