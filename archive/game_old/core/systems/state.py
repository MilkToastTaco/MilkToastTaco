# Manages current game state.
# Central home for per-player money + wanted_level. Plain dict + functions only.
from __future__ import annotations

import math

try:
    from game.core.systems.orchestrator import warning
except ImportError:
    def warning(m): print(m)

# Bus emit (lazy-safe): economy.balance_changed shouts. Never allowed to
# break money logic, so all emits go through _shout() which swallows errors.
try:
    from game.core.bus import emit as _bus_emit
except ImportError:
    def _bus_emit(*a, **k):
        return None


def _shout(topic, payload):
    """Emit a bus event; never raise (money logic must not depend on listeners)."""
    try:
        _bus_emit(topic, payload, source="state")
    except Exception:
        pass

DEFAULT_MONEY = 0
DEFAULT_WANTED = 0

# Store all players in a dictionary
players = {
    1: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    2: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    3: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    4: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    5: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    6: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
    7: {"money": DEFAULT_MONEY, "wanted_level": DEFAULT_WANTED},
}


def _ensure(player_id):
    """Make sure a player entry exists, return it."""
    pid = int(player_id)
    if pid not in players:
        players[pid] = {"money": float(DEFAULT_MONEY), "wanted_level": DEFAULT_WANTED}
    return players[pid]


def _coerce_amount(value, *, allow_zero: bool, field: str = "amount") -> float:
    """Coerce a money value to a finite float with consistent errors.

    Rejects bools, non-numeric strings, NaN/inf. Callers decide whether
    zero is allowed (set_balance yes, add/deduct no).
    """
    if isinstance(value, bool):
        raise ValueError(f"{field} must be a number, got bool")
    try:
        coerced = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{field} must be numeric, got {value!r}") from exc
    if not math.isfinite(coerced):
        raise ValueError(f"{field} must be finite, got {value!r}")
    if allow_zero:
        if coerced < 0:
            raise ValueError("amount must be >= 0")
    elif coerced <= 0:
        raise ValueError("amount must be > 0")
    return coerced


def update_player_money(player_id, value):
    """Set the player's money value. Returns the new balance."""
    amount = _coerce_amount(value, allow_zero=True)
    data = _ensure(player_id)
    data["money"] = float(amount)
    # Shout so HUD/dashboards/systems can react (set_balance delegates here).
    _shout("economy.balance_changed", {"player_id": int(player_id), "balance": float(data["money"])})
    return float(data["money"])


def update_player_wanted_level(player_id, value):
    """Set wanted level (0-10). Returns the new level."""
    data = _ensure(player_id)
    data["wanted_level"] = int(value)
    return int(data["wanted_level"])


def get_player_stat(player_id, stat):
    """Return one stat for a player, or None if missing."""
    try:
        pid = int(player_id)
    except (TypeError, ValueError):
        warning("Provided Player ID is not recognized. Please try again. Action aborted.")
        return None
    if pid not in players:
        warning("Provided Player ID is not recognized. Please try again. Action aborted.")
        return None
    if stat not in players[pid]:
        warning(f"Stat '{stat}' does not exist for this player.")
        return None
    return players[pid][stat]


# --- Money API (wallet delegates here) ---

def get_balance(player_id) -> float:
    return float(_ensure(player_id)["money"])


def set_balance(player_id, amount: float) -> float:
    # Validated + coerced consistently via _coerce_amount (strings like "100"
    # work, bools/NaN/inf/negatives raise ValueError).
    return update_player_money(player_id, _coerce_amount(amount, allow_zero=True))


def add_funds(player_id, amount: float) -> float:
    amount = _coerce_amount(amount, allow_zero=False)
    data = _ensure(player_id)
    data["money"] = float(data["money"] + amount)
    _shout("economy.balance_changed", {"player_id": int(player_id), "balance": float(data["money"])})
    return float(data["money"])


def deduct_funds(player_id, amount: float) -> bool:
    """Deduct if enough funds. Returns True on success, False if insufficient."""
    amount = _coerce_amount(amount, allow_zero=False)
    data = _ensure(player_id)
    if float(data["money"]) + 1e-9 < amount:
        return False
    data["money"] = float(data["money"] - amount)
    # Only shout on actual change (insufficient-funds attempts stay quiet).
    _shout("economy.balance_changed", {"player_id": int(player_id), "balance": float(data["money"])})
    return True


def can_afford(player_id, amount: float) -> bool:
    amount = _coerce_amount(amount, allow_zero=False)
    return get_balance(player_id) + 1e-9 >= amount


# --- Save / Load (saves everything state manages) ---

def _save_state():
    return {
        str(pid): {"money": float(d.get("money", 0)), "wanted_level": int(d.get("wanted_level", 0))}
        for pid, d in players.items()
    }


def _load_state(state):
    if not isinstance(state, dict):
        warning(f"_load_state: expected dict, got {type(state).__name__}")
        return
    players.clear()
    for k, v in state.items():
        try:
            pid = int(k)
            if isinstance(v, dict):
                players[pid] = {
                    "money": float(v.get("money", DEFAULT_MONEY)),
                    "wanted_level": int(v.get("wanted_level", DEFAULT_WANTED)),
                }
            else:
                # tolerate legacy plain-number entry: treat as money
                players[pid] = {"money": float(v), "wanted_level": DEFAULT_WANTED}
        except Exception as e:
            warning(f"_load_state for '{k}': {e}")


def _save_money_slice():
    # compat for HUD / old saves that expect wallet/economy keys
    return {str(pid): float(d.get("money", 0)) for pid, d in players.items()}


def _load_money_slice(state):
    if not isinstance(state, dict):
        warning(f"_load_money_slice: expected dict, got {type(state).__name__}")
        return
    for k, v in state.items():
        try:
            pid = int(k)
            data = _ensure(pid)
            if isinstance(v, dict) and "money" in v:
                data["money"] = float(v["money"])
            else:
                data["money"] = float(v)
        except Exception as e:
            warning(f"_load_money_slice for '{k}': {e}")


# Canonical source of truth for money saves is "state" (full per-player
# money + wanted_level). Old saves may contain "wallet"/"economy" slices;
# save_manager.load_game maps those alias keys onto _load_money_slice.
try:
    from game.core.systems.save_registry import register_save_provider as _reg
    _reg("state", _save_state, _load_state)
except Exception:
    pass
