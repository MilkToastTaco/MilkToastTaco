"""
MTT Radio system — frequencies, range, TX/RX, streamed speech.

Future CB / UHF / VHF handhelds, mobiles, and base stations all go through
this module. No UI: dashboards talk to it via ``radio.*`` commands, other
systems shout/listen on the bus.

Speech is not instant. A transmission is a list of words dripped out over
time (``words_per_second`` from data/radio.xml). Signal is re-checked on
every word; if a receiver drops below usable quality mid-sentence, the
rest of the message is cut for that radio only.

Physics (world units, same as player_manager positions):
  range  ~= base_range * sqrt(watts / reference_watts) * antennas * height * weather
  quality = max(0, 1 - (distance / range)^2)
  other live transmitters on the same channel add interference.

Data lives in data/radio.xml — do not hardcode band tables here.
"""

from __future__ import annotations

import math
import threading
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

from game.core.xml_loader import (
    get_child_elements,
    get_element_attribute,
    get_element_text,
    load_xml_file,
)

try:
    from game.core.systems.orchestrator import warning
except ImportError:
    def warning(*a, **k):
        pass

try:
    from game.core.command_registry import command as _command
except ImportError:
    def _command(*a, **k):
        def _d(fn):
            return fn
        return _d

try:
    from game.core.bus import emit as _bus_emit
except ImportError:
    def _bus_emit(*a, **k):
        return None

try:
    from game.core.ecs.system import System as _EcsSystem
except ImportError:  # pragma: no cover - ecs always present in-repo
    class _EcsSystem:
        name = ""
        priority = 0
        required: Tuple[str, ...] = ()
        enabled = True

        def __init__(self, name: str = "", priority: int = 0) -> None:
            if name:
                self.name = name
            elif not self.name:
                self.name = type(self).__name__
            if priority:
                self.priority = priority

        def update(self, world, dt: float = 0.0) -> None:
            pass


# game/core/systems/radio.py -> parents[3] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_DEFAULT_XML = _PROJECT_ROOT / "data" / "radio.xml"

_lock = threading.RLock()


# ---------------------------------------------------------------------------
# Data types (bands from XML, devices + transmissions at runtime)
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class Channel:
    """One named/numbered frequency inside a band."""
    number: int
    mhz: float
    tag: str = ""


@dataclass(frozen=True)
class Band:
    """A frequency allocation (cb / vhf / uhf) plus physics knobs."""
    id: str
    name: str
    min_mhz: float
    max_mhz: float
    reference_watts: float
    max_watts: float
    base_range: float
    bandwidth_khz: float
    freq_exponent: float
    height_gain: float
    channels: Tuple[Channel, ...] = ()

    @property
    def center_mhz(self) -> float:
        return (self.min_mhz + self.max_mhz) / 2.0

    def channel_by_number(self, number: int) -> Optional[Channel]:
        for ch in self.channels:
            if ch.number == int(number):
                return ch
        return None

    def nearest_channel(self, mhz: float) -> Optional[Channel]:
        if not self.channels:
            return None
        return min(self.channels, key=lambda c: abs(c.mhz - mhz))


@dataclass
class RadioDefaults:
    words_per_second: float = 2.5
    dropout_quality: float = 0.08
    min_quality: float = 0.02
    interference_weight: float = 0.65
    height_scale: float = 0.002


@dataclass
class Environment:
    """Global modifiers a future weather/solar system can poke."""
    weather_penalty: float = 0.0  # 0 = clear, 1 = radio-dead storm
    noise: float = 0.0            # extra floor noise, 0-1


@dataclass
class RadioDevice:
    """A transmitter, receiver, or transceiver sitting in the world."""
    radio_id: str
    band_id: str
    freq_mhz: float
    channel: Optional[int] = None
    pos: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    watts: float = 4.0
    antenna: float = 1.0
    sensitivity: float = 1.0
    squelch: float = 0.05
    powered: bool = True
    can_tx: bool = True
    can_rx: bool = True
    kind: str = "handheld"  # handheld | mobile | base | repeater (repeater logic later)
    follow_player_id: Optional[int] = None
    owner_id: Optional[int] = None
    # Words delivered to this radio that have not been listen()'d yet.
    inbox: List[Dict[str, Any]] = field(default_factory=list)

    def as_dict(self) -> Dict[str, Any]:
        return {
            "radio_id": self.radio_id,
            "band_id": self.band_id,
            "freq_mhz": self.freq_mhz,
            "channel": self.channel,
            "pos": list(self.pos),
            "watts": self.watts,
            "antenna": self.antenna,
            "sensitivity": self.sensitivity,
            "squelch": self.squelch,
            "powered": self.powered,
            "can_tx": self.can_tx,
            "can_rx": self.can_rx,
            "kind": self.kind,
            "follow_player_id": self.follow_player_id,
            "owner_id": self.owner_id,
            "inbox_count": len(self.inbox),
        }


@dataclass
class _ListenerProg:
    """Per-receiver progress on one live transmission."""
    heard: List[str] = field(default_factory=list)
    dropped: bool = False
    started: bool = False


