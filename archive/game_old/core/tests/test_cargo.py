"""Tests for the MTT cargo system (types, volumes, loading, weight)."""

import unittest

import game.core.bus as bus
from game.core.command_registry import execute
from game.core.systems import cargo
from game.core.systems.vehicles import vehicle_system as vs


class CargoCase(unittest.TestCase):
    def setUp(self):
        cargo._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()
        self._seen = []
        bus.subscribe("cargo.**", self._seen.append)

    def tearDown(self):
        cargo._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()

    def events(self, topic):
        return [e for e in self._seen if e.topic == topic]


class TestCatalog(CargoCase):
    def test_seed_types_load(self):
        ids = {c["id"] for c in cargo.list_cargo()}
        self.assertTrue({
            "steel_beams", "lumber_pack", "gravel", "concrete_rubble",
            "wheat", "corn", "potatoes", "diesel", "milk",
            "machinery", "cattle",
        } <= ids)

    def test_classes(self):
        by_id = {c["id"]: c for c in cargo.list_cargo()}
        self.assertEqual(by_id["gravel"]["class"], "bulk_solid")
        self.assertEqual(by_id["diesel"]["class"], "bulk_liquid")
        self.assertEqual(by_id["machinery"]["class"], "unit")

    def test_category_filter(self):
        self.assertEqual({c["id"] for c in cargo.list_cargo(category="liquids")},
                         {"diesel", "milk"})

    def test_volumes(self):
        by_id = {v["id"]: v for v in cargo.list_volumes()}
        self.assertEqual(by_id["tipper"]["allows"], ["bulk_solid"])
        self.assertEqual(by_id["tanker"]["allows"], ["bulk_liquid"])
        self.assertEqual(by_id["flatbed"]["allows"], ["unit"])

    def test_unknown_is_none_not_raise(self):
        self.assertIsNone(cargo.get_cargo("nope"))
        self.assertIsNone(cargo.get_volume("nope"))

    def test_weight_volume_math(self):
        self.assertAlmostEqual(cargo.weight_for("gravel", 5), 8000.0)
        self.assertAlmostEqual(cargo.volume_for("gravel", 5), 5.0)
        self.assertAlmostEqual(cargo.weight_for("machinery", 2), 7000.0)
        self.assertAlmostEqual(cargo.volume_for("machinery", 1), 3.0 * 2.0 * 2.2)


