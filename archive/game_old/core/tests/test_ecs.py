"""Tests for the MTT ECS (game/core/ecs). Standalone — no legacy systems touched."""

import unittest

from game.core.ecs import (
    Health,
    Name,
    Position,
    System,
    Tags,
    Velocity,
    World,
    get_default_world,
    reset_default_world,
    resolve_archetype,
    resolve_prefab,
    spawn_archetype,
    spawn_prefab,
)
from game.core.ecs import prefabs as prefab_mod
from game.core.ecs.component import (
    component_from_dict,
    component_to_dict,
    get_component_type,
)


class TestWorldCrud(unittest.TestCase):
    def setUp(self):
        self.world = World()

    def test_create_and_has(self):
        e1 = self.world.create_entity()
        e2 = self.world.create_entity()
        self.assertNotEqual(e1, e2)
        self.assertTrue(self.world.has_entity(e1))
        self.assertFalse(self.world.has_entity(9999))
        self.assertEqual(self.world.entity_count, 2)

    def test_destroy_removes_components(self):
        eid = self.world.create_entity()
        self.world.add_component(eid, Position(x=1, y=2, z=3))
        self.assertTrue(self.world.destroy_entity(eid))
        self.assertFalse(self.world.has_entity(eid))
        self.assertIsNone(self.world.get_component(eid, Position))
        self.assertFalse(self.world.destroy_entity(eid))

    def test_add_get_remove_component(self):
        eid = self.world.create_entity()
        self.world.add_component(eid, Health(current=50, maximum=100))
        comp = self.world.get_component(eid, Health)
        self.assertEqual(comp.current, 50)
        self.assertTrue(self.world.has_component(eid, Health))
        self.assertTrue(self.world.has_component(eid, "Health"))  # string form
        self.assertTrue(self.world.remove_component(eid, Health))
        self.assertFalse(self.world.has_component(eid, Health))
        self.assertFalse(self.world.remove_component(eid, Health))

    def test_add_to_missing_entity_raises(self):
        with self.assertRaises(KeyError):
            self.world.add_component(9999, Position())

    def test_get_entity_components(self):
        eid = self.world.create_entity()
        self.world.add_component(eid, Position(x=1, y=0, z=0))
        self.world.add_component(eid, Name(value="Bob"))
        comps = self.world.get_entity_components(eid)
        self.assertIn("Position", comps)
        self.assertIn("Name", comps)
        self.assertEqual(self.world.get_entity_components(9999), {})


class TestQueries(unittest.TestCase):
    def setUp(self):
        self.world = World()
        self.e1 = self.world.create_entity()
        self.world.add_component(self.e1, Position(x=0, y=0, z=0))
        self.world.add_component(self.e1, Velocity(x=1, y=0, z=0))
        self.e2 = self.world.create_entity()
        self.world.add_component(self.e2, Position(x=5, y=0, z=0))

    def test_query_all_match(self):
        hits = self.world.query(Position)
        self.assertEqual({e for e, _ in hits}, {self.e1, self.e2})

    def test_query_multi_requires_all(self):
        hits = self.world.query(Position, Velocity)
        self.assertEqual(len(hits), 1)
        self.assertEqual(hits[0][0], self.e1)
        pos, vel = hits[0][1]
        self.assertIsInstance(pos, Position)
        self.assertIsInstance(vel, Velocity)

    def test_query_by_string_names(self):
        hits = self.world.query_by_name("Position", "Velocity")
        self.assertEqual([e for e, _ in hits], [self.e1])

    def test_query_entities(self):
        self.assertEqual(self.world.query_entities(Position, Velocity), [self.e1])

    def test_query_no_match(self):
        self.assertEqual(self.world.query(Health), [])