@dataclass
class Transmission:
    """One PTT burst: words drip out over time, independently per listener."""
    tx_id: int
    radio_id: str
    words: List[str]
    words_per_second: float
    elapsed: float = 0.0
    next_index: int = 0
    done: bool = False
    listeners: Dict[str, _ListenerProg] = field(default_factory=dict)


# ---------------------------------------------------------------------------
# Runtime state
# ---------------------------------------------------------------------------

_BANDS: Dict[str, Band] = {}
_DEFAULTS = RadioDefaults()
_LOADED_PATH: Optional[str] = None

_radios: Dict[str, RadioDevice] = {}
_transmissions: Dict[int, Transmission] = {}
_next_radio_n: int = 1
_next_tx_id: int = 1
_environment = Environment()


def _shout(topic: str, payload: Dict[str, Any]) -> None:
    """Bus emit that can never break radio logic."""
    try:
        _bus_emit(topic, payload, source="radio")
    except Exception:
        pass


def _ok(**kwargs) -> Dict[str, Any]:
    return {"status": "success", **kwargs}


def _err(message: str, **kwargs) -> Dict[str, Any]:
    return {"status": "error", "message": message, **kwargs}


def _f(text: str, default: float) -> float:
    try:
        return float(text)
    except (TypeError, ValueError):
        return default


def _i(text: str, default: int) -> int:
    try:
        return int(float(text))
    except (TypeError, ValueError):
        return default


# ---------------------------------------------------------------------------
# XML load
# ---------------------------------------------------------------------------

def _parse_channel_plan(band_el, start_number_hint: int = 1) -> List[Channel]:
    """Expand <channel_plan start_mhz step_khz count start_channel> into Channel rows."""
    out: List[Channel] = []
    for plan in get_child_elements(band_el, "channel_plan"):
        start_mhz = _f(get_element_attribute(plan, "start_mhz", "0"), 0.0)
        step_khz = _f(get_element_attribute(plan, "step_khz", "12.5"), 12.5)
        count = _i(get_element_attribute(plan, "count", "0"), 0)
        start_ch = _i(get_element_attribute(plan, "start_channel", str(start_number_hint)), start_number_hint)
        if start_mhz <= 0 or count <= 0:
            warning("radio.xml: skipping invalid channel_plan")
            continue
        step_mhz = step_khz / 1000.0
        for i in range(count):
            out.append(Channel(number=start_ch + i, mhz=start_mhz + i * step_mhz))
    return out


def _parse_band(band_el) -> Optional[Band]:
    band_id = get_element_attribute(band_el, "id", "").strip().lower()
    if not band_id:
        warning("radio.xml: band missing id, skipped")
        return None
    # Explicit channels first; channel_plan fills gaps; later <channel> can overlay tags.
    by_number: Dict[int, Channel] = {}
    for ch in _parse_channel_plan(band_el):
        by_number[ch.number] = ch
    for ch_el in get_child_elements(band_el, "channel"):
        number = _i(get_element_attribute(ch_el, "number", ""), 0)
        if number <= 0:
            warning(f"radio.xml: band '{band_id}' has a channel with no number")
            continue
        existing = by_number.get(number)
        mhz_text = get_element_attribute(ch_el, "mhz", "")
        mhz = _f(mhz_text, existing.mhz if existing else 0.0)
        tag = get_element_attribute(ch_el, "tag", existing.tag if existing else "")
        if mhz <= 0:
            warning(f"radio.xml: band '{band_id}' channel {number} missing mhz")
            continue
        by_number[number] = Channel(number=number, mhz=mhz, tag=tag.strip())
    channels = tuple(by_number[n] for n in sorted(by_number))
    return Band(
        id=band_id,
        name=get_element_attribute(band_el, "name", band_id) or band_id,
        min_mhz=_f(get_element_attribute(band_el, "min_mhz", "0"), 0.0),
        max_mhz=_f(get_element_attribute(band_el, "max_mhz", "0"), 0.0),
        reference_watts=max(0.001, _f(get_element_attribute(band_el, "reference_watts", "4"), 4.0)),
        max_watts=max(0.001, _f(get_element_attribute(band_el, "max_watts", "4"), 4.0)),
        base_range=max(0.0, _f(get_element_attribute(band_el, "base_range", "50"), 50.0)),
        bandwidth_khz=max(0.001, _f(get_element_attribute(band_el, "bandwidth_khz", "10"), 10.0)),
        freq_exponent=_f(get_element_attribute(band_el, "freq_exponent", "0.4"), 0.4),
        height_gain=_f(get_element_attribute(band_el, "height_gain", "0.002"), 0.002),
        channels=channels,
    )


