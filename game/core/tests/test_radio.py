"""Tests for the MTT radio system (bands, range, streamed speech, dropout)."""

import unittest

import game.core.bus as bus
from game.core.command_registry import execute
from game.core.ecs import World
from game.core.systems import player_manager
from game.core.systems import radio


class RadioTestCase(unittest.TestCase):
    def setUp(self):
        radio._reset_for_tests()
        bus._reset_for_tests()
        self._seen = []
        bus.subscribe("radio.**", self._seen.append)
        self._players_snapshot = dict(player_manager._players)

    def tearDown(self):
        radio._reset_for_tests()
        bus._reset_for_tests()
        player_manager._players.clear()
        player_manager._players.update(self._players_snapshot)
        player_manager._sync_player_pos1()

    def events(self, topic):
        return [e for e in self._seen if e.topic == topic]


class TestBandsXml(RadioTestCase):
    def test_loads_cb_vhf_uhf(self):
        ids = {b["id"] for b in radio.list_bands()}
        self.assertEqual(ids, {"cb", "vhf", "uhf"})

    def test_cb_has_40_channels_and_ch19(self):
        channels = radio.list_channels("cb")
        self.assertEqual(len(channels), 40)
        ch19 = next(c for c in channels if c["number"] == 19)
        self.assertAlmostEqual(ch19["mhz"], 27.185, places=3)
        self.assertEqual(ch19["tag"], "highway")

    def test_uhf_plan_expands_80_channels(self):
        channels = radio.list_channels("uhf")
        self.assertEqual(len(channels), 80)
        self.assertAlmostEqual(channels[0]["mhz"], 476.425, places=3)
        ch5 = next(c for c in channels if c["number"] == 5)
        self.assertEqual(ch5["tag"], "emergency")


class TestDevices(RadioTestCase):
    def test_create_and_tune(self):
        created = radio.create_radio("ht", band="cb", channel=19, pos=[0, 0, 0])
        self.assertEqual(created["status"], "success")
        self.assertAlmostEqual(created["radio"]["freq_mhz"], 27.185, places=3)
        tuned = radio.tune_radio("ht", band="vhf", channel=16)
        self.assertEqual(tuned["status"], "success")
        self.assertEqual(tuned["radio"]["band_id"], "vhf")
        self.assertAlmostEqual(tuned["radio"]["freq_mhz"], 156.8, places=2)

    def test_unknown_band_is_error_not_raise(self):
        result = radio.create_radio(band="microwave")
        self.assertEqual(result["status"], "error")

    def test_watts_clamped_to_band_max(self):
        radio.create_radio("ht", band="cb", watts=999)
        self.assertEqual(radio.get_radio("ht")["watts"], radio.get_band("cb").max_watts)


class TestRange(RadioTestCase):
    def _pair(self, watts, pos_b, band="cb"):
        radio.create_radio("tx", band=band, channel=1, pos=[0, 0, 0], watts=watts)
        radio.create_radio("rx", band=band, channel=1, pos=pos_b, watts=watts)
        return radio.range_between("tx", "rx")

    def test_nearby_is_in_range(self):
        info = self._pair(4, [5, 0, 0])
        self.assertTrue(info["in_range"])
        self.assertGreater(info["quality"], 0.5)

    def test_far_away_is_out_of_range(self):
        info = self._pair(4, [10_000, 0, 0])
        self.assertFalse(info["in_range"])
        self.assertEqual(info["quality"], 0.0)

    def test_more_watts_reach_further(self):
        low = self._pair(1, [70, 0, 0])
        radio.reset()
        high = self._pair(12, [70, 0, 0])
        self.assertGreater(high["range"], low["range"])
        self.assertGreaterEqual(high["quality"], low["quality"])

    def test_wrong_channel_has_no_signal(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0])
        radio.create_radio("rx", band="cb", channel=19, pos=[1, 0, 0])
        info = radio.range_between("tx", "rx")
        self.assertFalse(info["tuned"])
        self.assertEqual(info["quality"], 0.0)


class TestSpeechStream(RadioTestCase):
    def _setup_close(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0], watts=4)
        radio.create_radio("rx", band="cb", channel=1, pos=[2, 0, 0], watts=4)

    def test_first_word_is_immediate_rest_needs_tick(self):
        self._setup_close()
        radio.talk("tx", "alpha bravo charlie")
        heard = radio.listen("rx")
        self.assertEqual(heard["text"], "alpha")
        self.assertFalse(heard["dropped"])
        # Not enough time for word 2 at 2.5 wps (0.4s per word).
        radio.tick(0.2)
        heard = radio.listen("rx")
        self.assertEqual(heard["text"], "")
        radio.tick(0.3)
        heard = radio.listen("rx")
        self.assertEqual(heard["text"], "bravo")

    def test_full_message_stays_in_inbox_until_listen(self):
        self._setup_close()
        radio.talk("tx", "one two three four")
        radio.tick(10.0)
        heard = radio.listen("rx")
        self.assertEqual(heard["text"], "one two three four")
        self.assertFalse(heard["dropped"])
        self.assertEqual(self.events("radio.tx_start")[0].payload["word_count"], 4)
        self.assertTrue(self.events("radio.tx_end")[0].payload["complete"])

    def test_mismatch_band_hears_nothing(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0])
        radio.create_radio("rx", band="uhf", channel=1, pos=[0, 0, 0])
        radio.talk("tx", "hello there")
        radio.tick(5.0)
        heard = radio.listen("rx")
        self.assertEqual(heard["text"], "")
        self.assertFalse(heard["dropped"])


