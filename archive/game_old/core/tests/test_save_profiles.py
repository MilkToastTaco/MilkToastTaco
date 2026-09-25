"""Tests for the profile+mode save system (save_registry modes, save_manager profiles).

Uses a temp dir as the save directory plus dummy providers so the real
global registry is untouched (snapshot/restore in setUp/tearDown).
"""

import os
import shutil
import tempfile
import unittest
import xml.etree.ElementTree as ET

from game.core.systems import save_manager
from game.core.systems import save_registry
from game.core import bus


class _RegistryGuard:
    """Snapshot/restore the global save provider registry."""

    def __enter__(self):
        self._providers = dict(save_registry._PROVIDERS)
        self._modes = {k: list(v) for k, v in save_registry._PROVIDER_MODES.items()}
        save_registry.unregister_all()
        return self

    def __exit__(self, *exc):
        save_registry._PROVIDERS.clear()
        save_registry._PROVIDERS.update(self._providers)
        save_registry._PROVIDER_MODES.clear()
        save_registry._PROVIDER_MODES.update(self._modes)
        return False


class TestRegistryModes(unittest.TestCase):
    def setUp(self):
        self._guard = _RegistryGuard()
        self._guard.__enter__()

    def tearDown(self):
        self._guard.__exit__(None, None, None)

    def test_default_provider_is_all_modes(self):
        save_registry.register_save_provider("x", lambda: 1, lambda s: None)
        self.assertEqual(save_registry.get_provider_modes("x"), ["all"])
        for m in ("career", "multiplayer", "military"):
            self.assertIn("x", save_registry.get_providers(m))

    def test_mode_filtering(self):
        save_registry.register_save_provider("c", lambda: 1, lambda s: None, modes=["career"])
        save_registry.register_save_provider("m", lambda: 1, lambda s: None, modes=["military"])
        self.assertIn("c", save_registry.get_providers("career"))
        self.assertNotIn("m", save_registry.get_providers("career"))
        self.assertIn("m", save_registry.get_providers("military"))
        self.assertNotIn("c", save_registry.get_providers("military"))
        # Legacy unfiltered call still returns everything.
        self.assertEqual(set(save_registry.get_providers()), {"c", "m"})

    def test_invalid_mode_rejected(self):
        with self.assertRaises(ValueError):
            save_registry.register_save_provider("z", lambda: 1, lambda s: None, modes=["story"])
        with self.assertRaises(ValueError):
            save_registry.get_providers("story")
        with self.assertRaises(ValueError):
            save_registry.register_mode_provider("story", {})

    def test_register_mode_provider_bulk(self):
        save_registry.register_mode_provider("career", {
            "a": (lambda: 1, lambda s: None),
            "b": (lambda: 2, lambda s: None),
        })
        self.assertEqual(save_registry.providers_for_mode("career"), ["a", "b"])
        self.assertEqual(save_registry.providers_for_mode("military"), [])
        self.assertEqual(save_registry.get_all_modes(), ["career", "multiplayer", "military"])