def load_radio_defs(path: Optional[str] = None, force: bool = False) -> Dict[str, Band]:
    """Load bands/defaults from XML. Cached until force=True or a new path."""
    global _LOADED_PATH, _DEFAULTS
    xml_path = Path(path) if path else _DEFAULT_XML
    resolved = str(xml_path.resolve()) if xml_path.exists() else str(xml_path)
    if not force and _BANDS and _LOADED_PATH == resolved:
        return dict(_BANDS)
    root = load_xml_file(str(xml_path), strict=False)
    if root is None:
        warning(f"radio: could not load '{xml_path}', keeping previous defs")
        return dict(_BANDS)
    defaults_el = root.find("defaults")
    if defaults_el is not None:
        _DEFAULTS = RadioDefaults(
            words_per_second=max(0.1, _f(get_element_text(defaults_el, "words_per_second", "2.5"), 2.5)),
            dropout_quality=_f(get_element_text(defaults_el, "dropout_quality", "0.08"), 0.08),
            min_quality=_f(get_element_text(defaults_el, "min_quality", "0.02"), 0.02),
            interference_weight=_f(get_element_text(defaults_el, "interference_weight", "0.65"), 0.65),
            height_scale=_f(get_element_text(defaults_el, "height_scale", "0.002"), 0.002),
        )
    bands_el = root.find("bands")
    parsed: Dict[str, Band] = {}
    src = bands_el if bands_el is not None else root
    for band_el in get_child_elements(src, "band"):
        band = _parse_band(band_el)
        if band is None:
            continue
        if band.id in parsed:
            warning(f"radio.xml: duplicate band '{band.id}', overwriting")
        parsed[band.id] = band
    if not parsed:
        warning("radio.xml: no bands parsed")
        return dict(_BANDS)
    _BANDS.clear()
    _BANDS.update(parsed)
    _LOADED_PATH = resolved
    return dict(_BANDS)


def _ensure_defs() -> None:
    if not _BANDS:
        load_radio_defs()


def get_defaults() -> RadioDefaults:
    _ensure_defs()
    return _DEFAULTS


def get_band(band_id: str) -> Optional[Band]:
    _ensure_defs()
    if not isinstance(band_id, str):
        return None
    return _BANDS.get(band_id.strip().lower())


def list_bands() -> List[Dict[str, Any]]:
    _ensure_defs()
    out = []
    for b in _BANDS.values():
        out.append({
            "id": b.id,
            "name": b.name,
            "min_mhz": b.min_mhz,
            "max_mhz": b.max_mhz,
            "reference_watts": b.reference_watts,
            "max_watts": b.max_watts,
            "base_range": b.base_range,
            "bandwidth_khz": b.bandwidth_khz,
            "channels": len(b.channels),
        })
    return sorted(out, key=lambda x: x["id"])


def list_channels(band_id: str) -> List[Dict[str, Any]]:
    band = get_band(band_id)
    if band is None:
        return []
    return [{"number": c.number, "mhz": c.mhz, "tag": c.tag} for c in band.channels]


# ---------------------------------------------------------------------------
# Positions + physics
# ---------------------------------------------------------------------------

def _follow_pos(radio: RadioDevice) -> Tuple[float, float, float]:
    """Resolve a radio's live position (player follow beats stored pos)."""
    if radio.follow_player_id is None:
        return radio.pos
    try:
        from game.core.systems.player_manager import get_player_pos
        pos = get_player_pos(radio.follow_player_id)
        if pos is not None and hasattr(pos, "__len__") and len(pos) == 3:
            radio.pos = (float(pos[0]), float(pos[1]), float(pos[2]))
            return radio.pos
    except Exception as e:
        warning(f"radio {radio.radio_id}: follow_player failed: {e}")
    return radio.pos


def distance(a: Tuple[float, float, float], b: Tuple[float, float, float]) -> float:
    """Euclidean 3D distance in world units."""
    dx = float(a[0]) - float(b[0])
    dy = float(a[1]) - float(b[1])
    dz = float(a[2]) - float(b[2])
    return math.sqrt(dx * dx + dy * dy + dz * dz)


def tuned_together(tx: RadioDevice, rx: RadioDevice) -> bool:
    """True when two radios share a band and sit inside one channel's bandwidth."""
    if tx.band_id != rx.band_id:
        return False
    band = get_band(tx.band_id)
    if band is None:
        return False
    half_bw_mhz = (band.bandwidth_khz / 1000.0) / 2.0
    return abs(tx.freq_mhz - rx.freq_mhz) <= half_bw_mhz + 1e-9


def effective_range(tx: RadioDevice, rx: RadioDevice) -> float:
    """Max distance at which rx can still copy tx (world units)."""
    _ensure_defs()
    band = get_band(tx.band_id)
    if band is None:
        return 0.0
    watts = max(0.0, float(tx.watts))
    power = math.sqrt(watts / band.reference_watts)
    tx_pos = _follow_pos(tx)
    rx_pos = _follow_pos(rx)
    height = 1.0 + band.height_gain * (max(0.0, tx_pos[2]) + max(0.0, rx_pos[2])) * 0.5
    height += _DEFAULTS.height_scale * (max(0.0, tx_pos[2]) + max(0.0, rx_pos[2])) * 0.5
    weather = max(0.0, 1.0 - _environment.weather_penalty)
    # Higher than band centre -> slightly shorter range (UHF vs CB already differs by base_range).
    freq_ratio = band.center_mhz / max(tx.freq_mhz, 0.001)
    freq_factor = max(0.15, freq_ratio ** band.freq_exponent)
    rng = (
        band.base_range
        * power
        * max(0.0, tx.antenna)
        * max(0.0, rx.antenna)
        * max(0.0, rx.sensitivity)
        * height
        * weather
        * freq_factor
    )
    return max(0.0, rng)


