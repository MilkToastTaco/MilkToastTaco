"""
MTT Dashboard V2 — Python backend for pywebview.

Mirrors the Dashboard and XMB architecture:
  - dashboard_v2.py  -> Python API exposed via pywebview JS bridge
  - static/dashboard_v2.html -> UI layer (Game System Debugger, XMB-themed)

Lives in its own folder: game/core/renderer/dashboard_v2/ with its own static/ folder.
Re-uses XMB settings (theme, fullscreen) from xmbsettings.xml so V2 looks
consistent with the XMB. Fullscreen is honoured the same way as other dashboards.

Spawned from XMB via XMBDashboardAPI.launch_dashboard_v2() and runnable
standalone:
    python -m game.core.renderer.dashboard_v2.dashboard_v2
    python -m game.core.renderer.dashboard_v2.dashboard_v2 --debug
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from typing import Any, Dict, Optional

# Paths --------------------------------------------------------------------
# game/core/renderer/dashboard_v2/dashboard_v2.py -> parents[4] -> MilkToastTaco/
PROJECT_ROOT = Path(__file__).resolve().parents[4]
STATIC_DIR = Path(__file__).parent / "static"
DASHBOARD_V2_HTML_PATH = STATIC_DIR / "dashboard_v2.html"

# Support both direct file execution and `python -m game.core.renderer.dashboard_v2.dashboard_v2`
if str(PROJECT_ROOT) not in sys.path:
    sys.path.insert(0, str(PROJECT_ROOT))


def get_dashboard_v2_html_path() -> str:
    """Absolute path to static/dashboard_v2.html."""
    return str(DASHBOARD_V2_HTML_PATH.resolve())


# ---------------------------------------------------------------------------
# Dashboard V2 API — exposed to JS via pywebview.api.*
# ---------------------------------------------------------------------------

class DashboardV2API:
    """Python API for the MTT Dashboard V2 frontend (pywebview bridge)."""

    def __init__(self):
        self.game_state = {
            "started": False,
            "mode": "debug",
        }
        # in-memory save editing: mirrors dashboard.py caching
        self._current_save: Optional[str] = None
        self._current_data: Optional[Dict[str, Any]] = None

    # -- settings (reuse XMB settings) -------------------------------------

    def get_xmb_settings(self):
        from game.core.renderer.main_menu.xmb_settings import load_settings
        return {"status": "success", "settings": load_settings()}

    def set_fullscreen(self, enabled: bool):
        from game.core.renderer.main_menu.xmb_settings import load_settings, save_settings
        s = load_settings()
        s["fullscreen"] = bool(enabled)
        save_settings(s)
        try:
            import webview
            if webview.windows:
                w = webview.windows[0]
                if hasattr(w, "toggle_fullscreen"):
                    is_fs = getattr(w, "fullscreen", False)
                    if bool(is_fs) != bool(enabled):
                        w.toggle_fullscreen()
                elif hasattr(w, "fullscreen"):
                    w.fullscreen = bool(enabled)
        except Exception:
            pass
        return {"status": "success", "settings": s}

    def set_theme(self, theme: str):
        from game.core.renderer.main_menu.xmb_settings import load_settings, save_settings, VALID_THEMES
        if theme not in VALID_THEMES:
            return {"status": "error", "message": f"Unknown theme '{theme}'"}
        s = load_settings()
        s["theme"] = theme
        save_settings(s)
        return {"status": "success", "settings": s}

    def get_available_themes(self):
        from game.core.renderer.main_menu.xmb_settings import THEMES
        return {"status": "success", "themes": THEMES}

    # -- saves / state (delegate to save manager, read-only HUD) -----------

    def list_saves(self):
        try:
            from game.core.systems.save_manager import list_saves as _list
            saves = _list()
            return {"status": "success", "saves": saves}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def get_saves(self):
        return self.list_saves()

    def list_saves_detailed(self):
        """Return saves with meta (name, saved_at, version) for save-menu grid."""
        try:
            from game.core.systems.save_manager import _resolve_save_dir, _sanitize_filename
            from game.core.xml_loader import load_xml_file
            save_dir = _resolve_save_dir()
            saves = []
            for p in sorted(save_dir.glob("*.xml")):
                try:
                    root = load_xml_file(str(p), strict=False)
                    if root is None:
                        saves.append({"name": p.stem, "exists": True, "saved_at": None, "version": None, "error": "corrupt"})
                        continue
                    saves.append({
                        "name": p.stem,
                        "exists": True,
                        "saved_at": root.get("saved_at"),
                        "version": root.get("version"),
                        "save_name_attr": root.get("name", p.stem),
                    })
                except Exception as e:
                    saves.append({"name": p.stem, "exists": True, "saved_at": None, "error": str(e)})
            return {"status": "success", "saves": saves}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def save_game(self, save_name: str):
        """Save current state to a slot/file. Exposed to JS save-menu."""
        try:
            # Ensure all providers are registered before saving (so empty saves don't happen on fresh boot)
            try:
                import game.core.systems.wallet  # noqa: F401
                import game.core.systems.player_ownership  # noqa: F401
                import game.core.systems.vehicle_shop  # noqa: F401
                import game.core.systems.inventory_manager  # noqa: F401
                import game.core.systems.player_manager  # noqa: F401
                import game.core.systems.realestate  # noqa: F401
            except Exception:
                pass
            from game.core.systems.save_manager import save_game as _save
            if not save_name or not str(save_name).strip():
                return {"status": "error", "message": "save_name required"}
            path = _save(str(save_name).strip())
            self._current_save = str(save_name).strip()
            # also update _current_data cache by re-reading?
            try:
                self.load_save(self._current_save)
            except Exception:
                pass
            return {"status": "success", "save": self._current_save, "path": path, "message": f"Saved to {self._current_save}.xml"}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def get_save_slot_info(self, slot: int):
        """Helper for JS: get info for slot 1..20 (maps to save name slot<slot>)."""
        try:
            slot = int(slot)
            if not 1 <= slot <= 20:
                return {"status": "error", "message": "slot must be 1..20"}
            name = f"slot{slot}"
            return self.load_save(name)
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def load_game(self, save_name: str):
        """Restore live game state from a save (for slot Load)."""
        try:
            from game.core.systems.save_manager import load_game as _load
            if not save_name or not str(save_name).strip():
                return {"status": "error", "message": "save_name required"}
            ok = _load(str(save_name).strip())
            if not ok:
                return {"status": "error", "message": f"Save '{save_name}' not found or failed to load"}
            self._current_save = str(save_name).strip()
            # refresh cache
            try:
                self.load_save(self._current_save)
            except Exception:
                pass
            return {"status": "success", "save": self._current_save, "message": f"Loaded {self._current_save}.xml"}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def load_save(self, save_name: str):
        try:
            from game.core.xml_loader import load_xml_file
            from game.core.systems.save_manager import _resolve_save_dir, _sanitize_filename
            from game.core.systems.xml_codec import element_to_value

            save_dir = _resolve_save_dir()
            fname = f"{_sanitize_filename(save_name)}.xml"
            fpath = save_dir / fname
            root = load_xml_file(str(fpath), strict=False)
            if root is None:
                return {"status": "error", "message": f"Save '{save_name}' not found or corrupt"}

            systems_el = root.find("systems")
            data: Dict[str, Any] = {}
            if systems_el is not None:
                for sys_el in systems_el.findall("system"):
                    key = sys_el.get("key", "")
                    try:
                        data[key] = element_to_value(sys_el)
                    except Exception as e:
                        data[key] = {"_error": str(e)}

            meta = {
                "name": root.get("name", save_name),
                "version": root.get("version"),
                "saved_at": root.get("saved_at"),
            }
            self._current_save = save_name
            self._current_data = {"meta": meta, "systems": data}
            return {"status": "success", "save": save_name, "meta": meta, "systems": data}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def get_state(self, save_name: Optional[str] = None):
        """Bridge for dashboard_v2.html to pull structured MTT state (HUD)."""
        try:
            from game.core.renderer.main_menu.xmb_settings import load_settings
            xmb_settings = load_settings()
        except Exception:
            xmb_settings = {"fullscreen": False, "theme": "default"}

        try:
            from game.core.systems.save_manager import list_saves as _list
            saves = _list()
        except Exception:
            saves = []

        systems: Dict[str, Any] = {}
        meta: Dict[str, Any] = {}
        current = self._current_save

        if save_name is not None:
            res = self.load_save(save_name)
            if res.get("status") == "success":
                systems = res.get("systems", {})
                meta = res.get("meta", {})
                current = save_name
            else:
                return {"status": "error", "message": res.get("message", "load failed"), "saves": saves, "xmb_settings": xmb_settings}
        elif self._current_data and "systems" in self._current_data:
            systems = self._current_data.get("systems", {})
            meta = self._current_data.get("meta", {})
        else:
            try:
                from game.core.systems.save_registry import get_providers
                for key, (save_fn, _) in get_providers().items():
                    try:
                        systems[key] = save_fn()
                    except Exception as e:
                        systems[key] = {"_error": str(e)}
            except Exception as e:
                systems = {"_error": str(e)}

        hud = self._build_hud_summary(systems)

        return {
            "status": "success",
            "saves": saves,
            "current_save": current,
            "meta": meta,
            "systems": systems,
            "hud": hud,
            "xmb_settings": xmb_settings,
        }

        # -- command registry bridge (autodiscovering, shared via bridge mixin) --
    # Inherits autodiscover behaviour from game.core.renderer.bridge.CommandBridgeMixin
    # so new @command files appear automatically in V2 (shows all) and
    # future dashboards/game share the same bridge.
    def call_command(self, name: str, args=None):
        from game.core.renderer.bridge import bridge_call_command as _bcc

        return _bcc(name, args)

    def call_function(self, function_id, args=None):
        from game.core.renderer.bridge import CommandBridgeMixin as _CBM

        # Delegate via mixin to keep alias semantics (list-wrapped ids, etc.)
        return _CBM.call_function(self, function_id, args)

    def list_commands(self, category: str | None = None, refresh: bool = False):
        from game.core.renderer.bridge import bridge_list_commands as _blc

        res = _blc(category, refresh=refresh)
        # Normalise to {status, commands, category} shape expected by JS
        if res.get("status") == "success":
            res["category"] = category
        return res

    def get_commands(self, category: str | None = None, refresh: bool = False):
        return self.list_commands(category, refresh=refresh)

    def refresh_commands(self):
        """Force filesystem rescan — JS can call refresh_commands() after adding new @command files."""
        return self.list_commands(refresh=True)

    def get_game_status(self):
        return {"status": "success", "game_state": self.game_state}

    # -- Banks API (friendly wrapper around bank.py, no Build Args needed) -------
    def get_banks(self, player_id: int = 1):
        try:
            from game.core.systems.bank import get_all_banks_for_player, get_memberships
            pid = int(player_id)
            return {"status": "success", "banks": get_all_banks_for_player(pid), "memberships": get_memberships(pid)}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def get_bank_memberships(self, player_id: int = 1):
        try:
            from game.core.systems.bank import get_memberships
            pid = int(player_id)
            mems = get_memberships(pid)
            total = sum(int(m.get("subscription_fee", 0)) for m in mems)
            return {"status": "success", "memberships": mems, "total_monthly_fee": total, "count": len(mems)}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def join_bank(self, bank_id: str, player_id: int = 1):
        try:
            from game.core.systems.bank import apply_bank_membership
            return apply_bank_membership(int(player_id), str(bank_id))
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def leave_bank(self, bank_id: str, player_id: int = 1):
        try:
            from game.core.systems.bank import leave_bank
            return leave_bank(int(player_id), str(bank_id))
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def transfer_money(self, from_card: str, to_card: str, amount: float, player_id: int = 1):
        try:
            from game.core.systems.bank import transfer_funds
            return transfer_funds(int(player_id), str(from_card), str(to_card), float(amount))
        except Exception as e:
            return {"status": "error", "message": str(e)}

    # Expose command for output demo (so /output can be typed even without args)
    # Actual output emission is via get_output/poll_output; no extra command needed.

    def _build_hud_summary(self, systems: Dict[str, Any]) -> Dict[str, Any]:
        hud: Dict[str, Any] = {}
        players = systems.get("players") or {}
        hud["player_count"] = len(players) if isinstance(players, dict) else 0
        try:
            if isinstance(players, dict) and players:
                first_key = sorted(players.keys(), key=lambda k: int(k) if str(k).isdigit() else k)[0]
                pos = players[first_key]
                hud["player_pos"] = list(pos) if isinstance(pos, (list, tuple)) else pos
                hud["player_id"] = first_key
            else:
                hud["player_pos"] = [0, 0, 0]
        except Exception:
            hud["player_pos"] = [0, 0, 0]

        inv = systems.get("inventory") or {}
        if isinstance(inv, dict) and inv:
            total_stacks = 0
            total_items = 0
            for pid, idata in inv.items():
                if isinstance(idata, dict):
                    stacks = idata.get("stacks", [])
                    total_stacks += len(stacks) if isinstance(stacks, list) else 0
                    for s in stacks if isinstance(stacks, list) else []:
                        try:
                            total_items += int(s.get("quantity", 0))
                        except Exception:
                            pass
            hud["inventory_stacks"] = total_stacks
            hud["inventory_items"] = total_items
        else:
            hud["inventory_stacks"] = 0
            hud["inventory_items"] = 0

        for k in ("vehicles", "world", "construction", "weather"):
            if k in systems:
                v = systems[k]
                if isinstance(v, dict):
                    hud[f"{k}_keys"] = list(v.keys())[:6]
                elif isinstance(v, list):
                    hud[f"{k}_count"] = len(v)

        # --- Economy HUD (mirrors Dashboard) ----------------------------------
        raw_wallet = systems.get("wallet") or systems.get("economy") or {}
        if isinstance(raw_wallet, dict) and raw_wallet:
            wallet_all: Dict[str, float] = {}
            for kk, vv in raw_wallet.items():
                try:
                    wallet_all[str(kk)] = float(vv)  # type: ignore
                except Exception:
                    continue
            if wallet_all:
                pid_key = str(hud.get("player_id", "1"))
                if pid_key not in wallet_all:
                    try:
                        pid_key = sorted(wallet_all.keys(), key=lambda x: int(x) if str(x).isdigit() else x)[0]
                    except Exception:
                        pid_key = next(iter(wallet_all))
                hud["wallet_balance"] = wallet_all.get(pid_key, 0.0)
                hud["wallet_pid"] = pid_key
                hud["wallet_all"] = wallet_all
                hud["wallet_total"] = sum(wallet_all.values())
            else:
                hud["wallet_balance"] = 0.0
                hud["wallet_all"] = {}
        else:
            try:
                from game.core.systems.wallet import get_balance
                pid_key = str(hud.get("player_id", "1"))
                try:
                    hud["wallet_balance"] = float(get_balance(int(pid_key)))
                except Exception:
                    hud["wallet_balance"] = float(get_balance(1))
                hud["wallet_pid"] = pid_key
            except Exception:
                hud["wallet_balance"] = 0.0
                hud["wallet_pid"] = "1"
            hud["wallet_all"] = {hud["wallet_pid"]: hud["wallet_balance"]}

        owned = systems.get("ownership") or {}
        owned_count = 0
        owned_value = 0
        owned_by_player: Dict[str, int] = {}
        if isinstance(owned, dict) and "vehicles" in owned and isinstance(owned["vehicles"], dict):
            for pid, lst in owned["vehicles"].items():
                if isinstance(lst, list):
                    owned_by_player[str(pid)] = len(lst)
                    owned_count += len(lst)
                    for ov in lst:
                        try:
                            owned_value += int(float(ov.get("price_paid", 0))) if isinstance(ov, dict) else 0
                        except Exception:
                            pass
        hud["owned_count"] = owned_count
        hud["owned_value"] = owned_value
        hud["owned_by_player"] = owned_by_player

        # --- Real Estate HUD ---------------------------------------------------
        re_raw = systems.get("realestate") or {}
        re_owned = re_raw.get("owned") if isinstance(re_raw, dict) else None
        re_count = 0
        re_owned_count = 0
        re_rented_count = 0
        re_value = 0
        re_fees = 0
        re_garage_cap = 0
        re_garage_used = 0
        re_by_player: Dict[str, int] = {}
        re_details: Dict[str, Any] = {}
        if isinstance(re_owned, dict):
            for pid, lst in re_owned.items():
                if not isinstance(lst, list):
                    continue
                re_by_player[str(pid)] = len(lst)
                re_count += len(lst)
                for op in lst:
                    if not isinstance(op, dict):
                        continue
                    tenure = str(op.get("tenure", "owned"))
                    if tenure == "rented":
                        re_rented_count += 1
                    else:
                        re_owned_count += 1
                    try:
                        re_value += int(float(op.get("price_paid", 0) or 0))
                    except Exception:
                        pass
                    try:
                        re_fees += int(float(op.get("fee_paid", 0) or 0))
                    except Exception:
                        pass
                    # garage capacity from stats
                    stats = op.get("stats") if isinstance(op.get("stats"), dict) else {}
                    try:
                        parking = int(stats.get("parking", 0) or 0)
                    except Exception:
                        parking = 0
                    try:
                        garage = int(stats.get("garage_spaces", 0) or 0)
                    except Exception:
                        garage = 0
                    cap = max(0, parking + garage)
                    re_garage_cap += cap
                    stored = op.get("stored_vehicles") if isinstance(op.get("stored_vehicles"), list) else []
                    re_garage_used += len(stored)
        # fallback: if realestate not in save yet, try live provider directly
        if re_count == 0:
            try:
                from game.core.systems.realestate import get_owned_properties as _re_get
                pid_for_re = int(hud.get("wallet_pid", "1"))
                # gather for all pids? just pid_for_re for quick hud, but also aggregate all via internal _owned
                try:
                    from game.core.systems import realestate as _re_mod
                    all_owned = getattr(_re_mod, "_owned", {})
                    for pid, lst in all_owned.items():
                        re_by_player[str(pid)] = len(lst)
                        re_count += len(lst)
                        for op in lst:
                            try:
                                tenure = getattr(op, "tenure", "owned")
                                if tenure == "rented":
                                    re_rented_count += 1
                                else:
                                    re_owned_count += 1
                                re_value += int(getattr(op, "price_paid", 0) or 0)
                                re_fees += int(getattr(op, "fee_paid", 0) or 0)
                                cap = getattr(op, "capacity", 0) or int(getattr(op, "capacity", 0) if hasattr(op, "capacity") else 0)
                                # property capacity property may be int
                                try:
                                    cap = int(op.capacity) if hasattr(op, "capacity") and not callable(getattr(op, "capacity", None)) else 0
                                except Exception:
                                    # fallback to stats
                                    try:
                                        parking = int(op.stats.get("parking", 0) or 0)
                                        garage = int(op.stats.get("garage_spaces", 0) or 0)
                                        cap = parking + garage
                                    except Exception:
                                        cap = 0
                                re_garage_cap += max(0, cap)
                                re_garage_used += len(getattr(op, "stored_vehicles", []) or [])
                            except Exception:
                                continue
                except Exception:
                    # single player fallback
                    live = _re_get(pid_for_re)
                    re_by_player[str(pid_for_re)] = len(live)
                    re_count = len(live)
                    for op in live:
                        tenure = op.get("tenure", "owned")
                        if tenure == "rented":
                            re_rented_count += 1
                        else:
                            re_owned_count += 1
                        re_value += int(op.get("price_paid", 0) or 0)
                        re_fees += int(op.get("fee_paid", 0) or 0)
                        stats = op.get("stats", {})
                        try:
                            re_garage_cap += int(stats.get("parking", 0) or 0) + int(stats.get("garage_spaces", 0) or 0)
                        except Exception:
                            pass
                        re_garage_used += len(op.get("stored_vehicles", []) or [])
            except Exception:
                pass
        hud["realestate_count"] = re_count
        hud["realestate_owned"] = re_owned_count
        hud["realestate_rented"] = re_rented_count
        hud["realestate_value"] = re_value
        hud["realestate_fees"] = re_fees
        hud["realestate_garage_cap"] = re_garage_cap
        hud["realestate_garage_used"] = re_garage_used
        hud["realestate_garage_free"] = max(0, re_garage_cap - re_garage_used)
        hud["realestate_by_player"] = re_by_player

        try:
            import game.core.systems.orchestrator as _orch
            hud["bank_member"] = getattr(_orch, "current_bank_member", None)
            hud["bank_names"] = list(getattr(_orch, "bank_names", []))
        except Exception:
            hud["bank_member"] = None
            hud["bank_names"] = []
        try:
            from game.core.systems.bank import get_cards as _get_cards, get_bank_names as _gbn, BANKS as _BANKS, get_memberships as _get_mems, get_all_banks_for_player as _get_all
            pid_for_cards = int(hud.get("wallet_pid", "1"))
            hud["bank_cards"] = _get_cards(pid_for_cards)
            hud["bank_configs"] = {k: dict(v) for k, v in _BANKS.items()} if _BANKS else {}
            if not hud["bank_names"]:
                hud["bank_names"] = _gbn()
            # new: memberships + banks UI data
            try:
                hud["bank_memberships"] = _get_mems(pid_for_cards)
            except Exception:
                hud["bank_memberships"] = []
            try:
                hud["banks_all"] = _get_all(pid_for_cards)
            except Exception:
                hud["banks_all"] = []
            hud["bank_total_fee"] = sum(int(m.get("subscription_fee", 0)) for m in hud.get("bank_memberships", []))
            hud["bank_member_count"] = len(hud.get("bank_memberships", []))
            # current_bank_member should reflect first membership if exists, else None
            if hud["bank_memberships"]:
                hud["bank_member"] = hud["bank_memberships"][0].get("id") or hud["bank_member"]
            elif not hud["bank_cards"]:
                hud["bank_member"] = None
        except Exception:
            hud["bank_cards"] = []
            hud["bank_configs"] = {}
            hud["bank_memberships"] = []
            hud["banks_all"] = []
            hud["bank_total_fee"] = 0
            hud["bank_member_count"] = 0

        # --- Gametime HUD (current time/date, timescale, sleep) ---------------
        try:
            from game.core.systems.gametime_manager import get_state as _gt_state
            gt = _gt_state()
            hud["gametime"] = gt
            hud["gametime_formatted"] = gt.get("formatted", "")
            hud["gametime_iso"] = gt.get("iso", "")
            hud["gametime_date"] = gt.get("date_str", "")
            hud["gametime_time"] = gt.get("time_str", "")
            hud["gametime_weekday"] = gt.get("weekday_name", "")
            hud["gametime_scale"] = gt.get("time_scale", 1)
            hud["gametime_scale_label"] = gt.get("time_scale_label", "1x")
            hud["gametime_allowed_scales"] = gt.get("allowed_scales", [1, 3, 5, 7, 15, 25])
            hud["gametime_paused"] = gt.get("paused", False)
        except Exception:
            hud["gametime"] = None
            hud["gametime_formatted"] = "—"
            hud["gametime_iso"] = ""
            hud["gametime_date"] = "—"
            hud["gametime_time"] = "—"
            hud["gametime_weekday"] = "—"
            hud["gametime_scale"] = 1
            hud["gametime_scale_label"] = "1x"
            hud["gametime_allowed_scales"] = [1, 3, 5, 7, 15, 25]
            hud["gametime_paused"] = False

        return hud

    # -- gametime (Game Time system) -------------------------------------
    def get_gametime(self):
        """Return current game time state (for HUD / homepage)."""
        try:
            from game.core.systems.gametime_manager import get_state as _gt_state
            return {"status": "success", **_gt_state()}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def set_timescale(self, scale):
        """Set timescale preset (1,3,5,7,15,25). Accepts number or '7x' string."""
        try:
            from game.core.systems.gametime_manager import set_time_scale, get_scale_label
            # normalize string like "7x"
            if isinstance(scale, str):
                s = scale.strip().lower().replace("x", "").strip()
                scale_f = float(s)
            else:
                scale_f = float(scale)
            st = set_time_scale(scale_f)
            return {"status": "success", "message": f"Timescale set to {st.get('time_scale_label','')}", **st}
        except ValueError as e:
            return {"status": "error", "message": str(e)}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def get_sleep_houses(self, player_id: int = 1):
        """
        List owned properties suitable for sleeping (houses/apartments/farms with beds).
        Returns houses the player can sleep in. Used by sleep picker.
        """
        try:
            pid = int(player_id)
        except Exception:
            pid = 1
        try:
            from game.core.systems.realestate import get_owned_properties, list_owned_properties
            # try live objects first for richer stats
            try:
                from game.core.systems.realestate import _owned as _re_owned
                owned_objs = _re_owned.get(pid, [])
                houses = []
                for op in owned_objs:
                    # filter: beds >0 and not vacant land
                    try:
                        beds = int(op.stats.get("beds", 0) or 0)
                    except Exception:
                        beds = 0
                    vac = op.stats.get("vacant", False)
                    is_vacant = vac is True or (isinstance(vac, str) and vac.lower() in ("true","1","yes"))
                    if beds > 0 and not is_vacant and op.type.lower() in ("house", "apartment", "farm", "houseboat", "cabin"):
                        houses.append(op.to_dict())
                    elif beds > 0 and not is_vacant:
                        # allow any property with beds (future types)
                        houses.append(op.to_dict())
                if houses:
                    return {"status": "success", "houses": houses, "count": len(houses), "player_id": pid}
            except Exception:
                pass
            # fallback to dict API
            props = get_owned_properties(pid)
            houses = []
            for p in props:
                stats = p.get("stats", {}) if isinstance(p.get("stats"), dict) else {}
                try:
                    beds = int(stats.get("beds", 0) or 0)
                except Exception:
                    beds = 0
                vac = stats.get("vacant", False)
                is_vacant = vac is True or (isinstance(vac, str) and str(vac).lower() in ("true","1","yes"))
                t = str(p.get("type","")).lower()
                if beds > 0 and not is_vacant and t in ("house","apartment","farm"):
                    houses.append(p)
                elif beds > 0 and not is_vacant:
                    houses.append(p)
            return {"status": "success", "houses": houses, "count": len(houses), "player_id": pid}
        except Exception as e:
            return {"status": "error", "message": str(e), "houses": [], "count": 0}

    def sleep(self, property_id: str = "", player_id: int = 1, wake_hour: int = 7, wake_minute: int = 0):
        """
        Sleep at a owned house — advances time to tomorrow at wake time.
        Requires player to own the house. Returns new gametime state.
        """
        try:
            pid = int(player_id)
        except Exception:
            pid = 1
        prop = (property_id or "").strip()
        if not prop:
            return {"status": "error", "message": "Pick a house to sleep in — property_id required. You must own a house to sleep."}
        # verify ownership and house eligibility
        houses_res = self.get_sleep_houses(pid)
        if houses_res.get("status") != "success":
            return {"status": "error", "message": houses_res.get("message","Failed to check houses")}
        houses = houses_res.get("houses", [])
        if not houses:
            return {"status": "error", "message": "You don't own any houses — buy a house (Real Estate) before you can sleep."}
        # find requested house
        low = prop.lower()
        matched = None
        for h in houses:
            hid = str(h.get("property_id","")).lower()
            if hid == low:
                matched = h
                break
        if matched is None:
            avail = ", ".join(h.get("property_id","") for h in houses[:5])
            return {"status": "error", "message": f"You don't own '{property_id}'. Owned sleepable houses: {avail or 'none'}.", "houses": houses}
        # house found — advance time via gametime sleep
        try:
            from game.core.systems.gametime_manager import sleep as _sleep
            try:
                wh = int(wake_hour)
            except Exception:
                wh = 7
            try:
                wm = int(wake_minute)
            except Exception:
                wm = 0
            if not (0 <= wh <= 23):
                wh = 7
            if not (0 <= wm <= 59):
                wm = 0
            state = _sleep(wh, wm)
            # optionally emit sleep narrative
            try:
                from game.core.output import success as _succ
                _succ(f"Player {pid} slept at {matched.get('name', prop)} until {wh:02d}:{wm:02d} -> {state.get('formatted','')}", source="gametime")
            except Exception:
                pass
            return {"status": "success", "message": f"Slept at {matched.get('name', prop)} — woke up {state.get('formatted','')} (+{state.get('slept_hours', '?')}h)", "house": matched, **state}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    # -- universal output bus (game/core/output.py) -----------------------------
    def get_output(self, since_id: int = 0, limit: int = 100, level: str | None = None, channel: str | None = None):
        """Poll output bus for dashboard chat. Wraps core.output.get_output()."""
        try:
            from game.core.output import get_output as _get
            return _get(since_id=int(since_id) if isinstance(since_id, int) else 0, limit=int(limit) if isinstance(limit, int) else 100, level=level, channel=channel)
        except Exception as e:
            return {"status": "error", "message": str(e), "messages": []}

    def poll_output(self, since_id: int = 0, limit: int = 100):
        """Alias for get_output — JS polls poll_output(since_id)."""
        return self.get_output(since_id=since_id, limit=limit)

    def push_output(self, message: str, level: str = "info", channel: str = "general", source: str = "dashboard_v2"):
        """Push a message into the output bus from JS/frontend."""
        try:
            from game.core.output import emit as _emit
            entry = _emit(str(message), level=level or "info", channel=channel or "general", source=source or "dashboard_v2")
            return {"status": "success", "entry": entry}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def clear_output(self):
        try:
            from game.core.output import clear as _clear
            return _clear()
        except Exception as e:
            return {"status": "error", "message": str(e)}

    # also expose print_to_user as a pywebview-callable for JS-initiated toasts
    def print_to_user(self, text: str, level: str = "info", channel: str = "general"):
        try:
            from game.core.output import print_to_user as _ptu
            entry = _ptu(str(text), level=level or "info", channel=channel or "general", source="dashboard_v2")
            return {"status": "success", "entry": entry}
        except Exception as e:
            return {"status": "error", "message": str(e)}

    def quit_dashboard(self):
        try:
            import webview
            if webview.windows:
                for w in list(webview.windows):
                    try:
                        w.destroy()
                    except Exception:
                        pass
        except Exception:
            pass
        return {"status": "success", "message": "dashboard_v2 quit"}


# -- entrypoint ------------------------------------------------------------

def _parse_args():
    p = argparse.ArgumentParser(description="MTT Dashboard V2 — Game System Debugger (XMB-themed)")
    p.add_argument("--debug", action="store_true", help="Enable pywebview debug")
    return p.parse_args()


def run(debug: bool | None = None):
    """Start the Dashboard V2 pywebview window (DevTools hidden unless --debug)."""
    try:
        import webview
    except ImportError:
        print(
            "Error: pywebview is not installed.\n"
            "Install with: pip install -e '.[xmb]'  or  pip install pywebview",
            file=sys.stderr,
        )
        sys.exit(1)

    # Debug opt-in (was previously True by default)
    if debug is None:
        import os

        debug = "--debug" in sys.argv or os.environ.get("MTT_DEBUG") == "1"
    else:
        debug = bool(debug)

    html_path = get_dashboard_v2_html_path()
    if not Path(html_path).exists():
        print(f"Dashboard V2 HTML not found at {html_path}", file=sys.stderr)
        sys.exit(1)

    api = DashboardV2API()

    try:
        from game.core.renderer.main_menu.xmb_settings import load_settings
        s = load_settings()
        fullscreen = bool(s.get("fullscreen", False))
    except Exception:
        fullscreen = False

    webview.create_window(
        title="Milk Toast Taco — Dashboard V2",
        url=Path(html_path).resolve().as_uri(),
        js_api=api,
        min_size=(1200, 800),
        fullscreen=fullscreen,
    )
    webview.start(debug=debug)


if __name__ == "__main__":
    args = _parse_args()
    run(debug=args.debug)
