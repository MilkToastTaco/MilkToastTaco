# This is the experimental 3D renderer (`mtt_game3d`, Bevy 3D).

- Launched from the Launcher (`launcher/`) — the "Play (Experimental 3D)"
  button spawns `target/{debug,release}/mtt_game3d(.exe)` with no args
  (it takes none yet; shows a friendly status if the binary isn't built).
- Or run directly: `cargo run -p mtt_game3d`
- Current state is a lighting proof-of-concept, not a game yet: one warm
  spinning cube (`src/lib.rs`: `setup_scene` + `spin_cube`) floating over a
  matte ground plane, lit by a shadow-casting directional sun plus a cool
  ambient fill (`GlobalAmbientLight`). The cube's shadow on the ground is
  the proof the 3D lighting pipeline is live.
- Spin math is pure + tested (`spin_step`: speed * dt with TAU wrap, so
  long sessions never drift); the system stores the angle in a `SpinAngle`
  component so rendering always goes through that one helper.
- Controls: `Esc` quits (matches the 2D game). Window is titled
  "Milk Toast Taco — Experimental 3D".
- Like `mtt_game`, the binary keeps its console visible during early
  bring-up so Bevy/wgpu errors stay readable.
- Next steps (not built yet): real world content, player control, and
  sharing saves/profiles with the 2D game.