def _raw_quality(tx: RadioDevice, rx: RadioDevice) -> float:
    rng = effective_range(tx, rx)
    if rng <= 0:
        return 0.0
    d = distance(_follow_pos(tx), _follow_pos(rx))
    if d <= 0:
        return 1.0
    t = d / rng
    if t >= 1.0:
        return 0.0
    return max(0.0, 1.0 - t * t)


def signal_quality(tx: RadioDevice, rx: RadioDevice, *, with_interference: bool = True) -> float:
    """0..1 copy quality, optionally reduced by other live transmitters on channel."""
    if not tx.powered or not rx.powered:
        return 0.0
    if not tx.can_tx or not rx.can_rx:
        return 0.0
    if not tuned_together(tx, rx):
        return 0.0
    q = _raw_quality(tx, rx)
    q = max(0.0, q - _environment.noise)
    if with_interference:
        extra = 0.0
        for other in _live_transmitters():
            if other.radio_id in (tx.radio_id, rx.radio_id):
                continue
            if not tuned_together(other, rx):
                continue
            extra += _raw_quality(other, rx)
        if extra > 0:
            q = q / (1.0 + extra * _DEFAULTS.interference_weight)
    return max(0.0, min(1.0, q))


def _live_transmitters() -> List[RadioDevice]:
    live_ids = {t.radio_id for t in _transmissions.values() if not t.done}
    return [r for rid, r in _radios.items() if rid in live_ids]


# ---------------------------------------------------------------------------
# Device CRUD
# ---------------------------------------------------------------------------

def _coerce_pos(pos) -> Tuple[float, float, float]:
    if pos is None:
        return (0.0, 0.0, 0.0)
    if not (hasattr(pos, "__len__") and len(pos) == 3):
        raise ValueError("pos must be a sequence of 3 numbers")
    return (float(pos[0]), float(pos[1]), float(pos[2]))


def _alloc_radio_id() -> str:
    global _next_radio_n
    while True:
        rid = f"radio_{_next_radio_n}"
        _next_radio_n += 1
        if rid not in _radios:
            return rid


def _tune_fields(band: Band, channel=None, freq_mhz=None) -> Tuple[float, Optional[int]]:
    """Resolve (freq, channel number) from a channel index and/or raw MHz."""
    ch_num: Optional[int] = None
    mhz: Optional[float] = None
    if channel is not None and str(channel).strip() != "":
        ch = band.channel_by_number(_i(str(channel), 0))
        if ch is None:
            raise ValueError(f"band '{band.id}' has no channel {channel}")
        ch_num = ch.number
        mhz = ch.mhz
    if freq_mhz is not None and str(freq_mhz).strip() != "":
        mhz = float(freq_mhz)
        if mhz < band.min_mhz - 1e-6 or mhz > band.max_mhz + 1e-6:
            raise ValueError(
                f"{mhz} MHz is outside band '{band.id}' ({band.min_mhz}-{band.max_mhz})"
            )
        near = band.nearest_channel(mhz)
        half_bw = (band.bandwidth_khz / 1000.0) / 2.0
        # Only snap the front-panel channel when we're actually on it.
        if near is not None and abs(near.mhz - mhz) <= half_bw + 1e-9:
            ch_num = near.number
        elif channel is None:
            ch_num = None
    if mhz is None:
        if band.channels:
            mhz = band.channels[0].mhz
            ch_num = band.channels[0].number
        else:
            mhz = band.center_mhz
    return mhz, ch_num


def create_radio(
    radio_id: Optional[str] = None,
    band: str = "cb",
    channel=None,
    freq_mhz=None,
    pos=None,
    watts=None,
    antenna: float = 1.0,
    sensitivity: float = 1.0,
    squelch: float = 0.05,
    powered: bool = True,
    can_tx: bool = True,
    can_rx: bool = True,
    kind: str = "handheld",
    follow_player_id=None,
    owner_id=None,
) -> Dict[str, Any]:
    """Register a radio. Returns a status dict (never raises for unknown band)."""
    _ensure_defs()
    band_obj = get_band(str(band))
    if band_obj is None:
        return _err(f"unknown band '{band}'", bands=[b["id"] for b in list_bands()])
    try:
        mhz, ch_num = _tune_fields(band_obj, channel, freq_mhz)
        position = _coerce_pos(pos)
    except (TypeError, ValueError) as e:
        return _err(str(e))
    w = float(band_obj.reference_watts if watts is None else watts)
    w = max(0.0, min(w, band_obj.max_watts))
    follow = None if follow_player_id in (None, "", False) else int(follow_player_id)
    owner = None if owner_id in (None, "", False) else int(owner_id)
    with _lock:
        rid = (str(radio_id).strip() if radio_id else "") or _alloc_radio_id()
        if rid in _radios:
            return _err(f"radio '{rid}' already exists")
        device = RadioDevice(
            radio_id=rid,
            band_id=band_obj.id,
            freq_mhz=mhz,
            channel=ch_num,
            pos=position,
            watts=w,
            antenna=float(antenna),
            sensitivity=float(sensitivity),
            squelch=max(0.0, float(squelch)),
            powered=bool(powered),
            can_tx=bool(can_tx),
            can_rx=bool(can_rx),
            kind=str(kind or "handheld"),
            follow_player_id=follow,
            owner_id=owner,
        )
        _radios[rid] = device
    _shout("radio.created", {"radio_id": rid, "band": band_obj.id})
    return _ok(radio=device.as_dict())


