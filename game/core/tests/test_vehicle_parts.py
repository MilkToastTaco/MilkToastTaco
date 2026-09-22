"""Tests for the MTT vehicle parts system (registry, refs, aftermarket)."""

import unittest

import game.core.bus as bus
from game.core.command_registry import execute
from game.core.systems.vehicles import vehicle_parts as vp
from game.core.systems.vehicles import vehicle_system as vs
from game.core.systems.vehicles.vehicle_engine import engine_spec


class PartsCase(unittest.TestCase):
    def setUp(self):
        vp._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()

    def tearDown(self):
        vp._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()


class TestRegistry(PartsCase):
    def test_seed_parts_load(self):
        keys = {p["key"] for p in vp.list_parts()}
        self.assertTrue({
            "volvo/d13b", "volvo/d17a", "volvo/d12a", "volvo/d16a_b",
            "volvo/i-shift_at2612", "volvo/longhaul_315",
            "torqueworks/tw9x",
        } <= keys)

    def test_engine_part_spec_fields(self):
        spec = vp.get_part_spec("volvo/D13B")  # case-insensitive ref
        self.assertEqual(spec["displacement_cc"], 12800)
        self.assertEqual(spec["cylinders"], 6)
        self.assertEqual(spec["compression_ratio"], 17.5)
        self.assertEqual(spec["power_kw"], 340)
        self.assertEqual(spec["torque_nm"], 2500)

    def test_bare_id_lookup_when_unique(self):
        self.assertEqual(vp.get_part("d13b")["key"], "volvo/d13b")

    def test_unknown_ref_is_none_not_raise(self):
        self.assertIsNone(vp.get_part("nope/nothing"))
        self.assertIsNone(vp.get_part(""))
        self.assertIsNone(vp.get_part(None))

    def test_manufacturers_listed(self):
        self.assertEqual(vp.list_manufacturers(), ["torqueworks", "volvo"])

    def test_type_filter(self):
        engines = vp.list_parts(ptype="engine")
        self.assertEqual({p["key"] for p in engines},
                         {"volvo/d12a", "volvo/d13b", "volvo/d16a_b",
                          "volvo/d17a", "torqueworks/tw9x"})


class TestAftermarket(PartsCase):
    def test_aftermarket_flag(self):
        tw = vp.get_part("torqueworks/tw9x")
        self.assertTrue(tw["aftermarket"])
        self.assertFalse(vp.get_part("volvo/d13b")["aftermarket"])

    def test_aftermarket_filter(self):
        am = vp.list_parts(aftermarket=True)
        self.assertEqual([p["key"] for p in am], ["torqueworks/tw9x"])

    def test_no_stock_vehicle_uses_aftermarket(self):
        referenced = set()
        for d in vs._DEFS.values():
            for block in ("engine", "transmission", "tires", "wheels"):
                key = d.get(block + "_part")
                if key:
                    referenced.add(key)
        for p in vp.list_parts(aftermarket=True):
            self.assertNotIn(p["key"], referenced)


class TestVehicleRefs(PartsCase):
    def test_fh_engines_resolve_from_parts(self):
        d12 = vs.get_def("2012_volvo_fh")
        d20 = vs.get_def("2020_volvo_fh")
        self.assertEqual(d12["engine_part"], "volvo/d13b")
        self.assertEqual(d20["engine_part"], "volvo/d17a")
        self.assertEqual(d12["engine"]["power_kw"], 340)
        self.assertEqual(d20["engine"]["displacement_cc"], 17000)
        self.assertEqual(d20["engine"]["torque_nm"], 3000)

    def test_engine_spec_carries_part_stats(self):
        spec = engine_spec(vs.get_def("2020_volvo_fh"))
        self.assertEqual(spec["power_kw"], 390)
        self.assertAlmostEqual(spec["power_hp"], 390 * 1.35962, places=2)
        self.assertEqual(spec["torque_nm"], 3000)
        self.assertEqual(spec["displacement_cc"], 17000)
        self.assertEqual(spec["cylinders"], 6)
        self.assertEqual(spec["compression_ratio"], 18.0)

    def test_inline_blocks_still_work_without_parts(self):
        d = vs.get_def("sim_sedan")  # no part refs at all
        self.assertIsNone(d["engine_part"])
        self.assertEqual(d["engine"]["power_kw"], 110)

    def test_inline_attrs_override_part(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp_p, tempfile.TemporaryDirectory() as tmp_v:
            parts = Path(tmp_p)
            (parts / "acme").mkdir()
            (parts / "acme" / "BigSix.xml").write_text(
                "<part id=\"BigSix\" type=\"engine\" manufacturer=\"acme\">"
                "<engine power_kw=\"200\" torque_nm=\"1000\" idle_rpm=\"700\" />"
                "</part>", encoding="utf-8")
            vehs = Path(tmp_v)
            fam = vehs / "demo"
            fam.mkdir()
            (fam / "demo.xml").write_text(
                "<vehicle id=\"demo\"><engine part=\"acme/BigSix\" power_kw=\"150\" />"
                "<fuel capacity_l=\"50\" /></vehicle>", encoding="utf-8")
            try:
                vp.load_vehicle_parts(str(parts), force=True)
                defs = vs.load_vehicle_defs(str(vehs), force=True)
                # Inline wins for power; part supplies the rest.
                self.assertEqual(defs["demo"]["engine"]["power_kw"], 150)
                self.assertEqual(defs["demo"]["engine"]["torque_nm"], 1000)
                self.assertEqual(defs["demo"]["engine_part"], "acme/bigsix")
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()

    def test_missing_part_falls_back_to_inline(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            vehs = Path(tmp)
            fam = vehs / "demo"
            fam.mkdir()
            (fam / "demo.xml").write_text(
                "<vehicle id=\"demo\"><engine part=\"nope/missing\" power_kw=\"123\" />"
                "<fuel capacity_l=\"50\" /></vehicle>", encoding="utf-8")
            try:
                defs = vs.load_vehicle_defs(str(vehs), force=True)
                self.assertEqual(defs["demo"]["engine"]["power_kw"], 123)
                self.assertIsNone(defs["demo"]["engine_part"])
            finally:
                vs._reset_for_tests()

    def test_spawned_fh_reports_part_engine(self):
        v = vs.spawn("2020_volvo_fh")["vehicle"]
        self.assertEqual(v["year"], 2020)
        # Sim still burns the part's fuel rate (37 L/h full load).
        vs.start_engine(v["instance_id"])
        vs.set_input(v["instance_id"], throttle=1.0)
        before = vs.get_vehicle(v["instance_id"])["fuel_l"]
        vs.tick(3600.0)  # one sim-hour at full chat
        after = vs.get_vehicle(v["instance_id"])["fuel_l"]
        self.assertAlmostEqual(before - after, 37.0, delta=2.0)


class TestPartCommands(PartsCase):
    def test_list_parts_command(self):
        res = execute("vehicle.list_parts", ptype="engine")
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["count"], 5)

    def test_list_parts_manufacturer_filter(self):
        res = execute("vehicle.list_parts", manufacturer="torqueworks")
        self.assertEqual([p["key"] for p in res["parts"]], ["torqueworks/tw9x"])

    def test_part_info_command(self):
        res = execute("vehicle.part_info", part="volvo/D17A")
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["part"]["spec"]["displacement_cc"], 17000)

    def test_part_info_unknown_is_error(self):
        res = execute("vehicle.part_info", part="nope/missing")
        self.assertEqual(res["status"], "error")


if __name__ == "__main__":
    unittest.main()
