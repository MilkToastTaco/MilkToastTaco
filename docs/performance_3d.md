# 3D terrain startup measurements

The experimental 3D game writes startup measurements to `logs/log.md` under
the `benchmark` source. Map loading and world-neighborhood loading are
timed separately. Map density generation (or copying an already loaded field)
is timed and its shared sample payload is reported. Each successfully built
chunk records its triangle count, estimated CPU mesh payload and meshing time;
a summary reports totals, average mesh payload per chunk, and time spent
registering mesh assets on the CPU. World chunks also report their resident
height and stored-density sample payloads.

These are elapsed wall-clock measurements, not controlled benchmark runs.
Mesh payload estimates cover the terrain vertex attributes and indices, not
allocator overhead, temporary meshing buffers, textures, or GPU memory.
Asset registration is not GPU upload time; actual GPU upload is asynchronous
and is not measured. World density preparation includes legacy conversion
when necessary; world chunk meshing includes render-only border reconciliation.