def destroy_radio(radio_id: str) -> Dict[str, Any]:
    with _lock:
        radio = _radios.get(str(radio_id))
        if radio is None:
            return _err(f"unknown radio '{radio_id}'")
        # Killing a transmitter mid-sentence cuts every listener.
        doomed = [t for t in _transmissions.values() if t.radio_id == radio.radio_id and not t.done]
        for tx in doomed:
            _cut_transmission(tx, reason="destroyed")
        del _radios[radio.radio_id]
    _shout("radio.destroyed", {"radio_id": str(radio_id)})
    return _ok(radio_id=str(radio_id))


def get_radio(radio_id: str) -> Optional[Dict[str, Any]]:
    radio = _radios.get(str(radio_id))
    if radio is None:
        return None
    _follow_pos(radio)
    return radio.as_dict()


def list_radios() -> List[Dict[str, Any]]:
    return [r.as_dict() for r in _radios.values()]


def _require(radio_id: str) -> RadioDevice:
    radio = _radios.get(str(radio_id))
    if radio is None:
        raise KeyError(f"unknown radio '{radio_id}'")
    return radio


def tune_radio(radio_id: str, band: Optional[str] = None, channel=None, freq_mhz=None) -> Dict[str, Any]:
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        band_obj = get_band(band) if band else get_band(radio.band_id)
        if band_obj is None:
            return _err(f"unknown band '{band or radio.band_id}'")
        try:
            mhz, ch_num = _tune_fields(band_obj, channel, freq_mhz)
        except (TypeError, ValueError) as e:
            return _err(str(e))
        radio.band_id = band_obj.id
        radio.freq_mhz = mhz
        radio.channel = ch_num
        if radio.watts > band_obj.max_watts:
            radio.watts = band_obj.max_watts
    _shout("radio.tuned", {"radio_id": str(radio_id), "band": band_obj.id, "freq_mhz": mhz, "channel": ch_num})
    return _ok(radio=radio.as_dict())


def set_power(radio_id: str, powered: bool = True) -> Dict[str, Any]:
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        radio.powered = bool(powered)
        if not radio.powered:
            for tx in list(_transmissions.values()):
                if tx.radio_id == radio.radio_id and not tx.done:
                    _cut_transmission(tx, reason="powered_off")
    _shout("radio.power", {"radio_id": str(radio_id), "powered": bool(powered)})
    return _ok(radio=radio.as_dict())


def set_watts(radio_id: str, watts: float) -> Dict[str, Any]:
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        band = get_band(radio.band_id)
        cap = band.max_watts if band else float(watts)
        radio.watts = max(0.0, min(float(watts), cap))
    return _ok(radio=radio.as_dict())


def set_pos(radio_id: str, pos) -> Dict[str, Any]:
    try:
        position = _coerce_pos(pos)
    except ValueError as e:
        return _err(str(e))
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        radio.pos = position
        radio.follow_player_id = None  # explicit pos unhooks follow
    return _ok(radio=radio.as_dict())


def attach_radio(radio_id: str, player_id: int) -> Dict[str, Any]:
    """Make this radio ride along with a player_manager position."""
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        radio.follow_player_id = int(player_id)
        _follow_pos(radio)
    return _ok(radio=radio.as_dict())


def set_environment(weather_penalty: float = 0.0, noise: float = 0.0) -> Dict[str, Any]:
    _environment.weather_penalty = max(0.0, min(1.0, float(weather_penalty)))
    _environment.noise = max(0.0, min(1.0, float(noise)))
    return _ok(weather_penalty=_environment.weather_penalty, noise=_environment.noise)


def get_environment() -> Dict[str, Any]:
    return {"weather_penalty": _environment.weather_penalty, "noise": _environment.noise}


# ---------------------------------------------------------------------------
# Transmit + tick (the speech stream)
# ---------------------------------------------------------------------------

def _tokenize(text: str) -> List[str]:
    if not isinstance(text, str):
        return []
    return [w for w in text.split() if w]


def _cut_listener(tx: Transmission, rx: RadioDevice, reason: str) -> None:
    prog = tx.listeners.setdefault(rx.radio_id, _ListenerProg())
    if prog.dropped:
        return
    prog.dropped = True
    heard = " ".join(prog.heard)
    rx.inbox.append({
        "tx_id": tx.tx_id,
        "from_radio": tx.radio_id,
        "word": "",
        "text": heard,
        "quality": 0.0,
        "event": "dropout",
        "reason": reason,
    })
    _shout("radio.dropout", {
        "tx_id": tx.tx_id,
        "from_radio": tx.radio_id,
        "to_radio": rx.radio_id,
        "heard": heard,
        "reason": reason,
    })


def _cut_transmission(tx: Transmission, reason: str) -> None:
    """Stop a TX and dropout every listener that had started hearing it."""
    tx.done = True
    src = _radios.get(tx.radio_id)
    for rid, prog in list(tx.listeners.items()):
        rx = _radios.get(rid)
        if rx is None or prog.dropped or not prog.started:
            continue
        _cut_listener(tx, rx, reason)
    _shout("radio.tx_end", {
        "tx_id": tx.tx_id,
        "radio_id": tx.radio_id,
        "complete": False,
        "reason": reason,
        "words_sent": tx.next_index,
        "word_count": len(tx.words),
    })


