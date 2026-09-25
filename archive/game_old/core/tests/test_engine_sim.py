"""Tests for the MTT engine simulator + engine sub-component parts.

Covers vehicle_engine_sim.py (combustion math, RPM derivation, BSFC,
thermal model, starter gate), the new part types (starter/crankshaft/
injectors/pistons/radiator) and their tick integration (starter-gated
cranking, coolant warmup/overheat, vehicle.engine_info).
"""

import unittest

import game.core.bus as bus
from game.core.command_registry import execute
from game.core.systems.vehicles import vehicle_parts as vp
from game.core.systems.vehicles import vehicle_system as vs
from game.core.systems.vehicles import vehicle_engine_sim as sim
from game.core.systems.vehicles.vehicle_engine import engine_spec


def _eng(**kwargs):
    """Minimal def dict with an engine block."""
    base = {"displacement_cc": 12800, "cylinders": 6,
            "compression_ratio": 17.5, "fuel_type": "diesel",
            "boost_ratio": 2.7}
    base.update(kwargs)
    return {"engine": base}


class SimCase(unittest.TestCase):
    def setUp(self):
        vp._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()
        self._seen = []
        bus.subscribe("vehicle.**", self._seen.append)

    def tearDown(self):
        vp._reset_for_tests()
        vs._reset_for_tests()
        bus._reset_for_tests()

    def events(self, topic):
        return [e for e in self._seen if e.topic == topic]


class TestCombustionMath(SimCase):
    def test_diesel_bte_and_bsfc_plausible(self):
        r = sim.simulate(_eng())
        self.assertEqual(r["source"], "sim")
        self.assertGreater(r["bte"], 0.38)  # truck diesels are efficient
        self.assertLess(r["bte"], 0.48)
        self.assertGreater(r["bsfc_gpkwh"], 180)  # real BSFC window
        self.assertLess(r["bsfc_gpkwh"], 220)

    def test_petrol_bsfc_higher_than_diesel(self):
        d = sim.simulate(_eng(displacement_cc=5000, cylinders=8,
                              compression_ratio=12.0, fuel_type="petrol",
                              boost_ratio=1.0))
        self.assertGreater(d["bsfc_gpkwh"], 230)
        self.assertLess(d["bsfc_gpkwh"], 280)

    def test_compression_raises_efficiency(self):
        lo = sim.simulate(_eng(compression_ratio=14.0))
        hi = sim.simulate(_eng(compression_ratio=20.0))
        self.assertGreater(hi["bte"], lo["bte"])
        self.assertGreater(hi["torque_nm"], lo["torque_nm"])

    def test_boost_raises_torque(self):
        na = sim.simulate(_eng(boost_ratio=1.0))
        boosted = sim.simulate(_eng(boost_ratio=2.7))
        self.assertGreater(boosted["torque_nm"], na["torque_nm"] * 2.0)

    def test_displacement_scales_torque(self):
        small = sim.simulate(_eng(displacement_cc=6400))
        big = sim.simulate(_eng())
        self.assertAlmostEqual(big["torque_nm"], small["torque_nm"] * 2.0,
                               delta=big["torque_nm"] * 0.02)


