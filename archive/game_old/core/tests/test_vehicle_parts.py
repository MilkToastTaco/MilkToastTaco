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
        # Superset checks: players add their own parts (austin/dodge already
        # exist) without breaking the suite.
        keys = {p["key"] for p in vp.list_parts()}
        self.assertTrue({
            "volvo/d13b", "volvo/d17a", "volvo/d12a", "volvo/d16a_b",
            "volvo/i-shift_at2612", "volvo/longhaul_315", "volvo/tb_k24",
            "volvo/rs1228", "torqueworks/tw9x", "torqueworks/tw_stormx",
            "torqueworks/tw_locker",
        } <= keys)

    def test_subtier_sources(self):
        by_key = {p["key"]: p for p in vp.list_parts()}
        self.assertEqual(by_key["volvo/d13b"]["source"], "D13B.xml")
        defs = vs._DEFS  # noqa: F841 (sanity: vehicles still load alongside)
        self.assertIn("2012_volvo_fh", vs._DEFS)

    def test_engine_part_spec_fields(self):
        spec = vp.get_part_spec("volvo/D13B")  # case-insensitive ref
        self.assertEqual(spec["displacement_cc"], 12800)
        self.assertEqual(spec["cylinders"], 6)
        self.assertEqual(spec["compression_ratio"], 17.5)
        self.assertEqual(spec["boost_ratio"], 2.7)
        self.assertEqual(spec["fuel_type"], "diesel")
        # Ratings are computed by the simulator, never stored on the part.
        self.assertNotIn("power_kw", spec)
        self.assertNotIn("torque_nm", spec)

    def test_bare_id_lookup_when_unique(self):
        self.assertEqual(vp.get_part("d13b")["key"], "volvo/d13b")

    def test_unknown_ref_is_none_not_raise(self):
        self.assertIsNone(vp.get_part("nope/nothing"))
        self.assertIsNone(vp.get_part(""))
        self.assertIsNone(vp.get_part(None))

    def test_manufacturers_listed(self):
        self.assertTrue({"torqueworks", "volvo"} <= set(vp.list_manufacturers()))

    def test_type_filter(self):
        engines = vp.list_parts(ptype="engine")
        self.assertTrue({"volvo/d12a", "volvo/d13b", "volvo/d16a_b",
                         "volvo/d17a", "torqueworks/tw9x"} <=
                        {p["key"] for p in engines})
        turbos = vp.list_parts(ptype="turbo")
        self.assertTrue({"volvo/tb_k24", "torqueworks/tw_stormx"} <=
                        {p["key"] for p in turbos})
        diffs = vp.list_parts(ptype="differential")
        self.assertTrue({"volvo/rs1228", "torqueworks/tw_locker"} <=
                        {p["key"] for p in diffs})


class TestAftermarket(PartsCase):
    def test_aftermarket_flag(self):
        tw = vp.get_part("torqueworks/tw9x")
        self.assertTrue(tw["aftermarket"])
        self.assertFalse(vp.get_part("volvo/d13b")["aftermarket"])

    def test_aftermarket_filter(self):
        am = {p["key"] for p in vp.list_parts(aftermarket=True)}
        self.assertTrue({"torqueworks/tw9x", "torqueworks/tw_stormx",
                         "torqueworks/tw_locker"} <= am)

    def test_no_stock_vehicle_uses_aftermarket(self):
        referenced = set()
        for d in vs._DEFS.values():
            for block in ("engine", "transmission", "tires", "wheels"):
                key = d.get(block + "_part")
                if key:
                    referenced.add(key)
        for p in vp.list_parts(aftermarket=True):
            self.assertNotIn(p["key"], referenced)


