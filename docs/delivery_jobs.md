# Delivery jobs

Delivery jobs are the first gameplay system built around placeable map
locations. The reusable rules are in
`game/systems/gameplay/delivery_system/`; `game/src/delivery.rs` bridges
those rules to Bevy player input, the World Editor, markers, and the job UI.

## Placing locations

Open the World Editor (`P` or the Editor button), choose **Jobs (5)**, then
choose **Pickup** or **Dropoff** in the editor panel and click the map.
Select a marker to move it, change its name or type, and press `Del` to
remove it. Save the map to keep the locations.

Locations are stored with the map:

```xml
<delivery_location id="farm_yard" name="Farm Yard"
                   type="pickup" x="250.0" y="300.0" />
<delivery_location id="town_shop" name="Town Shop"
                   type="dropoff" x="2500.0" y="100.0" />
```

Each pickup generates an offer for every dropoff. The initial job loop uses
straight-line distance in map units, with payment currently set to `$0.10`
per world unit (minimum `$1`). This keeps the first version deterministic
and independent of road-network pathfinding.

## Playing a job

Walk within 150 map units of a pickup and press **F** (gamepad **B/East**)
to view offers. Accept one, drive or walk to its dropoff, then approach on
foot and press **F** to complete it. Each player can have one active job.
Completed payments accumulate in the delivery ledger and are shown in the
job menu/status notification.

## Extension points and current limits

- `DeliveryManager` owns offer generation, per-player active jobs, and
  completed earnings; it does not depend on the UI or Bevy entities.
- `delivery.job_accepted` and `delivery.job_completed` bus events expose the
  lifecycle and payout to future cargo, wallet, progression, or statistics
  systems without coupling them to this UI.
- Map edits refresh the available delivery network; removing an endpoint
  invalidates jobs that rely on it.
- Jobs are abstract in this first version: physical cargo loading, bank
  wallet persistence, route-aware distance, job variety, and cancel/expiry
  rules are not yet connected.
- The separate cargo simulation already exposes load/unload events and can
  be attached to accepted jobs in a later iteration.
