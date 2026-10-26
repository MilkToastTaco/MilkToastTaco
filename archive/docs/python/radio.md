# Radio system

Core radio layer in `game/core/systems/radio.py`. Future CB / VHF / UHF
handhelds, mobiles, and base stations all go through this — no UI in v1.
Dashboards and the REPL use `radio.*` commands; other systems listen on
the bus (`radio.word`, `radio.dropout`, ...).

Speech is **not instant**. A transmission is split into words and dripped
out over time (`words_per_second` in `data/radio.xml`). Signal quality is
re-checked on every word. If a receiver falls out of range (or the TX
unkeys / powers off) mid-sentence, the rest of the message is **cut** for
that radio only.

## Quick start

```python
from game.core.systems import radio

radio.create_radio("truck", band="cb", channel=19, pos=[0, 0, 0], watts=4)
radio.create_radio("handheld", band="cb", channel=19, pos=[10, 0, 0], watts=4)

radio.talk("truck", "breaker breaker this is milk toast")
radio.tick(2.0)   # ~2.5 words/sec — call this from the game loop
heard = radio.listen("handheld")
# heard["text"]  -> words that arrived
# heard["dropped"] -> True if the signal died mid-message
```

Commands (same shape, for dashboards):

```python
from game.core.command_registry import execute
execute("radio.create", radio_id="truck", band="cb", channel=19, pos=[0, 0, 0])
execute("radio.talk", radio_id="truck", text="copy that")
execute("radio.tick", dt=2.0)
execute("radio.listen", radio_id="handheld")
```

## Bands (`data/radio.xml`)

| id  | What                         | Reference power | Notes |
|-----|------------------------------|-----------------|-------|
| `cb`  | 27 MHz Citizen Band, 40 ch | 4 W           | ch 9 emergency, ch 19 highway |
| `vhf` | VHF marine / 2 m style     | 25 W          | ch 16 distress |
| `uhf` | AU-style 80 ch UHF CB      | 5 W           | ch 5/35 emergency, ch 11 calling |

Add a band or retune physics by editing XML — do not hardcode tables in
Python. UHF channels 1–80 come from a `<channel_plan>`; named channels
overlay tags.

Distances (`base_range`) use the **same world units as `player_manager`**.
Rescale later when the world is locked to metres.

## Range + quality

```
range   ~= base_range * sqrt(watts / reference_watts) * antennas
           * height bonus * (1 - weather_penalty) * freq_factor
quality  = max(0, 1 - (distance / range)^2)   # 0 at the edge
```

Two radios only copy each other when they share a **band** and sit inside
one channel's **bandwidth**. Other live transmitters on that channel add
interference (muddies quality). `radio.environment` exposes
`weather_penalty` / `noise` for a future weather/solar system.

`radio.range from_radio to_radio` returns distance, range, quality,
`in_range`, and `tuned`.

## Devices

A radio is a transmitter, receiver, or both (`can_tx` / `can_rx`):

- `kind`: `handheld` | `mobile` | `base` | `repeater` (repeater rebroadcast is later)
- `watts` clamped to the band's `max_watts`
- `follow_player_id` / `radio.attach` rides along with `player_manager`
- `radio.set_pos` stores an explicit `[x,y,z]` and unhooks follow

RX-only scanners and TX-only beacons are just `can_tx=false` / `can_rx=false`.

## Speech stream

1. `talk(radio_id, text)` — PTT. First word goes out immediately.
2. `tick(dt)` — more words as `elapsed * words_per_second` advances.
   Optional ECS: `world.add_system(radio.RadioTickSystem())`.
3. `listen(radio_id)` — drain that radio's inbox (`consume=True` by default).
4. `stop(radio_id)` — unkey; listeners that were copying get a dropout.

A radio cannot start a second transmission until the first finishes or is
stopped. Power-off / destroy mid-PTT also cuts listeners.

## Bus topics

`radio.created`, `radio.destroyed`, `radio.tuned`, `radio.power`,
`radio.tx_start`, `radio.word` (one event **per receiver per word**),
`radio.dropout`, `radio.tx_end` (`complete` true/false). Defined in
`data/bus_events.xml`. Source is `"radio"`. Listeners can never break TX.

## Commands

Player: `radio.bands`, `radio.channels`, `radio.create`, `radio.get`,
`radio.list`, `radio.tune`, `radio.power`, `radio.set_watts`,
`radio.set_pos`, `radio.attach`, `radio.talk`, `radio.stop`, `radio.tick`,
`radio.listen`, `radio.range`.

Dev: `radio.destroy`, `radio.environment`, `radio.reset`.

## Save / load

Provider key `radio`. Devices + environment round-trip; **live speech is
ephemeral** (a PTT in progress is dropped on load). Corrupt rows are
skipped with a warning.

## Tests

`game/core/tests/test_radio.py` — XML bands, watts/range, word-by-word
timing, dropout, follow-player, commands, save/load, ECS tick.