def _usable(tx_dev: RadioDevice, rx: RadioDevice) -> Tuple[float, bool]:
    """Return (quality, hearable). Hearable means above squelch and min_quality."""
    q = signal_quality(tx_dev, rx, with_interference=True)
    floor = max(rx.squelch, _DEFAULTS.min_quality)
    return q, q >= floor


def _deliver_word(tx: Transmission, word: str, index: int) -> None:
    tx_dev = _radios.get(tx.radio_id)
    if tx_dev is None or not tx_dev.powered:
        _cut_transmission(tx, reason="missing_or_off")
        return
    for rx in list(_radios.values()):
        if rx.radio_id == tx.radio_id or not rx.can_rx or not rx.powered:
            continue
        prog = tx.listeners.setdefault(rx.radio_id, _ListenerProg())
        if prog.dropped:
            continue
        q, hearable = _usable(tx_dev, rx)
        if not hearable:
            if prog.started:
                # Was copying, now gone — rest of the sentence never arrives.
                cutoff = "dropout" if q < _DEFAULTS.dropout_quality else "squelch"
                _cut_listener(tx, rx, reason=cutoff)
            continue
        prog.started = True
        prog.heard.append(word)
        rx.inbox.append({
            "tx_id": tx.tx_id,
            "from_radio": tx.radio_id,
            "word": word,
            "index": index,
            "quality": round(q, 4),
            "event": "word",
        })
        _shout("radio.word", {
            "tx_id": tx.tx_id,
            "from_radio": tx.radio_id,
            "to_radio": rx.radio_id,
            "word": word,
            "index": index,
            "quality": round(q, 4),
        })


def _words_due(tx: Transmission) -> int:
    """How many words should have been spoken by tx.elapsed (word 0 at t=0)."""
    if tx.words_per_second <= 0:
        return len(tx.words)
    due = int(tx.elapsed * tx.words_per_second) + 1
    return min(len(tx.words), max(0, due))


def _advance_tx(tx: Transmission, dt: float) -> None:
    if tx.done:
        return
    tx.elapsed += max(0.0, float(dt))
    due = _words_due(tx)
    while tx.next_index < due and not tx.done:
        _deliver_word(tx, tx.words[tx.next_index], tx.next_index)
        tx.next_index += 1
    if not tx.done and tx.next_index >= len(tx.words):
        tx.done = True
        _shout("radio.tx_end", {
            "tx_id": tx.tx_id,
            "radio_id": tx.radio_id,
            "complete": True,
            "reason": "finished",
            "words_sent": tx.next_index,
            "word_count": len(tx.words),
        })


def talk(radio_id: str, text: str) -> Dict[str, Any]:
    """PTT: start streaming ``text`` word-by-word from this radio."""
    _ensure_defs()
    words = _tokenize(text)
    if not words:
        return _err("message is empty")
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        if not radio.powered:
            return _err("radio is powered off")
        if not radio.can_tx:
            return _err("radio cannot transmit")
        if radio.watts <= 0:
            return _err("transmit watts is 0")
        for existing in _transmissions.values():
            if existing.radio_id == radio.radio_id and not existing.done:
                return _err("radio is already transmitting")
        global _next_tx_id
        tx_id = _next_tx_id
        _next_tx_id += 1
        tx = Transmission(
            tx_id=tx_id,
            radio_id=radio.radio_id,
            words=words,
            words_per_second=_DEFAULTS.words_per_second,
        )
        _transmissions[tx_id] = tx
        _shout("radio.tx_start", {
            "tx_id": tx_id,
            "radio_id": radio.radio_id,
            "word_count": len(words),
            "band": radio.band_id,
            "freq_mhz": radio.freq_mhz,
            "channel": radio.channel,
        })
        # First word leaves immediately (key-down); the rest wait on tick().
        _advance_tx(tx, 0.0)
    return _ok(
        tx_id=tx_id,
        radio_id=radio.radio_id,
        word_count=len(words),
        words_per_second=_DEFAULTS.words_per_second,
        duration_s=(len(words) - 1) / _DEFAULTS.words_per_second,
    )


def stop_talk(radio_id: str) -> Dict[str, Any]:
    """Unkey: cut the current transmission (listeners hear a dropout)."""
    with _lock:
        found = None
        for tx in _transmissions.values():
            if tx.radio_id == str(radio_id) and not tx.done:
                found = tx
                break
        if found is None:
            return _err(f"radio '{radio_id}' is not transmitting")
        _cut_transmission(found, reason="unkey")
        return _ok(tx_id=found.tx_id, radio_id=str(radio_id), words_sent=found.next_index)


def tick(dt: float = 0.0) -> Dict[str, Any]:
    """Advance live transmissions by ``dt`` seconds. Safe to call every game tick."""
    delivered = 0
    finished = 0
    with _lock:
        for radio in _radios.values():
            _follow_pos(radio)
        for tx in list(_transmissions.values()):
            if tx.done:
                continue
            before = tx.next_index
            try:
                _advance_tx(tx, dt)
            except Exception as e:
                warning(f"radio tick failed for tx {tx.tx_id}: {e}")
                _cut_transmission(tx, reason="tick_error")
            delivered += max(0, tx.next_index - before)
            if tx.done:
                finished += 1
        # Drop finished transmissions from the live table (inbox already holds words).
        dead = [tid for tid, tx in _transmissions.items() if tx.done]
        for tid in dead:
            _transmissions.pop(tid, None)
    return _ok(delivered_words=delivered, finished=finished, live=len(_transmissions))


