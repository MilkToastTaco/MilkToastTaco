# Build the optional Rust extension (NOT required — game runs without it).
#
#   pip install maturin
#   maturin develop --manifest-path engine/native/Cargo.toml   # local dev
#   # or: maturin build --release --manifest-path engine/native/Cargo.toml
#
# Verify (optional): python -c "import mtt_native; print(mtt_native.step_speed(0,1,0))"
# Python fallback (engine/mtt_engine/physics_py.py) is used when the .pyd/.so
# is absent — see NATIVE flag there.
