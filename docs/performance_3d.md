# 3D terrain startup measurements

The experimental 3D game writes startup measurements to `logs/log.md` under
the `benchmark` source. Map loading and world-neighborhood loading are
timed separately. Procedural map loading includes baking the shared height
grid. Each successfully built
chunk records its triangle count, estimated CPU mesh payload and meshing time;
a summary reports totals, average mesh payload per chunk, and time spent
registering mesh assets on the CPU. World chunks also report their resident
height sample payloads.

These are elapsed wall-clock measurements, not controlled benchmark runs.
Mesh payload estimates cover the terrain vertex attributes and indices, not
allocator overhead, temporary meshing buffers, textures, or GPU memory.
Asset registration is not GPU upload time; actual GPU upload is asynchronous
and is not measured. World chunk height borders are reconciled on load.

Development builds optimize the 3D game and its Avian and Parry physics
dependencies, while retaining the normal development profile for the other
workspace crates. This makes the initial build slower but reduces the cost of
repeated terrain and collider work during play. Release builds are unchanged.

A temporary automated driving comparison on the development machine found
that these settings and the collider preprocessing change substantially
reduced mesh and collider build times. Occasional slow frames also occurred
with both terrain effects disabled; the measurements do not identify their
cause or guarantee a minimum frame rate on other hardware.

The performance monitor also writes a warning when the average frame rate
over a completed one-second sample falls below 15 FPS. It emits one warning
per low-performance period and rearms after the average recovers to 15 FPS.