def listen(radio_id: str, consume: bool = True) -> Dict[str, Any]:
    """Return queued receive events. consume=True (default) clears the inbox."""
    with _lock:
        try:
            radio = _require(radio_id)
        except KeyError as e:
            return _err(str(e))
        events = list(radio.inbox)
        if consume:
            radio.inbox.clear()
        words = [e["word"] for e in events if e.get("event") == "word" and e.get("word")]
        dropped = any(e.get("event") == "dropout" for e in events)
        return _ok(
            radio_id=radio.radio_id,
            events=events,
            text=" ".join(words),
            dropped=dropped,
        )


def range_between(from_radio: str, to_radio: str) -> Dict[str, Any]:
    with _lock:
        try:
            tx = _require(from_radio)
            rx = _require(to_radio)
        except KeyError as e:
            return _err(str(e))
        _follow_pos(tx)
        _follow_pos(rx)
        rng = effective_range(tx, rx)
        dist = distance(tx.pos, rx.pos)
        q = signal_quality(tx, rx)
        return _ok(
            from_radio=tx.radio_id,
            to_radio=rx.radio_id,
            distance=dist,
            range=rng,
            quality=round(q, 4),
            in_range=q >= max(rx.squelch, _DEFAULTS.min_quality),
            tuned=tuned_together(tx, rx),
        )


def active_transmissions() -> List[Dict[str, Any]]:
    out = []
    for tx in _transmissions.values():
        if tx.done:
            continue
        out.append({
            "tx_id": tx.tx_id,
            "radio_id": tx.radio_id,
            "next_index": tx.next_index,
            "word_count": len(tx.words),
            "elapsed": tx.elapsed,
        })
    return out


def reset() -> None:
    """Wipe runtime radios/transmissions. Band XML cache stays loaded."""
    global _next_radio_n, _next_tx_id
    with _lock:
        _radios.clear()
        _transmissions.clear()
        _next_radio_n = 1
        _next_tx_id = 1
        _environment.weather_penalty = 0.0
        _environment.noise = 0.0


def _reset_for_tests() -> None:
    """Test isolation: runtime + reload XML so tests see the real data file."""
    reset()
    load_radio_defs(force=True)


# ---------------------------------------------------------------------------
# ECS tick shim — World.update(dt) can drive speech without a UI
# ---------------------------------------------------------------------------

class RadioTickSystem(_EcsSystem):
    """Optional ECS system: each World.update(dt) calls radio.tick(dt)."""
    name = "RadioTick"
    priority = 40

    def update(self, world, dt: float = 0.0) -> None:
        tick(dt)


# ---------------------------------------------------------------------------
# Save / load (devices + environment; live speech is ephemeral)
# ---------------------------------------------------------------------------

def _save_radio() -> Dict[str, Any]:
    with _lock:
        return {
            "next_radio_n": _next_radio_n,
            "environment": {
                "weather_penalty": _environment.weather_penalty,
                "noise": _environment.noise,
            },
            "radios": [r.as_dict() for r in _radios.values()],
        }


def _load_radio(state) -> None:
    if not isinstance(state, dict):
        warning(f"radio load: expected dict, got {type(state).__name__}")
        return
    reset()
    env = state.get("environment") or {}
    try:
        _environment.weather_penalty = float(env.get("weather_penalty", 0) or 0)
        _environment.noise = float(env.get("noise", 0) or 0)
    except (TypeError, ValueError):
        warning("radio load: bad environment, using defaults")
    global _next_radio_n
    try:
        _next_radio_n = int(state.get("next_radio_n") or 1)
    except (TypeError, ValueError):
        _next_radio_n = 1
    rows = state.get("radios") or []
    if not isinstance(rows, list):
        warning("radio load: radios is not a list, skipped")
        return
    for row in rows:
        if not isinstance(row, dict):
            warning("radio load: skipping corrupt radio row")
            continue
        rid = str(row.get("radio_id") or "").strip()
        if not rid:
            warning("radio load: skipping radio with no id")
            continue
        result = create_radio(
            radio_id=rid,
            band=row.get("band_id") or "cb",
            channel=row.get("channel"),
            freq_mhz=row.get("freq_mhz"),
            pos=row.get("pos"),
            watts=row.get("watts"),
            antenna=row.get("antenna", 1.0),
            sensitivity=row.get("sensitivity", 1.0),
            squelch=row.get("squelch", 0.05),
            powered=bool(row.get("powered", True)),
            can_tx=bool(row.get("can_tx", True)),
            can_rx=bool(row.get("can_rx", True)),
            kind=row.get("kind") or "handheld",
            follow_player_id=row.get("follow_player_id"),
            owner_id=row.get("owner_id"),
        )
        if result.get("status") != "success":
            warning(f"radio load: skipped '{rid}': {result.get('message')}")


try:
    from game.core.systems.save_registry import register_save_provider as _reg
    _reg("radio", _save_radio, _load_radio)
