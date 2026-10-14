# Couch Multiplayer v1.2 (bugfix + feel) — 05/10/2026

Three playtest bugs off the v1/v1.1 batch, all in `mtt_game`.

## Nametags sat left-and-up and drifted with zoom

Root cause: `Camera::world_to_viewport` already returns **logical**
(egui-point) coordinates, and the nametag system divided by the window scale
factor a second time — shrinking every tag toward the top-left, worse the
further from center and the deeper the zoom. Fix: use the projected point
directly, plus a center-bottom Area pivot so tags hang centered over the
avatar regardless of label width.

## Ghost shadow where a walker hopped back in

Root cause: the walker's `Occluder2d` (shadow-caster) survived hiding — hop
back in at night and headlights/moon piled into an invisible wall where the
feet used to be. Fix: `sync_avatar_visibility_system` strips the occluder
with the visibility, and the lighting tagger only tags *visible* walkers
(hop back out re-arms the shadow next frame).

## Car-vs-car felt weak (slight nudge only)

`resolve_car_pair` is now speed-weighted instead of a flat 50/50:

- The MTV split follows each car's approach speed — a full-speed rammer
  plows through nearly undeflected while the parked victim takes (almost)
  the whole push; equal head-ons still split evenly; mere overlap with no
  closing still separates 50/50.
- Shove transfer (`CAR_SHOVE_TRANSFER` = 0.6): victims keep 60% of the
  rammer's closing speed along the escape — rear-end someone and they lurch
  forward, meet head-on and both rock back. Wheel speed keeps its statics
  bite; headings never spin.
- Parked cars glide: shoved parked cars integrate their shove velocity with
  friction (`parked_slide_step`, ~50 px slide from a full-speed shunt, then
  settled) since no drive system integrates them while the owner is on foot.

## Verified

- `cargo test -p mtt_game --lib`: 202 pass (1 new: parked-slide
  glide-and-settle; 2 pair tests rewritten for momentum physics), 3 fail —
  all 3 pre-existing at HEAD (2 stale density-8 road asserts, 1 headless
  asset-load env flake).
- `cargo clippy -p mtt_game --lib`: zero new warnings.
- Needs one in-engine pass (no display here): tag stickiness across zoom,
  hop in/out at midnight with headlights on, full-speed shunt feel.
