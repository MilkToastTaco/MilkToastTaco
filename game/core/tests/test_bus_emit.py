"""Tests that wallet/state + player_manager shout onto the bus (exactly once)."""

import copy
import unittest

import game.core.bus as bus
from game.core.systems import player_manager
from game.core.systems import state as state_mod
from game.core.systems import wallet

# Player ids reserved for these tests (never touch player 1).
PID_A = 777
PID_B = 778


class EmitTestCase(unittest.TestCase):
    """Base: clean bus + snapshot global money/player state, restore after."""

    def setUp(self):
        bus._reset_for_tests()
        self._seen = []
        bus.subscribe("**", self._seen.append)
        self._state_snapshot = copy.deepcopy(state_mod.players)
        self._players_snapshot = dict(player_manager._players)

    def tearDown(self):
        # Restore money + players, drop test inventories, reset bus.
        state_mod.players.clear()
        state_mod.players.update(copy.deepcopy(self._state_snapshot))
        player_manager._players.clear()
        player_manager._players.update(self._players_snapshot)
        player_manager._sync_player_pos1()
        try:
            from game.core.systems.inventory_manager import remove_inventory, ensure_inventory
            for pid in (PID_A, PID_B):
                try:
                    remove_inventory(pid)
                except Exception:
                    pass
            ensure_inventory(1)
        except Exception:
            pass
        bus._reset_for_tests()

    def events(self, topic):
        """Collected events for one exact topic."""
        return [e for e in self._seen if e.topic == topic]


class TestPlayerManagerEmits(EmitTestCase):
    def test_add_player_emits_once(self):
        player_manager.add_player(PID_A, (1, 2, 3))
        try:
            got = self.events("player.add")
            self.assertEqual(len(got), 1)
            self.assertEqual(got[0].payload["player_id"], PID_A)
            self.assertEqual(got[0].payload["pos"], [1, 2, 3])
            self.assertEqual(got[0].source, "player_manager")
        finally:
            player_manager.remove_player(PID_A)
        # Cleanup remove also emits — check it fired too.
        self.assertEqual(len(self.events("player.remove")), 1)

    def test_move_emits_with_new_pos(self):
        player_manager.add_player(PID_A, (0, 0, 0))
        try:
            self._seen.clear()
            player_manager.update_player_pos(PID_A, (9, 8, 7))
            got = self.events("player.move")
            self.assertEqual(len(got), 1)
            self.assertEqual(got[0].payload, {"player_id": PID_A, "pos": [9, 8, 7]})
        finally:
            player_manager.remove_player(PID_A)

    def test_failed_move_emits_nothing(self):
        with self.assertRaises(ValueError):
            player_manager.update_player_pos(12345, (0, 0, 0))
        self.assertEqual(self.events("player.move"), [])

    def test_load_stays_quiet(self):
        player_manager._load_players({str(PID_B): [4, 5, 6]})
        self.assertEqual(self.events("player.add"), [])
        self.assertIn(PID_B, player_manager._players)


class TestWalletEmits(EmitTestCase):
    def test_add_funds_emits_once(self):
        wallet.set_balance(PID_A, 100.0)
        self._seen.clear()
        new_bal = wallet.add_funds(PID_A, 50.0)
        self.assertAlmostEqual(new_bal, 150.0)
        got = self.events("economy.balance_changed")
        self.assertEqual(len(got), 1)
        self.assertEqual(got[0].payload, {"player_id": PID_A, "balance": 150.0})

    def test_set_balance_emits_once_no_double(self):
        # set_balance delegates to update_player_money — must still be one event.
        self._seen.clear()
        wallet.set_balance(PID_A, 42.0)
        got = self.events("economy.balance_changed")
        self.assertEqual(len(got), 1)
        self.assertEqual(got[0].payload["balance"], 42.0)

    def test_deduct_success_emits(self):
        wallet.set_balance(PID_A, 100.0)
        self._seen.clear()
        self.assertTrue(wallet.deduct_funds(PID_A, 30.0))
        got = self.events("economy.balance_changed")
        self.assertEqual(len(got), 1)
        self.assertAlmostEqual(got[0].payload["balance"], 70.0)

    def test_deduct_insufficient_stays_quiet(self):
        wallet.set_balance(PID_A, 10.0)
        self._seen.clear()
        self.assertFalse(wallet.deduct_funds(PID_A, 999.0))
        self.assertEqual(self.events("economy.balance_changed"), [])

    def test_direct_state_path_also_emits(self):
        self._seen.clear()
        state_mod.update_player_money(PID_B, 5.0)
        got = self.events("economy.balance_changed")
        self.assertEqual(len(got), 1)
        self.assertEqual(got[0].payload["player_id"], PID_B)

    def test_load_restore_stays_quiet(self):
        state_mod._load_state({str(PID_B): {"money": 1.0, "wanted_level": 0}})
        state_mod._load_money_slice({str(PID_B): 2.0})
        self.assertEqual(self.events("economy.balance_changed"), [])

    def test_bad_listener_cannot_break_money(self):
        def _bad(event):
            raise RuntimeError("boom")

        bus.subscribe("economy.**", _bad)
        wallet.set_balance(PID_A, 10.0)
        self._seen.clear()
        new_bal = wallet.add_funds(PID_A, 5.0)  # must not raise
        self.assertAlmostEqual(new_bal, 15.0)
        self.assertEqual(len(self.events("economy.balance_changed")), 1)

    def test_economy_commands_emit(self):
        from game.core.command_registry import execute

        res = execute("economy.set_balance", player_id=PID_A, amount=200.0)
        self.assertEqual(res["status"], "success")
        got = self.events("economy.balance_changed")
        self.assertEqual(len(got), 1)
        self.assertEqual(got[0].payload["balance"], 200.0)


if __name__ == "__main__":
    unittest.main()