except Exception:
    pass


# ---------------------------------------------------------------------------
# Dashboard / REPL commands
# ---------------------------------------------------------------------------

@_command("radio.bands", "List radio bands (cb, vhf, uhf, ...)", category="player")
def cmd_bands() -> List[Dict[str, Any]]:
    return list_bands()


@_command("radio.channels", "List channels for a band", category="player")
def cmd_channels(band: str) -> List[Dict[str, Any]]:
    return list_channels(band)


@_command("radio.create", "Create a radio (band/channel/watts/pos)", category="player")
def cmd_create(
    radio_id: str = "",
    band: str = "cb",
    channel=None,
    freq_mhz=None,
    pos=None,
    watts=None,
    antenna: float = 1.0,
    can_tx: bool = True,
    can_rx: bool = True,
    kind: str = "handheld",
    follow_player_id=None,
    owner_id=None,
) -> Dict[str, Any]:
    return create_radio(
        radio_id=radio_id or None,
        band=band,
        channel=channel,
        freq_mhz=freq_mhz,
        pos=pos,
        watts=watts,
        antenna=antenna,
        can_tx=can_tx,
        can_rx=can_rx,
        kind=kind,
        follow_player_id=follow_player_id,
        owner_id=owner_id,
    )


@_command("radio.destroy", "Destroy a radio", category="dev")
def cmd_destroy(radio_id: str) -> Dict[str, Any]:
    return destroy_radio(radio_id)


@_command("radio.get", "Get one radio's state", category="player")
def cmd_get(radio_id: str):
    data = get_radio(radio_id)
    if data is None:
        return _err(f"unknown radio '{radio_id}'")
    return data


@_command("radio.list", "List all radios", category="player")
def cmd_list() -> List[Dict[str, Any]]:
    return list_radios()


@_command("radio.tune", "Tune a radio to a band/channel/MHz", category="player")
def cmd_tune(radio_id: str, band: str = "", channel=None, freq_mhz=None) -> Dict[str, Any]:
    return tune_radio(radio_id, band=band or None, channel=channel, freq_mhz=freq_mhz)


@_command("radio.power", "Turn a radio on or off", category="player")
def cmd_power(radio_id: str, powered: bool = True) -> Dict[str, Any]:
    return set_power(radio_id, powered=powered)


@_command("radio.set_watts", "Set transmit watts (clamped to band max)", category="player")
def cmd_set_watts(radio_id: str, watts: float) -> Dict[str, Any]:
    return set_watts(radio_id, watts)


@_command("radio.set_pos", "Set a radio's world position [x,y,z] (unhooks follow)", category="player")
def cmd_set_pos(radio_id: str, pos) -> Dict[str, Any]:
    return set_pos(radio_id, pos)


@_command("radio.attach", "Attach a radio to a player so it follows their position", category="player")
def cmd_attach(radio_id: str, player_id: int) -> Dict[str, Any]:
    return attach_radio(radio_id, player_id)


@_command("radio.talk", "Transmit text (streams word-by-word; call radio.tick)", category="player")
def cmd_talk(radio_id: str, text: str) -> Dict[str, Any]:
    return talk(radio_id, text)


@_command("radio.stop", "Unkey / stop the current transmission", category="player")
def cmd_stop(radio_id: str) -> Dict[str, Any]:
    return stop_talk(radio_id)


@_command("radio.tick", "Advance radio speech by dt seconds", category="player")
def cmd_tick(dt: float = 0.4) -> Dict[str, Any]:
    return tick(dt)


@_command("radio.listen", "Read received words (consume inbox by default)", category="player")
def cmd_listen(radio_id: str, consume: bool = True) -> Dict[str, Any]:
    return listen(radio_id, consume=consume)


@_command("radio.range", "Distance, range, and signal quality between two radios", category="player")
def cmd_range(from_radio: str, to_radio: str) -> Dict[str, Any]:
    return range_between(from_radio, to_radio)


@_command("radio.environment", "Get or set weather_penalty / noise (0-1)", category="dev")
def cmd_environment(weather_penalty=None, noise=None) -> Dict[str, Any]:
    if weather_penalty is None and noise is None:
        return get_environment()
    wp = _environment.weather_penalty if weather_penalty is None else weather_penalty
    ns = _environment.noise if noise is None else noise
    return set_environment(wp, ns)


@_command("radio.reset", "Destroy all radios and live transmissions (dev)", category="dev")
def cmd_reset() -> Dict[str, Any]:
    reset()
    return _ok()


__all__ = [
    "Band",
    "Channel",
    "RadioDevice",
    "RadioTickSystem",
    "Transmission",
    "active_transmissions",
    "attach_radio",
    "create_radio",
    "destroy_radio",
    "distance",
    "effective_range",
    "get_band",
    "get_defaults",
    "get_environment",
    "get_radio",
    "list_bands",
    "list_channels",
    "list_radios",
    "listen",
    "load_radio_defs",
    "range_between",
    "reset",
    "set_environment",
    "set_pos",
    "set_power",
    "set_watts",
    "signal_quality",
    "stop_talk",
    "talk",
    "tick",
    "tune_radio",
    "tuned_together",
    "_reset_for_tests",
]