class TestRpmDerivation(SimCase):
    def test_redline_from_piston_speed(self):
        # Long-stroke diesel revs low, short-stroke petrol revs high.
        truck = sim.simulate(_eng())
        bike = sim.simulate(_eng(displacement_cc=580, cylinders=1,
                                 compression_ratio=10.3,
                                 fuel_type="petrol", boost_ratio=1.0))
        self.assertLess(truck["redline_rpm"], 2500.0)
        self.assertGreater(bike["redline_rpm"], 6000.0)

    def test_explicit_redline_wins(self):
        r = sim.simulate(_eng(redline_rpm=6000))
        self.assertEqual(r["redline_rpm"], 6000.0)

    def test_idle_scales_with_cylinders(self):
        six = sim.simulate(_eng())
        single = sim.simulate(_eng(displacement_cc=580, cylinders=1,
                                   compression_ratio=10.3,
                                   fuel_type="petrol", boost_ratio=1.0))
        self.assertLess(six["idle_rpm"], 700.0)
        self.assertGreater(single["idle_rpm"], six["idle_rpm"])

    def test_torque_curve_shape(self):
        curve = sim.torque_curve(_eng(), points=6)
        self.assertEqual(len(curve), 6)
        rpms = [p["rpm"] for p in curve]
        self.assertEqual(rpms, sorted(rpms))
        # Power climbs with rpm (torque roughly flat, power = T*rpm).
        self.assertGreater(curve[-1]["power_kw"], curve[0]["power_kw"])
        # Peak torque lives in the bottom half (diesel torque band).
        peak = max(curve, key=lambda p: p["torque_nm"])
        self.assertLessEqual(curve.index(peak), len(curve) // 2)


class TestFallbacks(SimCase):
    def test_legacy_fallback_without_displacement(self):
        r = sim.simulate({"engine": {"power_kw": 123, "torque_nm": 400}})
        self.assertEqual(r["source"], "legacy")
        self.assertEqual(r["power_kw"], 123.0)
        self.assertEqual(r["torque_nm"], 400.0)

    def test_electric_motor_path(self):
        r = sim.simulate({"engine": {"power_kw": 35, "torque_nm": 74,
                                     "fuel_type": "electric"}})
        self.assertEqual(r["source"], "electric")
        self.assertEqual(r["power_kw"], 35.0)
        self.assertEqual(r["coolant_load_kw"], 0.0)

    def test_garbage_never_raises(self):
        for bad in (None, {}, {"engine": None}, {"engine": "nope"},
                    {"engine": {"displacement_cc": "lots"}}):
            r = sim.simulate(bad)
            self.assertIn(r["source"], ("sim", "legacy", "electric"))


class TestSubPartEffects(SimCase):
    def test_crank_raises_redline(self):
        stock = sim.simulate(_eng())
        hot = sim.simulate({**_eng(),
                            "crankshaft": {"max_piston_speed_mps": 14.0}})
        self.assertGreater(hot["redline_rpm"], stock["redline_rpm"] * 1.2)

    def test_crank_stroke_override(self):
        base = sim.stroke_mm(_eng())
        long_stroke = sim.stroke_mm(
            {**_eng(), "crankshaft": {"stroke_mm": base + 30.0}})
        self.assertAlmostEqual(long_stroke, base + 30.0, places=1)

    def test_pistons_add_power(self):
        stock = sim.simulate(_eng())
        coated = sim.simulate(
            {**_eng(), "pistons": {"thermal_bonus_pct": 5.0,
                                   "compression_delta": 1.0}})
        self.assertGreater(coated["power_kw"], stock["power_kw"] * 1.03)

    def test_injector_efficiency_adds_power(self):
        stock = sim.simulate(_eng())
        sprayed = sim.simulate(
            {**_eng(), "injectors": {"efficiency_bonus_pct": 4.0}})
        self.assertGreater(sprayed["power_kw"], stock["power_kw"] * 1.02)

    def test_undersized_injectors_cap_power(self):
        stock = sim.simulate(_eng())
        # 500 cc/min caps delivery at ~25 L/h vs ~87 demanded.
        starved = sim.simulate(
            {**_eng(), "injectors": {"flow_cc_min": 500}})
        self.assertTrue(starved["fuel_limited"])
        self.assertFalse(stock["fuel_limited"])
        self.assertLess(starved["power_kw"], stock["power_kw"] * 0.5)
        self.assertAlmostEqual(starved["fuel_per_hour_full"], 25.5, delta=1.0)

    def test_starter_gate(self):
        # No starter block = stock built-in, always cranks.
        self.assertTrue(sim.starter_spec(_eng())["ok"])
        # D17-sized diesel needs ~7.7 kW; 2 kW won't turn it.
        big = _eng(displacement_cc=17000, compression_ratio=18.0,
                   boost_ratio=2.5)
        weak = sim.starter_spec({**big, "starter": {"cranking_kw": 2.0}})
        self.assertFalse(weak["ok"])
        strong = sim.starter_spec({**big, "starter": {"cranking_kw": 8.0}})
        self.assertTrue(strong["ok"])


class TestThermalModel(SimCase):
    def test_stock_cooling_regulates(self):
        d = vs.get_def("2012_volvo_fh")
        eq = sim.equilibrium_temp_c(d, throttle=1.0)
        self.assertLess(eq, sim.OVERHEAT_C)
        self.assertGreaterEqual(eq, sim.THERMOSTAT_C)

    def test_tiny_radiator_overheats(self):
        d = dict(vs.get_def("2012_volvo_fh"))
        d["radiator"] = {"rejection_kw": 20.0}
        eq = sim.equilibrium_temp_c(d, throttle=1.0)
        self.assertGreater(eq, sim.OVERHEAT_C)

    def test_coolant_warms_up_then_regulates(self):
        d = vs.get_def("2012_volvo_fh")
        temp = sim.coolant_step(15.0, 150.0, d, 30.0)
        self.assertGreater(temp, 15.0)  # warming up, thermostat closed
        temp = sim.coolant_step(88.0, 150.0, d, 300.0)
        self.assertLess(temp, sim.OVERHEAT_C)  # stock rad holds it
        cold = sim.coolant_step(88.0, 0.0, d, 600.0)
        self.assertLess(cold, 88.0)  # engine off: cools toward ambient


class TestRegistry(SimCase):
    def test_new_part_types_listed(self):
        for ptype in ("starter", "crankshaft", "injectors", "pistons",
                      "radiator"):
            got = vp.list_parts(ptype=ptype)
            self.assertGreaterEqual(len(got), 2, ptype)  # volvo + TW

    def test_sub_part_fitment(self):
        self.assertTrue(vp.is_compatible(
            "volvo/cr_fh_stock",
            {"engine": "volvo/d13b", "family": "volvo_fh"}))
        # R-Sport crank is D17A-whitelist-only: never fits a D13B.
        self.assertFalse(vp.is_compatible(
            "volvo/cr_rsport",
            {"engine": "volvo/d13b", "family": "volvo_fh"}))
        self.assertTrue(vp.is_compatible(
            "volvo/cr_rsport",
            {"engine": "volvo/d17a", "family": "volvo_fh"}))
        # TW parts are universal.
        self.assertTrue(vp.is_compatible(
            "torqueworks/tw_billet",
            {"engine": "ford/coyote_5_0", "family": "ford_f150"}))

    def test_compatible_parts_query_new_types(self):
        res = execute("vehicle.compatible_parts", def_id="2012_volvo_fh",
                      ptype="injectors")
        self.assertEqual(res["status"], "success")
        keys = {p["key"] for p in res["parts"]}
        self.assertIn("volvo/inj_fh_stock", keys)
        self.assertIn("torqueworks/tw_flowmax", keys)
        self.assertNotIn("volvo/inj_rsport", keys)  # D17A-only

    def test_2012_fh_full_assembly(self):
        d = vs.get_def("2012_volvo_fh")
        self.assertEqual(d["starter_part"], "volvo/st_fh_stock")
        self.assertEqual(d["crankshaft_part"], "volvo/cr_fh_stock")
        self.assertEqual(d["injectors_part"], "volvo/inj_fh_stock")
        self.assertEqual(d["pistons_part"], "volvo/pis_fh_stock")
        self.assertEqual(d["radiator_part"], "volvo/rad_fh_stock")
        # Stock internals are neutral: same figures as the bare engine.
        bare = engine_spec({"engine": dict(d["engine"])})
        fitted = engine_spec(d)
        self.assertAlmostEqual(fitted["power_kw"], bare["power_kw"],
                               delta=bare["power_kw"] * 0.02)

    def test_rsport_outperforms_stock(self):
        d12 = engine_spec(vs.get_def("2012_volvo_fh"))
        d20 = engine_spec(vs.get_def("2020_volvo_fh"))
        # Bigger engine + sport internals on both ends of the comparison.
        self.assertGreater(d20["power_kw"], d12["power_kw"])
        self.assertGreater(d20["redline_rpm"], 2000.0)


class TestTickIntegration(SimCase):
    def _write_tree(self, tmpdir, files):
        from pathlib import Path
        base = Path(tmpdir)
        for rel, text in files.items():
            p = base / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text, encoding="utf-8")
        return str(base)

    def _load_combo(self, tmp_p, tmp_v):
        vp.load_vehicle_parts(tmp_p, force=True)
        return vs.load_vehicle_defs(tmp_v, force=True)

    def test_undersized_starter_blocks_crank(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp_p, \
                tempfile.TemporaryDirectory() as tmp_v:
            parts = self._write_tree(tmp_p, {
                "acme/BigSix.xml": (
                    "<part id=\"BigSix\" type=\"engine\" manufacturer=\"acme\">"
                    "<engine displacement_cc=\"12000\" cylinders=\"6\" "
                    "compression_ratio=\"17.0\" fuel_type=\"diesel\" "
                    "boost_ratio=\"2.5\" /></part>"),
                "acme/WeakCrank.xml": (
                    "<part id=\"WeakCrank\" type=\"starter\" "
                    "manufacturer=\"acme\">"
                    "<starter cranking_kw=\"2.0\" /></part>"),
            })
            vehs = self._write_tree(tmp_v, {
                "demo/demo.xml": (
                    "<vehicle id=\"demo\">"
                    "<engine part=\"acme/BigSix\" />"
                    "<starter part=\"acme/WeakCrank\" />"
                    "<fuel capacity_l=\"400\" type=\"diesel\" />"
                    "</vehicle>"),
            })
            try:
                self._load_combo(parts, vehs)
                iid = vs.spawn("demo")["vehicle"]["instance_id"]
                res = vs.start_engine(iid)
                self.assertEqual(res["status"], "error")
                self.assertIn("starter", res["message"].lower())
                self.assertFalse(vs.get_vehicle(iid)["engine_on"])
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()

    def test_no_starter_block_still_cranks(self):
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        # Sanity: the stock-starter assertion above aside, a vehicle with
        # no starter block at all uses the built-in (covered by every
        # other start_engine test in the suite).
        vs.despawn(iid)
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            vehs = Path(tmp) / "demo"
            vehs.mkdir()
            (vehs / "demo.xml").write_text(
                "<vehicle id=\"demo\">"
                "<engine displacement_cc=\"2000\" cylinders=\"4\" "
                "compression_ratio=\"10.5\" fuel_type=\"petrol\" />"
                "<fuel capacity_l=\"50\" type=\"petrol\" /></vehicle>",
                encoding="utf-8")
            try:
                vs.load_vehicle_defs(str(Path(tmp)), force=True)
                iid2 = vs.spawn("demo")["vehicle"]["instance_id"]
                self.assertEqual(vs.start_engine(iid2)["status"], "success")
            finally:
                vs._reset_for_tests()

    def test_overheat_cooks_engine_and_shouts(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp_p, \
                tempfile.TemporaryDirectory() as tmp_v:
            parts = self._write_tree(tmp_p, {
                "acme/BigSix.xml": (
                    "<part id=\"BigSix\" type=\"engine\" manufacturer=\"acme\">"
                    "<engine displacement_cc=\"12000\" cylinders=\"6\" "
                    "compression_ratio=\"17.0\" fuel_type=\"diesel\" "
                    "boost_ratio=\"2.5\" /></part>"),
                "acme/TinyRad.xml": (
                    "<part id=\"TinyRad\" type=\"radiator\" "
                    "manufacturer=\"acme\">"
                    "<radiator rejection_kw=\"10\" coolant_l=\"10\" /></part>"),
            })
            vehs = self._write_tree(tmp_v, {
                "demo/demo.xml": (
                    "<vehicle id=\"demo\">"
                    "<engine part=\"acme/BigSix\" />"
                    "<radiator part=\"acme/TinyRad\" />"
                    "<fuel capacity_l=\"400\" type=\"diesel\" />"
                    "</vehicle>"),
            })
            try:
                self._load_combo(parts, vehs)
                iid = vs.spawn("demo")["vehicle"]["instance_id"]
                self.assertEqual(vs.start_engine(iid)["status"], "success")
                vs.set_input(iid, throttle=1.0)
                vs.tick(120.0)
                v = vs.get_vehicle(iid)
                self.assertEqual(v["coolant_state"], "overheat")
                self.assertGreater(v["damage"].get("engine", 0.0), 0.0)
                self.assertEqual(len(self.events("vehicle.overheated")), 1)
            finally:
                vp._reset_for_tests()
                vs._reset_for_tests()

    def test_stock_cooling_survives_full_chat(self):
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        vs.start_engine(iid)
        vs.set_input(iid, throttle=1.0)
        vs.tick(600.0)
        v = vs.get_vehicle(iid)
        self.assertIn(v["coolant_state"], ("ok", "warm"))
        self.assertGreater(v["coolant_temp_c"], 15.0)  # it did warm up
        self.assertEqual(len(self.events("vehicle.overheated")), 0)

    def test_view_reports_rpm_and_source(self):
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        v = vs.get_vehicle(iid)
        self.assertEqual(v["rpm"], 0.0)  # engine off
        self.assertEqual(v["engine_source"], "sim")
        vs.start_engine(iid)
        vs.set_input(iid, throttle=1.0)
        v = vs.get_vehicle(iid)
        self.assertGreater(v["rpm"], v["idle_rpm"])
        self.assertLessEqual(v["rpm"], v["redline_rpm"])

    def test_engine_info_command(self):
        res = execute("vehicle.engine_info", def_id="2012_volvo_fh")
        self.assertEqual(res["status"], "success")
        eng = res["engine"]
        self.assertAlmostEqual(eng["power_kw"], 376.5, delta=3.0)
        self.assertEqual(len(eng["curve"]), 12)
        self.assertEqual(eng["fitted_sub_parts"]["crankshaft"],
                         "volvo/cr_fh_stock")
        self.assertTrue(eng["starter"]["ok"])
        iid = vs.spawn("2012_volvo_fh")["vehicle"]["instance_id"]
        live = execute("vehicle.engine_info", instance_id=iid)
        self.assertEqual(live["engine"]["live"]["instance_id"], iid)
        bad = execute("vehicle.engine_info")
        self.assertEqual(bad["status"], "error")


if __name__ == "__main__":
    unittest.main()
