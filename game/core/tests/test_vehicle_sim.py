"""Tests for the MTT vehicle sim v1 (lifecycle, tick, fuel, damage, save)."""

import unittest

import game.core.bus as bus
from game.core.command_registry import execute
from game.core.systems.vehicles import vehicle_system as vs


class VehicleSimCase(unittest.TestCase):
    def setUp(self):
        vs._reset_for_tests()
        bus._reset_for_tests()
        self._seen = []
        bus.subscribe("vehicle.**", self._seen.append)

    def tearDown(self):
        vs._reset_for_tests()
        bus._reset_for_tests()

    def events(self, topic):
        return [e for e in self._seen if e.topic == topic]

    def spawn_started(self, def_id="sim_sedan"):
        res = vs.spawn(def_id)
        self.assertEqual(res["status"], "success")
        iid = res["vehicle"]["instance_id"]
        self.assertEqual(vs.start_engine(iid)["status"], "success")
        vs.set_input(iid, throttle=1.0)
        return iid


class TestDefs(VehicleSimCase):
    def test_loads_starter_defs(self):
        defs = vs.list_defs()
        self.assertTrue(
            {"sim_sedan", "sim_pickup", "sim_tractor", "sim_hauler",
             "2012_volvo_fh", "2020_volvo_fh"} <= {d["id"] for d in defs})

    def test_unknown_def_is_error_not_raise(self):
        res = vs.spawn("nope_not_a_vehicle")
        self.assertEqual(res["status"], "error")


