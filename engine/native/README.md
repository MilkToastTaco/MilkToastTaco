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

# Scene view (renderer milestone 2 — ECS entities as instanced cubes)
#
#   mtt_cube --scene scene.json     # one cube per entity, file watched ~2Hz
#   mtt_cube --check scene.json     # headless validation, exit 0/1 (no window)
#   mtt_cube --help
#
# Format: {"entities": [{"id": 1, "pos": [x, y, z]}]} (z-up meters, matches
# engine/mtt_engine/scene.py snapshots). Rows decode leniently — one bad row
# is skipped, never kills the reload. Positions are centred + fit to ~2 view
# units, colours cycle an 8-palette by id, title shows the live count.
# From Python:
#
#   from engine.mtt_engine.render_wgpu import launch_scene, follow_scene
#   launch_scene()          # snapshot default world + open watcher (detached)
#   follow_scene(ticks=120) # tick engine, rewrite file at 4Hz (blocking)
#
# Verified 23/09/2026: --check on mixed good/bad file skips bad rows with
# bbox summary; live watcher survived 3->6 entity rewrite; 298 pytest pass.

# Camera (milestone 3 — orbit camera, CPU view-proj, no matrix library)
#
#   left-drag orbit | wheel zoom | WASD/arrows pan | R/F up/down
#   Space auto-rotate on/off | C reset view | Esc quit
#
# The fixed shader tilt/spin is gone: per-frame Rust builds look_at +
# perspective (WebGPU 0..1 depth) and uploads a mat4 + tint flag. Pan is
# camera-relative on the ground plane, scaled by distance; dt clamped so
# tab-outs don't teleport. Printed on every launch for discoverability.