class TestDropout(RadioTestCase):
    def test_move_out_of_range_cuts_remaining_words(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0], watts=4)
        radio.create_radio("rx", band="cb", channel=1, pos=[1, 0, 0], watts=4)
        radio.talk("tx", "keep talking until we lose you completely")
        first = radio.listen("rx")
        self.assertEqual(first["text"], "keep")
        radio.set_pos("rx", [50_000, 0, 0])
        radio.tick(10.0)
        rest = radio.listen("rx")
        self.assertTrue(rest["dropped"])
        self.assertEqual(rest["text"], "")  # no further words
        self.assertEqual(len(self.events("radio.dropout")), 1)
        self.assertEqual(self.events("radio.dropout")[0].payload["heard"], "keep")

    def test_power_off_cuts_listeners(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0])
        radio.create_radio("rx", band="cb", channel=1, pos=[1, 0, 0])
        radio.talk("tx", "this will die")
        radio.set_power("tx", False)
        heard = radio.listen("rx")
        self.assertTrue(heard["dropped"])
        words = [e["word"] for e in heard["events"] if e.get("event") == "word"]
        self.assertEqual(words, ["this"])

    def test_unkey_mid_sentence(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0])
        radio.create_radio("rx", band="cb", channel=1, pos=[1, 0, 0])
        radio.talk("tx", "alpha bravo charlie")
        radio.stop_talk("tx")
        heard = radio.listen("rx")
        self.assertTrue(heard["dropped"])
        self.assertEqual(heard["text"], "alpha")


class TestFollowPlayer(RadioTestCase):
    def test_follow_uses_player_manager_pos(self):
        pid = 901
        if pid not in player_manager._players:
            player_manager.add_player(pid, (0, 0, 0))
        try:
            radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0], watts=4)
            radio.create_radio("rx", band="cb", channel=1, follow_player_id=pid, watts=4)
            player_manager.update_player_pos(pid, (3, 0, 0))
            info = radio.range_between("tx", "rx")
            self.assertAlmostEqual(info["distance"], 3.0, places=3)
        finally:
            try:
                player_manager.remove_player(pid)
            except Exception:
                pass


class TestCommands(RadioTestCase):
    def test_execute_create_talk_listen(self):
        c = execute("radio.create", radio_id="a", band="cb", channel=1, pos=[0, 0, 0])
        self.assertEqual(c["status"], "success")
        execute("radio.create", radio_id="b", band="cb", channel=1, pos=[1, 0, 0])
        talk = execute("radio.talk", radio_id="a", text="copy that")
        self.assertEqual(talk["status"], "success")
        execute("radio.tick", dt=5.0)
        heard = execute("radio.listen", radio_id="b")
        self.assertEqual(heard["status"], "success")
        self.assertEqual(heard["text"], "copy that")


class TestSaveLoad(RadioTestCase):
    def test_roundtrip_devices(self):
        radio.create_radio("base", band="uhf", channel=11, pos=[8, 1, 2], watts=25)
        radio.set_environment(weather_penalty=0.2, noise=0.1)
        blob = radio._save_radio()
        radio.reset()
        self.assertIsNone(radio.get_radio("base"))
        radio._load_radio(blob)
        restored = radio.get_radio("base")
        self.assertEqual(restored["band_id"], "uhf")
        self.assertEqual(restored["channel"], 11)
        self.assertEqual(restored["pos"], [8.0, 1.0, 2.0])
        self.assertAlmostEqual(radio.get_environment()["weather_penalty"], 0.2)

    def test_corrupt_row_skipped(self):
        radio._load_radio({"radios": [None, {"radio_id": ""}, {"radio_id": "ok", "band_id": "cb", "pos": [0, 0, 0]}]})
        self.assertIsNotNone(radio.get_radio("ok"))


class TestEcsTick(RadioTestCase):
    def test_world_update_advances_speech(self):
        radio.create_radio("tx", band="cb", channel=1, pos=[0, 0, 0])
        radio.create_radio("rx", band="cb", channel=1, pos=[1, 0, 0])
        radio.talk("tx", "alpha bravo")
        world = World()
        world.add_system(radio.RadioTickSystem())
        world.update(1.0)
        heard = radio.listen("rx")
        self.assertIn("bravo", heard["text"])


class TestEmptyAndBusy(RadioTestCase):
    def test_empty_message(self):
        radio.create_radio("tx", band="cb")
        self.assertEqual(radio.talk("tx", "   ")["status"], "error")

    def test_cannot_double_ptt(self):
        radio.create_radio("tx", band="cb")
        radio.talk("tx", "still going")
        second = radio.talk("tx", "overlap")
        self.assertEqual(second["status"], "error")


if __name__ == "__main__":
    unittest.main()