class TestSystems(unittest.TestCase):
    def test_system_update_and_priority(self):
        order = []

        class First(System):
            priority = 1
            def update(self, world, dt=0.0):
                order.append("first")

        class Second(System):
            priority = 2
            def update(self, world, dt=0.0):
                order.append("second")

        world = World()
        world.add_system(Second())
        world.add_system(First())  # added out of order on purpose
        world.update(0.016)
        self.assertEqual(order, ["first", "second"])

    def test_movement_system_moves_entities(self):
        class Movement(System):
            required = ("Position", "Velocity")
            def update(self, world, dt=0.0):
                for _eid, (pos, vel) in world.query_by_name(*self.required):
                    pos.x += vel.x * dt
                    pos.y += vel.y * dt
                    pos.z += vel.z * dt

        world = World()
        eid = world.create_entity()
        world.add_component(eid, Position(x=0, y=0, z=0))
        world.add_component(eid, Velocity(x=2, y=0, z=0))
        world.add_system(Movement())
        world.update(1.5)
        self.assertAlmostEqual(world.get_component(eid, Position).x, 3.0)

    def test_failing_system_does_not_kill_tick(self):
        ran = []

        class Bad(System):
            def update(self, world, dt=0.0):
                raise RuntimeError("boom")

        class Good(System):
            priority = 99
            def update(self, world, dt=0.0):
                ran.append(True)

        world = World()
        world.add_system(Bad())
        world.add_system(Good())
        world.update(0.0)  # should not raise
        self.assertEqual(ran, [True])

    def test_disabled_system_skipped(self):
        ran = []

        class Maybe(System):
            enabled = False
            def update(self, world, dt=0.0):
                ran.append(True)

        world = World()
        world.add_system(Maybe())
        world.update(0.0)
        self.assertEqual(ran, [])


class TestPrefabs(unittest.TestCase):
    def setUp(self):
        prefab_mod.clear_cache()
        self.world = World()

    def test_lists_populated(self):
        self.assertIn("bob", prefab_mod.list_prefabs())
        self.assertIn("actor", prefab_mod.list_archetypes())

    def test_archetype_inheritance(self):
        merged = resolve_archetype("townsfolk")
        # From actor parent + own overrides.
        self.assertIn("Position", merged)
        self.assertIn("Health", merged)
        self.assertEqual(merged["Name"]["value"], "Villager")
        self.assertIn("npc", merged["Tags"]["tags"])

    def test_multi_level_archetype_chain(self):
        merged = resolve_archetype("merchant")
        self.assertEqual(merged["Name"]["value"], "Merchant")
        self.assertEqual(merged["Health"]["current"], 80)
        self.assertIn("merchant", merged["Tags"]["tags"])
        # Position still inherited from actor through townsfolk.
        self.assertIn("Position", merged)

    def test_prefab_archetype_plus_own_overrides(self):
        merged = resolve_prefab("bob")
        self.assertEqual(merged["Name"]["value"], "Bob")
        self.assertEqual(merged["Position"]["x"], 10)
        self.assertIn("Health", merged)

    def test_prefab_to_prefab_inheritance(self):
        merged = resolve_prefab("bob_hurt")
        self.assertEqual(merged["Name"]["value"], "Bob")  # from bob
        self.assertEqual(merged["Health"]["current"], 40)  # overridden
        self.assertEqual(merged["Health"]["maximum"], 100)  # preserved

    def test_spawn_prefab(self):
        eid = spawn_prefab(self.world, "bob")
        self.assertEqual(self.world.get_component(eid, Name).value, "Bob")
        self.assertAlmostEqual(self.world.get_component(eid, Position).x, 10.0)
        self.assertEqual(self.world.get_component(eid, Health).current, 100)

    def test_spawn_prefab_with_overrides(self):
        eid = spawn_prefab(self.world, "bob", overrides={"Position": {"x": 99.0}})
        self.assertAlmostEqual(self.world.get_component(eid, Position).x, 99.0)
        self.assertEqual(self.world.get_component(eid, Name).value, "Bob")

    def test_spawn_archetype(self):
        eid = spawn_archetype(self.world, "merchant")
        self.assertEqual(self.world.get_component(eid, Name).value, "Merchant")
        self.assertIn("merchant", self.world.get_component(eid, Tags).tags)

    def test_unknown_prefab_raises(self):
        with self.assertRaises(ValueError):
            spawn_prefab(self.world, "no_such_prefab")