class TestPartExtends(PartsCase):
    """extends="..." on parts: spec deltas without full restats."""

    def _write_parts(self, tmpdir, files):
        from pathlib import Path
        base = Path(tmpdir)
        for rel, text in files.items():
            p = base / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text, encoding="utf-8")
        return str(base)

    def test_child_inherits_spec(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            path = self._write_parts(tmp, {
                "acme/Base.xml": (
                    "<part id=\"Base\" type=\"engine\" manufacturer=\"acme\">"
                    "<engine power_kw=\"200\" torque_nm=\"1000\" idle_rpm=\"700\" />"
                    "</part>"),
                "acme/Hot.xml": (
                    "<part id=\"Hot\" type=\"engine\" manufacturer=\"acme\" extends=\"Base\">"
                    "<engine power_kw=\"250\" /></part>"),
            })
            try:
                parts = vp.load_vehicle_parts(path, force=True)
                hot = parts["acme/hot"]
                self.assertEqual(hot["spec"]["power_kw"], 250)
                self.assertEqual(hot["spec"]["torque_nm"], 1000)
                self.assertEqual(hot["spec"]["idle_rpm"], 700)
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()

    def test_missing_base_and_cycle_standalone(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            path = self._write_parts(tmp, {
                "acme/Orphan.xml": (
                    "<part id=\"Orphan\" type=\"engine\" manufacturer=\"acme\" extends=\"Ghost\">"
                    "<engine power_kw=\"11\" /></part>"),
                "acme/X.xml": (
                    "<part id=\"X\" type=\"engine\" manufacturer=\"acme\" extends=\"acme/Y\">"
                    "<engine power_kw=\"1\" /></part>"),
                "acme/Y.xml": (
                    "<part id=\"Y\" type=\"engine\" manufacturer=\"acme\" extends=\"acme/X\">"
                    "<engine power_kw=\"2\" /></part>"),
            })
            try:
                parts = vp.load_vehicle_parts(path, force=True)  # must terminate
                self.assertEqual(parts["acme/orphan"]["spec"]["power_kw"], 11)
                self.assertIn("acme/x", parts)
                self.assertIn("acme/y", parts)
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()


class TestVehicleRefs(PartsCase):
    def test_fh_engines_resolve_from_parts(self):
        d12 = vs.get_def("2012_volvo_fh")
        d20 = vs.get_def("2020_volvo_fh")
        self.assertEqual(d12["engine_part"], "volvo/d13b")
        self.assertEqual(d20["engine_part"], "volvo/d17a")
        self.assertEqual(d12["engine"]["displacement_cc"], 12800)
        self.assertEqual(d20["engine"]["displacement_cc"], 17000)
        # No stored ratings anymore — the simulator computes them.
        self.assertNotIn("power_kw", d12["engine"])
        self.assertNotIn("torque_nm", d20["engine"])
        # ...and the computed figures land near the old ratings.
        self.assertAlmostEqual(engine_spec(d12)["power_kw"], 376.5, delta=3.0)
        self.assertAlmostEqual(engine_spec(d20)["power_kw"], 464.0, delta=5.0)

    def test_light_pickups_resolve_from_parts(self):
        f150 = vs.get_def("2018_ford_f150")
        ram = vs.get_def("2018_dodge_ram_1500")
        self.assertEqual(f150["family"], "ford_f150")
        self.assertEqual(f150["engine_part"], "ford/coyote_5_0")
        self.assertEqual(f150["transmission_part"], "ford/10r80")
        self.assertEqual(f150["engine"]["displacement_cc"], 4951)
        self.assertAlmostEqual(engine_spec(f150)["power_kw"], 269.8, delta=3.0)
        self.assertEqual(ram["family"], "dodge_ram_1500")
        self.assertEqual(ram["engine_part"], "dodge/hemi_5_7")
        self.assertEqual(ram["transmission_part"], "dodge/8hp70")
        self.assertAlmostEqual(engine_spec(ram)["torque_nm"], 556.3, delta=3.0)

    def test_engine_spec_computed_by_simulator(self):
        spec = engine_spec(vs.get_def("2020_volvo_fh"))
        # R-Sport pistons add 0.3 compression; everything derives.
        self.assertEqual(spec["compression_ratio"], 18.3)
        self.assertAlmostEqual(spec["power_kw"], 464.0, delta=5.0)
        self.assertAlmostEqual(spec["power_hp"], 464.0 * 1.35962, delta=8.0)
        self.assertAlmostEqual(spec["torque_nm"], 3071.5, delta=12.0)
        self.assertEqual(spec["displacement_cc"], 17000)
        self.assertEqual(spec["cylinders"], 6)
        self.assertEqual(spec["engine_source"], "sim")
        # The sport crank lets it rev past the stock piston-speed limit.
        self.assertGreater(spec["redline_rpm"], 2000.0)

    def test_inline_blocks_still_work_without_parts(self):
        d = vs.get_def("sim_sedan")  # no part refs at all
        self.assertIsNone(d["engine_part"])
        self.assertEqual(d["engine"]["displacement_cc"], 2000)
        self.assertAlmostEqual(engine_spec(d)["power_kw"], 100.0, delta=2.0)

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
        # Sim burns the simulator's BSFC-derived rate (~101.6 L/h full
        # load + 5% idle trickle, no turbo on the 2020).
        vs.start_engine(v["instance_id"])
        vs.set_input(v["instance_id"], throttle=1.0)
        before = vs.get_vehicle(v["instance_id"])["fuel_l"]
        vs.tick(3600.0)  # one sim-hour at full chat
        after = vs.get_vehicle(v["instance_id"])["fuel_l"]
        self.assertAlmostEqual(before - after, 101.6 * 1.05, delta=4.0)


class TestPartCommands(PartsCase):
    def test_list_parts_command(self):
        res = execute("vehicle.list_parts", ptype="turbo")
        self.assertEqual(res["status"], "success")
        self.assertTrue({"volvo/tb_k24", "torqueworks/tw_stormx"} <=
                        {p["key"] for p in res["parts"]})

    def test_list_parts_manufacturer_filter(self):
        res = execute("vehicle.list_parts", manufacturer="torqueworks")
        self.assertTrue({"torqueworks/tw9x"} <= {p["key"] for p in res["parts"]})
        self.assertTrue(all(p["manufacturer"] == "torqueworks" for p in res["parts"]))

    def test_part_info_command(self):
        res = execute("vehicle.part_info", part="volvo/D17A")
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["part"]["spec"]["displacement_cc"], 17000)

    def test_part_info_unknown_is_error(self):
        res = execute("vehicle.part_info", part="nope/missing")
        self.assertEqual(res["status"], "error")

    def test_compatible_parts_command(self):
        res = execute("vehicle.compatible_parts", def_id="2012_volvo_fh")
        self.assertEqual(res["status"], "success")
        self.assertTrue({"volvo/tb_k24", "torqueworks/tw_stormx"} <=
                        {p["key"] for p in res["parts"]})
        res2 = execute("vehicle.compatible_parts", def_id="2012_volvo_fh",
                       ptype="differential")
        keys2 = {p["key"] for p in res2["parts"]}
        self.assertIn("volvo/rs1228", keys2)  # universal
        self.assertIn("torqueworks/tw_locker", keys2)  # fits volvo_fh


class TestTurbos(PartsCase):
    def test_fh_fitted_parts_resolve(self):
        d12 = vs.get_def("2012_volvo_fh")
        self.assertEqual(d12["turbo_part"], "volvo/tb_k24")
        self.assertEqual(d12["transmission_part"], "volvo/i-shift_at2612")
        self.assertEqual(d12["differential_part"], "volvo/rs1228")
        d20 = vs.get_def("2020_volvo_fh")
        self.assertIsNone(d20["turbo_part"])  # NA flagship
        self.assertEqual(d20["transmission_part"], "volvo/i-shift_at2612")

    def test_effective_power_and_torque(self):
        from game.core.systems.vehicles.vehicle_turbo import (
            effective_power_kw, effective_torque_nm, has_turbo)
        d12 = vs.get_def("2012_volvo_fh")
        self.assertTrue(has_turbo(d12))
        # Simulator NA figures (376.5 kW / 2380.8 Nm) with the 12/15%
        # turbo post-scale.
        self.assertAlmostEqual(effective_power_kw(d12), 376.5 * 1.12, delta=3.0)
        self.assertAlmostEqual(effective_torque_nm(d12), 2380.8 * 1.15, delta=8.0)
        d20 = vs.get_def("2020_volvo_fh")
        self.assertFalse(has_turbo(d20))
        self.assertAlmostEqual(effective_power_kw(d20), 464.0, delta=5.0)

    def test_boost_scales_acceleration(self):
        # Same truck, same throttle: boost must reach higher speed.
        from game.core.systems.vehicles.vehicle_physics import step
        d = vs.get_def("2012_volvo_fh")
        boosted, _ = step(0.0, 1.0, 0.0, True, d, 10.0, power_scale=1.12)
        na, _ = step(0.0, 1.0, 0.0, True, d, 10.0, power_scale=1.0)
        self.assertGreater(boosted, na)
        # ...and the live tick path applies it (truck actually moves).
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        vs.start_engine(iid)
        vs.set_input(iid, throttle=1.0)
        vs.tick(10.0)
        self.assertGreater(vs.get_vehicle(iid)["odometer_km"], 0.0)

    def test_turbo_fuel_penalty(self):
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        vs.start_engine(iid)
        vs.set_input(iid, throttle=1.0)
        before = vs.get_vehicle(iid)["fuel_l"]
        vs.tick(3600.0)
        after = vs.get_vehicle(iid)["fuel_l"]
        # Simulator full-load burn (~86.6 L/h incl. idle trickle) with the
        # 5% turbo thirst on top.
        self.assertAlmostEqual(before - after, 86.6 * 1.05 * 1.05, delta=4.0)

    def test_spawn_view_reports_boost(self):
        v = vs.spawn("2012_volvo_fh")["vehicle"]
        self.assertAlmostEqual(v["power_kw"], 421.7, delta=2.0)
        self.assertEqual(v["power_boost_pct"], 12)


class TestCompatibility(PartsCase):
    def test_turbo_fits_listed_engines(self):
        self.assertTrue(vp.is_compatible("volvo/tb_k24",
                                         {"engine": "volvo/d13b", "family": "volvo_fh"}))
        self.assertTrue(vp.is_compatible("volvo/tb_k24",
                                         {"engine": "volvo/d17a", "family": "volvo_fh"}))
        self.assertFalse(vp.is_compatible("volvo/tb_k24",
                                          {"engine": "volvo/d12a", "family": "volvo_fh"}))

    def test_universal_turbo_fits_anything(self):
        self.assertTrue(vp.is_compatible("torqueworks/tw_stormx",
                                         {"engine": "volvo/d12a", "family": "sim_sedan"}))

    def test_family_fitment(self):
        self.assertTrue(vp.is_compatible("torqueworks/tw_locker",
                                         {"engine": "volvo/d17a", "family": "volvo_fh"}))
        self.assertFalse(vp.is_compatible("torqueworks/tw_locker",
                                          {"engine": "volvo/d17a", "family": "sim_sedan"}))

    def test_no_fits_fits_all(self):
        # RS1228 declares neither fits nor mounts: universal.
        self.assertTrue(vp.is_compatible("volvo/rs1228", {"engine": "", "family": ""}))
        self.assertFalse(vp.is_compatible("nope/missing", {"engine": "x", "family": "y"}))

    def test_incompatible_turbo_dropped_at_load(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            vehs = Path(tmp)
            fam = vehs / "demo"
            fam.mkdir()
            (fam / "demo.xml").write_text(
                "<vehicle id=\"demo\" family-x=\"1\">"
                "<engine part=\"volvo/D12A\" />"  # TB_K24 only fits D13B/D17A
                "<turbo part=\"volvo/TB_K24\" />"
                "<fuel capacity_l=\"50\" /></vehicle>", encoding="utf-8")
            try:
                defs = vs.load_vehicle_defs(str(vehs), force=True)
                self.assertIsNone(defs["demo"]["turbo_part"])
                self.assertEqual(defs["demo"]["turbo"], {})
                # (The compatible 2012 FH surviving is covered by
                # TestTurbos against the real data tree.)
            finally:
                vs._reset_for_tests()

    def test_compatible_parts_query(self):
        got = vp.compatible_parts("turbo", engine="volvo/d13b", family="volvo_fh")
        self.assertTrue({"volvo/tb_k24", "torqueworks/tw_stormx"} <=
                        {p["key"] for p in got})
        # D12A + sedan: OEM turbo excluded, universal stays.
        got2 = vp.compatible_parts("turbo", engine="volvo/d12a", family="sim_sedan")
        keys2 = {p["key"] for p in got2}
        self.assertIn("torqueworks/tw_stormx", keys2)
        self.assertNotIn("volvo/tb_k24", keys2)

class TestMounts(PartsCase):
    def test_mounts_parsed_from_spec_and_part_attr(self):
        # Engines carry mount on the spec child, TB_K24 on the <part> attr.
        self.assertEqual(vp.mounts_of("volvo/d13b"), ["fh_t4"])
        self.assertEqual(vp.mounts_of("volvo/tb_k24"), ["fh_t4"])
        self.assertEqual(vp.mounts_of("torqueworks/tw_stormx"), [])

    def test_new_engine_fits_old_turbo_with_zero_turbo_edits(self):
        # THE futureproof case: engine #200 declares the standard and the
        # 3-week-old turbo just fits. No fits_* list touched.
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp_p, tempfile.TemporaryDirectory() as tmp_v:
            parts = Path(tmp_p)
            (parts / "acme" / "engines").mkdir(parents=True)
            (parts / "acme" / "engines" / "FutureSix.xml").write_text(
                "<part id=\"FutureSix\" type=\"engine\" manufacturer=\"acme\">"
                "<engine power_kw=\"500\" mount=\"FH_T4\" /></part>",
                encoding="utf-8")
            (parts / "acme" / "engines" / "Oddball.xml").write_text(
                "<part id=\"Oddball\" type=\"engine\" manufacturer=\"acme\">"
                "<engine power_kw=\"500\" mount=\"OTHER\" /></part>",
                encoding="utf-8")
            vehs = Path(tmp_v)
            (vehs / "demo").mkdir()
            (vehs / "demo" / "demo.xml").write_text(
                "<vehicle id=\"demo\"><engine part=\"acme/FutureSix\" />"
                "<turbo part=\"volvo/TB_K24\" /><fuel capacity_l=\"50\" />"
                "</vehicle>", encoding="utf-8")
            (vehs / "demo" / "demo2.xml").write_text(
                "<vehicle id=\"demo2\"><engine part=\"acme/Oddball\" />"
                "<turbo part=\"volvo/TB_K24\" /><fuel capacity_l=\"50\" />"
                "</vehicle>", encoding="utf-8")
            # Point the registry at the temp tree PLUS real turbos: copy the
            # real TB_K24 file in so the vehicle ref resolves.
            import shutil
            real_tb = (Path(vp._DEFAULT_DIR) / "volvo" / "turbos" / "TB_K24.xml")
            (parts / "volvo" / "turbos").mkdir(parents=True)
            shutil.copy(str(real_tb), str(parts / "volvo" / "turbos" / "TB_K24.xml"))
            try:
                vp.load_vehicle_parts(str(parts), force=True)
                defs = vs.load_vehicle_defs(str(vehs), force=True)
                # FH_T4 engine + FH_T4 turbo: kept (fits_* whitelist would
                # ALSO have rejected it — mounts carry the match).
                self.assertEqual(defs["demo"]["turbo_part"], "volvo/tb_k24")
                # OTHER mount: dropped despite the turbo file being untouched.
                self.assertIsNone(defs["demo2"]["turbo_part"])
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()

    def test_mount_mismatch_drops_at_load(self):
        self.assertFalse(vp.is_compatible(
            "volvo/tb_k24", {"engine": "volvo/d12a", "family": "volvo_fh",
                             "mounts": []}))
        self.assertTrue(vp.is_compatible(
            "volvo/tb_k24", {"engine": "volvo/d13b", "family": "volvo_fh",
                             "mounts": ["fh_t4"]}))

    def test_mountless_old_data_unaffected(self):
        # D12A declares no mounts: TB_K24 fails on fits_engine (not mounts),
        # StormX passes everything — same verdicts as before mounts existed.
        self.assertFalse(vp.is_compatible("volvo/tb_k24",
                                          {"engine": "volvo/d12a",
                                           "family": "volvo_fh", "mounts": []}))
        self.assertTrue(vp.is_compatible("torqueworks/tw_stormx",
                                         {"engine": "volvo/d12a",
                                          "family": "x", "mounts": []}))

    def test_list_parts_shows_mounts(self):
        by_key = {p["key"]: p for p in vp.list_parts(ptype="turbo")}
        self.assertEqual(by_key["volvo/tb_k24"]["mounts"], ["fh_t4"])
        self.assertEqual(by_key["torqueworks/tw_stormx"]["mounts"], [])


if __name__ == "__main__":
    unittest.main()