class TestProfilesAndModes(unittest.TestCase):
    def setUp(self):
        self.tmp_dir = tempfile.mkdtemp()
        self._guard = _RegistryGuard()
        self._guard.__enter__()
        bus._reset_for_tests()
        self.events = []
        bus.subscribe("save.**", lambda e: self.events.append((e.topic, dict(e.payload))))

        # Dummy providers: one per mode + one global.
        self.store = {"c": "career-v1", "m": "mil-v1", "g": "global-v1"}

        def _mk(key):
            return (lambda k=key: self.store[k],
                    lambda s, k=key: self.store.__setitem__(k, s))

        save_registry.register_save_provider("t_career", *_mk("c"), modes=["career"])
        save_registry.register_save_provider("t_mil", *_mk("m"), modes=["military"])
        save_registry.register_save_provider("t_all", *_mk("g"))

    def tearDown(self):
        bus._reset_for_tests()
        self._guard.__exit__(None, None, None)
        shutil.rmtree(self.tmp_dir, ignore_errors=True)

    def _topics(self):
        return [t for t, _ in self.events]

    # -- profiles --------------------------------------------------------

    def test_create_list_active_metadata_delete(self):
        d1 = save_manager.create_profile("Alpha", directory=self.tmp_dir)
        d2 = save_manager.create_profile("Beta", directory=self.tmp_dir)
        self.assertEqual(d1, "profile_1")
        self.assertEqual(d2, "profile_2")
        self.assertEqual(save_manager.list_profiles(directory=self.tmp_dir),
                         ["profile_1", "profile_2"])
        # First profile becomes active automatically.
        self.assertEqual(save_manager.get_active_profile(directory=self.tmp_dir), "profile_1")

        meta = save_manager.get_profile_metadata("profile_1", directory=self.tmp_dir)
        self.assertEqual(meta["name"], "Alpha")
        self.assertEqual(meta["id"], 1)
        self.assertIn("career", meta["modes"])
        self.assertFalse(meta["modes"]["career"]["exists"])

        self.assertTrue(save_manager.set_active_profile("profile_2", directory=self.tmp_dir))
        self.assertEqual(save_manager.get_active_profile(directory=self.tmp_dir), "profile_2")

        self.assertTrue(save_manager.delete_profile("profile_2", directory=self.tmp_dir))
        self.assertEqual(save_manager.list_profiles(directory=self.tmp_dir), ["profile_1"])
        # Active pointer falls back to the remaining profile.
        self.assertEqual(save_manager.get_active_profile(directory=self.tmp_dir), "profile_1")

    def test_create_profile_validation(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        with self.assertRaises(ValueError):
            save_manager.create_profile("alpha", directory=self.tmp_dir)  # dup (case-insensitive)
        with self.assertRaises(ValueError):
            save_manager.create_profile("   ", directory=self.tmp_dir)
        with self.assertRaises(ValueError):
            save_manager.create_profile("profile_3", directory=self.tmp_dir)  # ambiguous
        with self.assertRaises(ValueError):
            save_manager.get_profile_metadata("profile_9", directory=self.tmp_dir)
        with self.assertRaises(ValueError):
            save_manager.set_active_profile("profile_9", directory=self.tmp_dir)
        self.assertFalse(save_manager.delete_profile("profile_9", directory=self.tmp_dir))

    def test_profile_events_emitted(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        save_manager.create_profile("Beta", directory=self.tmp_dir)
        save_manager.set_active_profile("profile_2", directory=self.tmp_dir)
        save_manager.delete_profile("Beta", directory=self.tmp_dir)
        topics = self._topics()
        self.assertIn("save.profile_created", topics)
        self.assertIn("save.profile_switched", topics)
        self.assertIn("save.profile_deleted", topics)

    def test_launcher_file_compat(self):
        save_manager.create_profile("FunnyTom777 (Dev)", directory=self.tmp_dir)
        save_manager.set_active_profile("profile_1", directory=self.tmp_dir)
        prof_root = ET.parse(os.path.join(self.tmp_dir, "profile_1", "profile.xml")).getroot()
        self.assertEqual(prof_root.tag, "profile")
        self.assertEqual(prof_root.get("id"), "1")
        self.assertEqual(prof_root.get("name"), "FunnyTom777 (Dev)")
        active_root = ET.parse(os.path.join(self.tmp_dir, "active_profile.xml")).getroot()
        self.assertEqual(active_root.tag, "active_profile")
        self.assertEqual(active_root.get("id"), "1")

    # -- mode save/load ---------------------------------------------------

    def test_mode_save_filters_providers(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        path = save_manager.save_profile("career", profile="profile_1", directory=self.tmp_dir)
        self.assertTrue(path.endswith(os.path.join("profile_1", "career.xml")))
        root = ET.parse(path).getroot()
        self.assertEqual(root.get("profile"), "profile_1")
        self.assertEqual(root.get("mode"), "career")
        keys = {el.get("key") for el in root.find("systems").findall("system")}
        self.assertEqual(keys, {"t_career", "t_all"})

    def test_mode_roundtrip(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        save_manager.save_profile("career", profile=1, directory=self.tmp_dir)
        self.store.update({"c": "MUTATED", "g": "MUTATED", "m": "MUTATED-MIL"})
        self.assertTrue(save_manager.load_profile("career", profile="profile_1",
                                                  directory=self.tmp_dir))
        self.assertEqual(self.store["c"], "career-v1")
        self.assertEqual(self.store["g"], "global-v1")
        # Military-only provider untouched by a career load.
        self.assertEqual(self.store["m"], "MUTATED-MIL")
        self.assertIn("save.game_saved", self._topics())
        self.assertIn("save.game_loaded", self._topics())

    def test_save_game_delegation_styles(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        # Proposed API style: save_game(mode="career").
        p1 = save_manager.save_game(mode="career", directory=self.tmp_dir)
        self.assertIn("profile_1", p1)
        # Legacy style still writes a flat file.
        p2 = save_manager.save_game("slot1", directory=self.tmp_dir)
        self.assertEqual(os.path.dirname(p2), self.tmp_dir)
        self.assertTrue(save_manager.load_game("slot1", directory=self.tmp_dir))
        self.assertTrue(save_manager.load_game(mode="career", directory=self.tmp_dir))

    def test_invalid_mode_raises(self):
        with self.assertRaises(ValueError):
            save_manager.save_profile("story", directory=self.tmp_dir)
        with self.assertRaises(ValueError):
            save_manager.load_profile("story", directory=self.tmp_dir)

    def test_get_save_info_and_list_and_delete(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        info = save_manager.get_save_info("profile_1", "career", directory=self.tmp_dir)
        self.assertFalse(info["exists"])
        save_manager.save_profile("career", profile="profile_1", directory=self.tmp_dir)
        info = save_manager.get_save_info("profile_1", "career", directory=self.tmp_dir)
        self.assertTrue(info["exists"])
        self.assertEqual(info["mode"], "career")
        self.assertEqual(set(info["systems"]), {"t_career", "t_all"})
        self.assertGreater(info["size_bytes"], 0)
        self.assertIn("career", save_manager.list_saves(directory=self.tmp_dir,
                                                        profile="profile_1"))
        self.assertTrue(save_manager.delete_save(profile="profile_1", mode="career",
                                                 directory=self.tmp_dir))
        self.assertFalse(save_manager.get_save_info("profile_1", "career",
                                                    directory=self.tmp_dir)["exists"])

    def test_auto_save_slot(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        path = save_manager.auto_save(profile="profile_1", mode="career",
                                      slot="autosave_1", directory=self.tmp_dir)
        self.assertTrue(path.endswith("career_autosave_1.xml"))
        self.assertIn("save.auto_save", self._topics())
        self.assertIn("career_autosave_1",
                      save_manager.list_saves(directory=self.tmp_dir, profile="profile_1"))

    def test_migrate_legacy_save(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        save_manager.save_game_legacy("slot1", directory=self.tmp_dir)
        new_path = save_manager.migrate_legacy_save("slot1", profile="profile_1",
                                                    mode="career", directory=self.tmp_dir)
        self.assertIn("profile_1", new_path)
        self.store.update({"c": "MUTATED", "g": "MUTATED"})
        self.assertTrue(save_manager.load_profile("career", profile="profile_1",
                                                  directory=self.tmp_dir))
        self.assertEqual(self.store["c"], "career-v1")
        with self.assertRaises(FileNotFoundError):
            save_manager.migrate_legacy_save("nope", profile="profile_1",
                                             directory=self.tmp_dir)

    def test_load_missing_mode_graceful(self):
        save_manager.create_profile("Alpha", directory=self.tmp_dir)
        self.assertFalse(save_manager.load_profile("military", profile="profile_1",
                                                   directory=self.tmp_dir))


if __name__ == "__main__":
    unittest.main()