class TestSaveLoad(unittest.TestCase):
    def test_roundtrip(self):
        world = World()
        eid = world.create_entity()
        world.add_component(eid, Position(x=1.5, y=2.5, z=3.5))
        world.add_component(eid, Name(value="Saver"))
        snapshot = world.to_dict()

        world2 = World()
        world2.from_dict(snapshot)
        self.assertTrue(world2.has_entity(eid))
        pos = world2.get_component(eid, Position)
        self.assertAlmostEqual(pos.x, 1.5)
        self.assertEqual(world2.get_component(eid, Name).value, "Saver")
        # Id counter continues past restored entities.
        e_new = world2.create_entity()
        self.assertGreater(e_new, eid)

    def test_load_unknown_component_skipped(self):
        world = World()
        world.from_dict({
            "next_id": 5,
            "entities": {
                "2": {
                    "Position": {"x": 1.0, "y": 0.0, "z": 0.0},
                    "NopeNotReal": {"foo": 1},
                }
            },
        })
        self.assertTrue(world.has_entity(2))
        self.assertIsNotNone(world.get_component(2, Position))
        self.assertEqual(world.get_entity_components(2).get("NopeNotReal"), None)

    def test_save_registry_provider_roundtrip(self):
        from game.core.systems import save_manager
        import tempfile, os

        reset_default_world()
        try:
            world = get_default_world()
            eid = spawn_prefab(world, "crate")
            with tempfile.TemporaryDirectory() as tmp:
                save_manager.save_game("ecs_test", directory=tmp)
                # Wipe and restore.
                reset_default_world()
                self.assertEqual(get_default_world().entity_count, 0)
                self.assertTrue(save_manager.load_game("ecs_test", directory=tmp))
                restored = get_default_world()
                self.assertEqual(restored.get_component(eid, Name).value, "Wooden crate")
        finally:
            reset_default_world()


class TestComponents(unittest.TestCase):
    def test_registry_has_builtins(self):
        for name in ("Position", "Velocity", "Health", "Name", "Tags", "Description"):
            self.assertIsNotNone(get_component_type(name))

    def test_dict_roundtrip(self):
        original = Health(current=33, maximum=100)
        data = component_to_dict(original)
        rebuilt = component_from_dict("Health", data)
        self.assertEqual((rebuilt.current, rebuilt.maximum), (33, 100))

    def test_unknown_type_raises(self):
        with self.assertRaises(ValueError):
            component_from_dict("NopeNotReal", {})


class TestCommands(unittest.TestCase):
    def setUp(self):
        reset_default_world()

    def tearDown(self):
        reset_default_world()

    def test_ecs_commands_via_registry(self):
        from game.core.command_registry import execute

        res = execute("ecs.spawn")
        self.assertEqual(res["status"], "success")
        eid = res["result"]

        res = execute("ecs.add_component", entity_id=eid, type="Name", fields={"value": "Cmd"})
        self.assertEqual(res["status"], "success")

        res = execute("ecs.get", entity_id=eid)
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["result"]["Name"]["value"], "Cmd")

        res = execute("ecs.query", types=["Name"])
        self.assertEqual(res["status"], "success")
        self.assertIn(eid, res["result"])

        res = execute("ecs.spawn_prefab", prefab="bob")
        self.assertEqual(res["status"], "success")

        res = execute("ecs.prefabs")
        self.assertEqual(res["status"], "success")
        self.assertIn("bob", res["result"]["prefabs"])

        res = execute("ecs.remove_component", entity_id=eid, type="Name")
        self.assertEqual(res["status"], "success")

        res = execute("ecs.destroy", entity_id=eid)
        self.assertEqual(res["status"], "success")
        self.assertTrue(res["result"])


if __name__ == "__main__":
    unittest.main()
