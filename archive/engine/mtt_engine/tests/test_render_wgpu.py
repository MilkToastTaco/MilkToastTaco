"""Engine wgpu handoff tests — scene file write + headless --check."""

import json
import unittest
from pathlib import Path

from engine.mtt_engine import render_wgpu


class TestSceneFile(unittest.TestCase):
    """Python writes snapshots the Rust watcher can read."""

    def test_default_path_is_temp(self):
        self.assertTrue(render_wgpu.default_scene_path().endswith("mtt_scene.json"))

    def test_write_scene_file(self):
        from game.core.ecs.components import Position
        from game.core.ecs.world import World

        world = World()
        for i, xyz in enumerate([(1.0, 2.0, 3.0), (10.0, 0.0, 5.0)]):
            eid = world.create_entity()
            world.add_component(eid, Position(x=xyz[0], y=xyz[1], z=xyz[2]))
        dest = str(Path(__file__).resolve().parent / "tmp_scene.json")
        try:
            out = render_wgpu.write_scene_file(world, dest)
            self.assertEqual(out["status"], "success")
            self.assertEqual(out["entities"], 2)
            with open(dest, encoding="utf-8") as handle:
                data = json.load(handle)
            self.assertEqual(len(data["entities"]), 2)
            self.assertEqual(data["entities"][0]["pos"], [1.0, 2.0, 3.0])
        finally:
            try:
                Path(dest).unlink()
            except OSError:
                pass

    def test_check_missing_file_errors(self):
        out = render_wgpu.check_scene("C:/nope/definitely_not_here_mtt.json")
        self.assertEqual(out["status"], "error")

    def test_check_scene_binary(self):
        """End-to-end: Python snapshot -> Rust --check (needs built binary)."""
        if render_wgpu.cube_binary() is None:
            self.skipTest("mtt_cube not built")
        from game.core.ecs.components import Position
        from game.core.ecs.world import World

        world = World()
        eid = world.create_entity()
        world.add_component(eid, Position(x=1.0, y=2.0, z=3.0))
        dest = str(Path(__file__).resolve().parent / "tmp_check.json")
        try:
            render_wgpu.write_scene_file(world, dest)
            out = render_wgpu.check_scene(dest)
            self.assertEqual(out["status"], "success")
            self.assertIn("1 entit", out["output"])
        finally:
            try:
                Path(dest).unlink()
            except OSError:
                pass


if __name__ == "__main__":
    unittest.main()
