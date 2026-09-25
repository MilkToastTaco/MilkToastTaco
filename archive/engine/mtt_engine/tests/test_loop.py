"""Engine Phase 0 headless tests — Null providers, no window, no Rust."""

import unittest

from engine.mtt_engine.loop import Engine, reset_engine
from engine.mtt_engine.physics_py import move_pos, step_speed
from engine.mtt_engine.providers import NullInput, NullRenderer
from engine.mtt_engine.scene import build_snapshot


class TestPhysicsPy(unittest.TestCase):
    """Reference math behaves (mirrors vehicle_physics v1)."""

    def test_step_speed_accelerates_and_caps(self):
        v = step_speed(0.0, 1.0, 0.0, 5.0, 10.0, 1.0)
        self.assertGreater(v, 0.0)
        self.assertLessEqual(v, 10.0)

    def test_step_speed_brake_and_coast(self):
        self.assertEqual(step_speed(10.0, 0.0, 1.0, 5.0, 40.0, 10.0), 0.0)
        v = step_speed(5.0, 0.0, 0.0, 5.0, 40.0, 1.0)
        self.assertLess(v, 5.0)

    def test_move_pos_heading(self):
        x, y, z = move_pos((0.0, 0.0, 0.0), 0.0, 10.0)
        self.assertAlmostEqual(x, 10.0)
        self.assertAlmostEqual(y, 0.0)
        self.assertAlmostEqual(z, 0.0)


class TestEngineLoop(unittest.TestCase):
    """Headless Engine: tick -> snapshot -> diff -> save shape."""

    def test_tick_empty_world(self):
        eng = Engine(renderer=NullRenderer(), input=NullInput())
        diff = eng.tick()
        self.assertEqual(diff["tick"], 1)
        self.assertEqual(eng.status()["tick"], 1)

    def test_spawn_tick_snapshot(self):
        from game.core.ecs.world import World
        from game.core.ecs.components import Position

        world = World()
        eid = world.create_entity()
        world.add_component(eid, Position(x=1.0, y=2.0, z=3.0))
        eng = Engine(renderer=NullRenderer(), input=NullInput(), world=world)
        diff = eng.tick()
        self.assertEqual(len(diff["changed"]), 1)
        self.assertEqual(diff["changed"][0]["pos"], [1.0, 2.0, 3.0])
        snap = build_snapshot(world)
        self.assertEqual(snap["entities"][0]["id"], eid)

    def test_pause_and_timescale(self):
        eng = Engine(renderer=NullRenderer(), input=NullInput())
        eng.pause()
        eng.tick()
        self.assertEqual(eng.status()["tick"], 0)  # paused: no advance
        eng.resume()
        eng.set_timescale(2.0)
        eng.tick()
        self.assertEqual(eng.status()["timescale"], 2.0)

    def test_save_roundtrip(self):
        eng = Engine(renderer=NullRenderer(), input=NullInput())
        eng.run(3)
        data = eng.to_dict()
        eng2 = Engine(renderer=NullRenderer(), input=NullInput())
        eng2.from_dict(data)
        self.assertEqual(eng2.status()["tick"], 3)

    def test_commands_execute(self):
        reset_engine()
        from game.core.command_registry import execute
        out = execute("engine.status")
        self.assertEqual(out["status"], "success")
        out = execute("engine.tick", steps=2)
        self.assertEqual(out["status"], "success")
        out = execute("world.list")
        self.assertEqual(out["status"], "success")


if __name__ == "__main__":
    unittest.main()