class TestLoading(CargoCase):
    def test_tipper_takes_gravel_rejects_liquid_and_units(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        self.assertEqual(cargo.load(iid, "gravel", 5)["status"], "success")
        self.assertEqual(cargo.load(iid, "diesel", 5)["status"], "error")
        self.assertEqual(cargo.load(iid, "machinery", 1)["status"], "error")

    def test_tanker_takes_diesel_rejects_gravel(self):
        iid = vs.spawn("2020_volvo_fh")["vehicle"]["instance_id"]
        self.assertEqual(cargo.load(iid, "diesel", 10)["status"], "success")
        self.assertEqual(cargo.load(iid, "gravel", 1)["status"], "error")

    def test_flatbed_takes_machinery_rejects_gravel(self):
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        self.assertEqual(cargo.load(iid, "machinery", 1)["status"], "success")
        self.assertEqual(cargo.load(iid, "gravel", 1)["status"], "error")

    def test_dimensions_machinery_needs_long_bed(self):
        big = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]  # 7m bed
        small = vs.spawn("sim_pickup")["vehicle"]["instance_id"]  # 2.2m bed
        self.assertEqual(cargo.load(big, "machinery", 1)["status"], "success")
        res = cargo.load(small, "machinery", 1)
        self.assertEqual(res["status"], "error")
        self.assertIn("long", res["message"])
        # ...but a shorter unit (cattle 2.2m) fits the pickup exactly.
        self.assertEqual(cargo.load(small, "cattle", 1)["status"], "success")

    def test_weight_binds_first_heavy_gravel(self):
        # 15 m3 x 1600 kg = 24 t > 15 t limit: weight binds, not space.
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        res = cargo.load(iid, "gravel", 15)
        self.assertEqual(res["status"], "error")
        self.assertIn("heavy", res["message"])
        self.assertEqual(cargo.load(iid, "gravel", 9)["status"], "success")  # 14.4t

    def test_space_binds_first_light_wheat(self):
        # 15 m3 x 770 kg = 11.55 t < 15 t: space binds, not weight.
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        res = cargo.load(iid, "wheat", 16)
        self.assertEqual(res["status"], "error")
        self.assertIn("space", res["message"])
        self.assertEqual(cargo.load(iid, "wheat", 15)["status"], "success")

    def test_car_has_no_capacity(self):
        iid = vs.spawn("sim_sedan")["vehicle"]["instance_id"]
        res = cargo.load(iid, "wheat", 1)
        self.assertEqual(res["status"], "error")
        self.assertIn("capacity", res["message"])

    def test_bad_amounts_rejected(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        self.assertEqual(cargo.load(iid, "gravel", 0)["status"], "error")
        self.assertEqual(cargo.load(iid, "gravel", -3)["status"], "error")
        self.assertEqual(cargo.load(iid, "machinery", 1.5)["status"], "error")  # whole units
        self.assertEqual(cargo.load(iid, "nope", 1)["status"], "error")

    def test_unload_roundtrip(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        cargo.load(iid, "gravel", 9)
        self.assertEqual(cargo.unload(iid, "gravel", 4)["status"], "success")
        self.assertAlmostEqual(vs.get_vehicle(iid)["cargo_kg"], 5 * 1600.0)
        self.assertEqual(cargo.unload(iid, "gravel", 99)["status"], "error")
        self.assertEqual(cargo.unload(iid, "gravel", 5)["status"], "success")
        self.assertEqual(vs.get_vehicle(iid)["cargo"], [])

    def test_bus_events_carry_job_ledger_fields(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        cargo.load(iid, "gravel", 5)
        loaded = self.events("cargo.loaded")
        self.assertEqual(len(loaded), 1)
        self.assertEqual(loaded[0].payload["weight_kg"], 8000.0)
        self.assertEqual(loaded[0].payload["cargo_id"], "gravel")
        cargo.unload(iid, "gravel", 5)
        self.assertEqual(len(self.events("cargo.unloaded")), 1)


class TestWeightPhysics(CargoCase):
    def test_loaded_truck_accelerates_slower(self):
        from game.core.systems.vehicles.vehicle_physics import step
        d = vs.get_def("sim_hauler")
        empty, _ = step(0.0, 1.0, 0.0, True, d, 10.0, mass_factor=1.0)
        full, _ = step(0.0, 1.0, 0.0, True, d, 10.0, mass_factor=0.4)
        self.assertGreater(empty, full)

    def test_tick_uses_cargo_mass(self):
        light = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        heavy = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        for iid in (light, heavy):
            vs.start_engine(iid)
            vs.set_input(iid, throttle=1.0)
        cargo.load(heavy, "wheat", 15)  # 11.55 t aboard
        vs.tick(10.0)
        self.assertGreater(vs.get_vehicle(light)["speed_ms"],
                           vs.get_vehicle(heavy)["speed_ms"])

    def test_view_reports_mass(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        cargo.load(iid, "wheat", 10)
        v = vs.get_vehicle(iid)
        self.assertAlmostEqual(v["cargo_kg"], 7700.0)
        self.assertAlmostEqual(v["total_mass_kg"], 8200.0 + 7700.0)

    def test_cargo_survives_save_roundtrip(self):
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        cargo.load(iid, "gravel", 5)
        snap = vs._save_vehicle_sim()
        vs.reset()
        vs._load_vehicle_sim(snap)
        v = vs.get_vehicle(iid)
        self.assertEqual(v["cargo"], [{"cargo_id": "gravel", "amount": 5.0}])
        self.assertAlmostEqual(v["cargo_kg"], 8000.0)


class TestCargoCommands(CargoCase):
    def test_commands_end_to_end(self):
        self.assertIn("gravel", {c["id"] for c in execute("cargo.list")["cargo"]})
        info = execute("cargo.info", cargo_id="diesel")
        self.assertEqual(info["cargo"]["class"], "bulk_liquid")
        self.assertEqual(execute("cargo.info", cargo_id="nope")["status"], "error")
        self.assertEqual(len(execute("cargo.volumes")["volumes"]), 4)
        iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
        self.assertEqual(
            execute("vehicle.load", instance_id=iid, cargo_id="gravel", amount=5)["status"],
            "success")
        shown = execute("vehicle.cargo", instance_id=iid)
        self.assertAlmostEqual(shown["totals"]["weight_kg"], 8000.0)
        self.assertEqual(
            execute("vehicle.unload", instance_id=iid, cargo_id="gravel", amount=5)["status"],
            "success")
        self.assertEqual(execute("vehicle.load", instance_id="veh_nope",
                                 cargo_id="gravel", amount=1)["status"], "error")


if __name__ == "__main__":
    unittest.main()