class TestYears(VehicleSimCase):
    """Model years: one family folder, several year-stamped models."""

    def test_defs_carry_years(self):
        by_id = {d["id"]: d for d in vs.list_defs()}
        self.assertEqual(by_id["sim_sedan"]["year"], 1998)
        self.assertEqual(by_id["2012_volvo_fh"]["year"], 2012)
        self.assertEqual(by_id["2020_volvo_fh"]["year"], 2020)

    def test_family_groups_model_years(self):
        fams = {f["family"]: f for f in vs.list_families()}
        self.assertEqual(fams["volvo_fh"]["models"],
                         ["2012_volvo_fh", "2020_volvo_fh"])
        self.assertEqual(fams["volvo_fh"]["years"], [2012, 2020])

    def test_list_defs_family_filter(self):
        only = vs.list_defs(family="volvo_fh")
        self.assertEqual([d["id"] for d in only],
                         ["2012_volvo_fh", "2020_volvo_fh"])

    def test_spawn_snapshots_year_and_family(self):
        v = vs.spawn("2020_volvo_fh")["vehicle"]
        self.assertEqual(v["year"], 2020)
        self.assertEqual(v["family"], "volvo_fh")

    def test_invalid_year_loads_as_none(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            tmpdir = Path(tmp)
            fam = tmpdir / "weird"
            fam.mkdir()
            (fam / "weird.xml").write_text(
                "<vehicle id=\"weird\" year=\"not-a-year\" />", encoding="utf-8")
            (fam / "future.xml").write_text(
                "<vehicle id=\"future\" year=\"9999\" />", encoding="utf-8")
            try:
                defs = vs.load_vehicle_defs(str(tmpdir), force=True)
                self.assertIsNone(defs["weird"]["year"])
                self.assertIsNone(defs["future"]["year"])
            finally:
                vs._reset_for_tests()

    def test_old_save_without_year_still_loads(self):
        from game.core.systems.vehicles.vehicle import Vehicle
        v = Vehicle.from_dict({"instance_id": "veh_old", "def_id": "sim_sedan"})
        self.assertIsNone(v.year)
        self.assertEqual(v.family, "")
        # ...and the live view backfills from the def.
        vs._vehicles["veh_old"] = v
        try:
            self.assertEqual(vs.get_vehicle("veh_old")["year"], 1998)
        finally:
            del vs._vehicles["veh_old"]


class TestSpawn(VehicleSimCase):
    def test_spawn_full_tank_engine_off_undamaged(self):
        res = vs.spawn("sim_sedan", pos=[1, 2, 3])
        self.assertEqual(res["status"], "success")
        v = res["vehicle"]
        self.assertEqual(v["pos"], [1.0, 2.0, 3.0])
        self.assertFalse(v["engine_on"] if "engine_on" in v else False)
        self.assertEqual(v["condition"], 100.0)
        self.assertEqual(v["fuel_pct"], 100.0)
        self.assertEqual(len(self.events("vehicle.spawned")), 1)

    def test_despawn_and_unknown(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        self.assertEqual(vs.despawn(iid)["status"], "success")
        self.assertIsNone(vs.get_vehicle(iid))
        self.assertEqual(vs.despawn("veh_missing")["status"], "error")


class TestInputs(VehicleSimCase):
    def test_inputs_clamped(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        res = vs.set_input(iid, throttle=99, brake=-5, steering=50)
        self.assertEqual(res["status"], "success")
        v = res["vehicle"]
        self.assertEqual(v["throttle"], 1.0)
        self.assertEqual(v["brake"], 0.0)
        self.assertEqual(v["steering"], 1.0)

    def test_start_fails_when_empty(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs._vehicles[iid].fuel_l = 0.0
        res = vs.start_engine(iid)
        self.assertEqual(res["status"], "error")


class TestTick(VehicleSimCase):
    def test_tick_moves_burns_fuel_odometer(self):
        iid = self.spawn_started()
        before = vs.get_vehicle(iid)
        res = vs.tick(10.0)
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["moved"], 1)
        after = vs.get_vehicle(iid)
        self.assertGreater(after["pos"][0], before["pos"][0])
        self.assertGreater(after["odometer_km"], 0.0)
        self.assertLess(after["fuel_l"], before["fuel_l"])

    def test_engine_off_means_no_move_no_burn(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs.set_input(iid, throttle=1.0)  # throttle but no crank
        before = vs.get_vehicle(iid)
        vs.tick(5.0)
        after = vs.get_vehicle(iid)
        self.assertEqual(after["pos"], before["pos"])
        self.assertEqual(after["fuel_l"], before["fuel_l"])

    def test_fuel_empty_cuts_engine_and_shouts(self):
        iid = self.spawn_started()
        vs._vehicles[iid].fuel_l = 0.001
        vs.tick(60.0)
        v = vs.get_vehicle(iid)
        self.assertFalse(v["engine_on"])
        self.assertEqual(len(self.events("vehicle.fuel_empty")), 1)

    def test_brake_stops(self):
        iid = self.spawn_started()
        vs.tick(5.0)
        self.assertGreater(vs.get_vehicle(iid)["speed_ms"], 0.0)
        vs.set_input(iid, throttle=0.0, brake=1.0)
        vs.tick(10.0)
        self.assertAlmostEqual(vs.get_vehicle(iid)["speed_ms"], 0.0, places=1)


class TestDamage(VehicleSimCase):
    def test_engine_hit_hurts_more_than_body(self):
        a = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        b = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs.damage_vehicle(a, part="engine", amount=50.0)
        vs.damage_vehicle(b, part="body", amount=50.0)
        cond_a = vs.get_vehicle(a)["condition"]
        cond_b = vs.get_vehicle(b)["condition"]
        self.assertLess(cond_a, cond_b)  # engine weight 35 vs body 10

    def test_wreck_kills_engine_and_blocks_restart(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs.start_engine(iid)
        vs.damage_vehicle(iid, part="engine", amount=100.0)
        vs.damage_vehicle(iid, part="transmission", amount=100.0)
        vs.damage_vehicle(iid, part="fuel", amount=100.0)
        vs.damage_vehicle(iid, part="wheels", amount=100.0)
        vs.damage_vehicle(iid, part="body", amount=100.0)
        vs.damage_vehicle(iid, part="electrical", amount=100.0)
        vs.damage_vehicle(iid, part="suspension", amount=100.0)
        v = vs.get_vehicle(iid)
        self.assertTrue(v["destroyed"])
        self.assertFalse(v["engine_on"])
        self.assertEqual(vs.start_engine(iid)["status"], "error")
        self.assertEqual(len(self.events("vehicle.destroyed")), 1)

    def test_repair_all_restores_condition(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs.damage_vehicle(iid, part="engine", amount=40.0)
        self.assertLess(vs.get_vehicle(iid)["condition"], 100.0)
        res = vs.repair_vehicle(iid)
        self.assertEqual(res["status"], "success")
        self.assertEqual(vs.get_vehicle(iid)["condition"], 100.0)


class TestRefuel(VehicleSimCase):
    def test_refuel_fills_and_clamps(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        vs._vehicles[iid].fuel_l = 5.0
        res = vs.refuel_vehicle(iid)
        self.assertEqual(res["status"], "success")
        cap = vs.get_vehicle(iid)["fuel_capacity_l"]
        self.assertAlmostEqual(vs.get_vehicle(iid)["fuel_l"], cap)
        # Overfill clamps, never exceeds capacity.
        vs.refuel_vehicle(iid, amount_l=9999)
        self.assertAlmostEqual(vs.get_vehicle(iid)["fuel_l"], cap)


class TestSaveLoad(VehicleSimCase):
    def test_roundtrip_keeps_state(self):
        iid = self.spawn_started()
        vs.tick(3.0)
        snap = vs._save_vehicle_sim()
        vs.reset()
        self.assertEqual(vs.list_vehicles(), [])
        vs._load_vehicle_sim(snap)
        self.assertIsNotNone(vs.get_vehicle(iid))

    def test_corrupt_row_skipped_rest_load(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        snap = vs._save_vehicle_sim()
        snap["vehicles"].append("not-a-vehicle")
        snap["vehicles"].append({"instance_id": "", "def_id": "sim_sedan"})
        vs.reset()
        vs._load_vehicle_sim(snap)  # must not raise
        self.assertIsNotNone(vs.get_vehicle(iid))

    def test_bad_state_shapes_do_not_raise(self):
        vs._load_vehicle_sim("nope")
        vs._load_vehicle_sim({"vehicles": "not-a-list"})
        self.assertEqual(vs.list_vehicles(), [])


class TestCommands(VehicleSimCase):
    def test_commands_end_to_end(self):
        defs = execute("vehicle.list_defs")
        self.assertIn("defs", defs)
        spawned = execute("vehicle.spawn", def_id="sim_pickup")
        self.assertEqual(spawned["status"], "success")
        iid = spawned["vehicle"]["instance_id"]
        self.assertEqual(execute("vehicle.start", instance_id=iid)["status"], "success")
        self.assertEqual(
            execute("vehicle.input", instance_id=iid, throttle=1.0)["status"], "success")
        self.assertEqual(execute("vehicle.tick", dt=2.0)["status"], "success")
        self.assertEqual(
            execute("vehicle.damage", instance_id=iid, part="body", amount=5.0)["status"],
            "success")
        self.assertEqual(execute("vehicle.repair", instance_id=iid)["status"], "success")
        self.assertEqual(
            execute("vehicle.refuel", instance_id=iid)["status"], "success")
        self.assertEqual(execute("vehicle.stop", instance_id=iid)["status"], "success")
        listed = execute("vehicle.list")
        self.assertEqual(listed["count"], 1)
        self.assertEqual(
            execute("vehicle.despawn", instance_id=iid)["status"], "success")


class TestDirectoryLayout(VehicleSimCase):
    """data/vehicles/ layout: definitions.xml + one folder per vehicle."""

    def test_layout_files_exist_on_disk(self):
        from pathlib import Path
        root = Path(vs._DEFAULT_DIR)
        self.assertTrue((root / "definitions.xml").exists())
        for vid in ("sim_sedan", "sim_pickup", "sim_tractor", "sim_hauler"):
            self.assertTrue((root / vid / f"{vid}.xml").exists(), vid)

    def test_reload_from_dir_keeps_defs(self):
        defs = vs.load_vehicle_defs(str(vs._DEFAULT_DIR), force=True)
        self.assertTrue(len(defs) >= 6)
        self.assertIn("sim_sedan", defs)
        self.assertIn("2020_volvo_fh", defs)

    def test_single_vehicle_file_loads_just_it(self):
        from pathlib import Path
        one = Path(vs._DEFAULT_DIR) / "sim_sedan" / "sim_sedan.xml"
        try:
            defs = vs.load_vehicle_defs(str(one), force=True)
            self.assertEqual(list(defs.keys()), ["sim_sedan"])
        finally:
            vs._reset_for_tests()

    def test_corrupt_file_skipped_good_one_loads(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            tmpdir = Path(tmp)
            (tmpdir / "definitions.xml").write_text(
                "<vehicle_definitions><defaults tick_wear_per_km=\"0.05\" />"
                "<fuel_types><fuel id=\"petrol\" label=\"Petrol\" /></fuel_types>"
                "</vehicle_definitions>", encoding="utf-8")
            good = tmpdir / "good_car"
            good.mkdir()
            (good / "good_car.xml").write_text(
                "<vehicle id=\"good_car\" name=\"Good\" category=\"cars\">"
                "<fuel capacity_l=\"50\" type=\"petrol\" /></vehicle>", encoding="utf-8")
            bad = tmpdir / "bad_car"
            bad.mkdir()
            (bad / "bad_car.xml").write_text("this is <not xml", encoding="utf-8")
            try:
                defs = vs.load_vehicle_defs(str(tmpdir), force=True)
                self.assertIn("good_car", defs)
                self.assertNotIn("bad_car", defs)
            finally:
                vs._reset_for_tests()

    def test_spawn_tracks_source_file(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        # Source file is recorded on the def for debuggability.
        self.assertTrue(vs.get_def("sim_sedan")["source"].endswith(".xml"))


if __name__ == "__main__":
    unittest.main()
