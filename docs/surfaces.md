# Surfaces & the Advanced driving model

What the tyres find under the wheels, and how that changes the way a
vehicle drives.

## The surfaces

`data/surfaces.xml` lists every surface in the game:

```xml
<surfaces version="1" default="grass">
  <surface id="sealed" name="Sealed road" grip="1.0" rolling="1.0" />
  <surface id="gravel" name="Gravel road" grip="0.82" rolling="1.45" />
  <surface id="dirt" name="Dirt road" grip="0.68" rolling="1.9" />
  <surface id="grass" name="Off-road" grip="0.55" rolling="2.6" />
</surfaces>
```

| attr | meaning | rules |
|---|---|---|
| `id` | Surface id. The map's road kinds (`sealed` / `gravel` / `dirt`) map onto these by name; anything else is the `default` surface | required, unique |
| `name` | Display name (the HUD shows it) | free text |
| `grip` | Tyre grip multiplier (1.0 = a sealed road). Scales the lateral force the tyres can hold — cornering, traction and braking all weaken on loose surfaces | `> 0` |
| `rolling` | Rolling-resistance multiplier (1.0 = a sealed road). Loose surfaces scrub off speed faster when you coast | `> 0` |

A row with a bad number falls back to the default; a row without an id is
skipped; an unknown `default` id falls back to the first row. The whole
file can be missing — the game then drives on sealed-road grip everywhere
rather than breaking.

## How the map knows where the roads are

`game/src/surfaces.rs` bakes the map's roads into a coarse grid
(`SurfaceMap`, 120 px cells): a cell holds the surface index of the road
that crosses it, and every other cell answers with the default surface.
The driving model asks "what am I on?" every frame for every player, so
the lookup has to be cheap — a hash hit, not a spline search.

The grid is re-baked when the world changes: the Map Editor's working map
while editing, the saved map while driving (mirroring how the delivery
markers follow the same edits).

## What the surface does to the driving

The Advanced driving model (Configuration → Vehicle Handling → Advanced)
uses the surface in two places:

- **Grip** scales the tyre-force ceiling, so a truck on gravel corners
  less, slides more and brakes later than the same truck on tarmac.
- **Rolling resistance** scales the coast-down, so letting off the gas on
  a dirt road slows you down faster.

The Arcade model keeps its old handling but still uses the rolling
resistance — dragging is dragging whichever model you drive.

## The rest of the Advanced model

- **Tyre-force limits** — the cornering force is capped by what the tyres
  can hold, so the car cannot turn harder than physics allows.
- **Load transfer** — braking loads the front axle (more steering bite and
  a lighter rear that steps the tail out); pulling away loads the rear.
  The shift follows the previous frame's acceleration, the way a real
  suspension settles.
- **Yaw inertia** — the yaw rate chases its target with a time constant
  taken from the vehicle's mass (`yaw_response_for_mass` in
  `game/src/vehicles.rs`): a 1000 kg runabout snaps around, a 9000 kg
  hauler takes a moment.
- **Driver assists** — traction control, stability assist and ABS (all in
  the Configuration menu).

The player card in the HUD shows the surface under the tyres
("HDG 123° · driving · on Gravel road"), so the physics is never a
mystery.

## Where the code lives

- `data/surfaces.xml` — the surface catalog.
- `game/src/surfaces.rs` — the catalog loader, the baked grid and the
  plugin that keeps it in step with the world.
- `game/src/drive.rs` — the driving model (`DriveState::step_on` takes the
  surface the tyres stand on).
- `game/src/vehicles.rs` — mass → yaw response.
