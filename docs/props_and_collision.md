# Props + collision (`data/props.xml`, `game/src/props.rs`, `game/src/collision.rs`)

Static world props are data, not code. The whole placeable registry lives in
one file — **`data/props.xml`** — and the driving game collides with it:
trees stop trucks, cones stop feet, decals stop nothing.

## Adding a prop (no code changes)

1. Drop the PNG under `assets/` (e.g. `assets/2D/world/objects/misc/my_rock.png`).
2. Add one row to `data/props.xml`:
   ```xml
   <prop id="my_rock" label="My rock"
         asset="2D/world/objects/misc/my_rock.png"
         width="90" height="70"
         collision="circle" radius="28"
         blocks="vehicle,walk" solid="true"
         occluder_radius="0" z="1.5" />
   ```
3. Open the Map Editor (`P`), pick it in the Props picker (tool `4`), click
   to stamp, save as `default.xml` — drive into it.

The picker lists every catalog row with its block rule (`blocks car+foot` /
`decor` …), so mappers see what stops what before stamping.

## `data/props.xml` attribute table

All attributes optional except `id` + `asset`. Sizes/positions are world px
(truck sprite is 180×80 for scale).

| attr | meaning | default |
|---|---|---|
| `id` | registry id = map `kind="…"` (unique) | required |
| `label` | editor picker label | id |
| `asset` | art path under `assets/` | required |
| `width` / `height` | base display size (map `scale=` multiplies) | 100 × 100 |
| `collision` | `none` \| `circle` \| `rect` (`box` accepted). Unknown words read as `none` — a typo makes decor, never a phantom wall | `none` |
| `radius` | circle radius (× placement scale) | 20 |
| `rect_w` / `rect_h` | rect full size (× placement scale; follows placement rotation) | 40 × 40 |
| `offset_x` / `offset_y` | collider-center offset from sprite center, prop-local px (× scale, spun by rotation). E.g. trunk below canopy | 0, 0 |
| `blocks` | who stops: `vehicle` (`car`/`truck` aliases), `walk` (`player`/`foot` aliases), `all`, `none`; comma/space separated. Unknown words warn + ignore | everybody when solid, nobody when decor |
| `solid` | master switch; `false` = art only (decals) | true when a shape is stated |
| `occluder_radius` | night shadow circle (0 = none) | 0 |
| `z` | sprite layer (roads ~0.25, truck 2.0) | 1.5 |

Shipped rows: `tree_medium_1` (solid circle r38, shadow r42), `bush_medium_1`
(soft decor), `traffic_cone_small1` (solid r12), `road_arrow_white_1` (flat
decal at z 0.3), two garden beds + manure box (solid rects).

## Collision model (`game/src/collision.rs`)

- Shapes: prop `circle` / `rect` (world-space after scale + rotation),
  vehicle = one oriented box (`TRUCK_SIZE × sprite_scale`, shrunk 15% so
  paint never catches), walker = one 20 px disc.
- Narrow-phase is pure + tested: `circle_vs_circle`, `circle_vs_obb`
  (incl. center-inside escape), `obb_vs_obb` (2D SAT), multi-pass
  `resolve_circle` / `resolve_obb` so corners separate.
- Response is push-out + slide: the into-wall velocity component is
  scrubbed, tangential kept — cars grind along hedges, feet slide around
  trunks. Hard vehicle hits also lose ~10% wheel speed per contact frame.
- Couch cars bump each other (`resolve_car_pair`, pairwise, speed-weighted —
  see `docs/multiplayer.md`): the MTV split follows each car's approach
  speed (a full-speed rammer plows through while the parked victim takes the
  whole push + a 60% shove), wheel speed is scrubbed like a wall hit, and
  shoved parked cars glide to a stop on friction (`parked_slide_step`).
- Who blocks whom: prop rows state `blocks`; EVERY player's car (driven or
  parked) is solid for EVERYONE's feet — driven cars shove walkers, and
  hopping back in never leaves a phantom wall. Only the driven base layer
  collides — editor previews never block.
- Shadow hygiene: a hidden walker (owner back behind the wheel) loses its
  `Occluder2d` with its visibility and the light tagger skips hidden
  walkers — otherwise headlights pile into an invisible wall where feet used
  to be (ghost blob). Re-armed on the next hop-out.
- `CollisionWorld` rebuilds everywhere the base props restamp (startup,
  editor-close, hot reload), so driving always collides with what it sees.

## Lenient-loading rules (same as maps/vehicles)

- Bad `<prop>` rows warn + skip; duplicates keep the first; a missing or
  empty `props.xml` falls back to built-in tree + bush. Decor never breaks
  the game.
- Map files keep unknown `kind`s (a newer catalog revives them); the
  stamper skips unregistered / art-missing kinds silently.
- Missing art probes the real `assets/` path and warns with the full path
  instead of a silent invisible sprite.

## Files

- `data/props.xml` — the catalog.
- `game/src/props.rs` — `PropDef` / `PropCatalog::from_xml_str` /
  `load_props_catalog` / `PropTextures::from_catalog` / `stamp_props`
  (now stamps a `PropKind` component per sprite) / `PropsPlugin`.
- `game/src/collision.rs` — `StaticCollider` / `CollisionWorld` /
  `build_statics` / pure narrow-phase + `CollisionPlugin` (vehicle + walker
  resolve systems, incl. parked-car-vs-walker).
- `game/src/map_editor.rs` — picker reads the live catalog (new rows appear
  with zero code changes); restamps rebuild collisions.
- `game/src/lighting.rs` — shadows read each prop's `occluder_radius`
  (trees shadow, bushes/decals/cones don't).

## Future (not this milestone)

- Per-vehicle collision footprints (`<collision>` on vehicle defs; today all
  rigs share the shrunk sprite box).
- Car-vs-car / prop-vs-prop / damage on impact (today: positional only, no
  damage events).
- One-way / trigger volumes (speed zones, checkpoints) on the same shape
  language.
