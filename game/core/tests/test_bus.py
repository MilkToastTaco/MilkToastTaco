"""Tests for the MTT Central Command Bus (game/core/bus). Standalone module."""

import unittest

import game.core.bus as bus
from game.core.bus import (
    attach_world,
    drain,
    emit,
    get_sticky,
    history,
    listener_count,
    post,
    queue_size,
    replay,
    subscribe,
    unsubscribe,
    validate,
)


class BusTestCase(unittest.TestCase):
    """Base: clean bus state before/after each test (defs cache kept)."""

    def setUp(self):
        bus._reset_for_tests()

    def tearDown(self):
        bus._reset_for_tests()


class TestCorePubSub(BusTestCase):
    def test_emit_delivers_to_exact_subscriber(self):
        seen = []
        subscribe("player.move", lambda e: seen.append(e))
        event = emit("player.move", {"player_id": 1})
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0].topic, "player.move")
        self.assertEqual(seen[0].payload["player_id"], 1)
        self.assertEqual(event.event_id, seen[0].event_id)

    def test_no_listeners_still_returns_event(self):
        event = emit("nothing.listening", {"x": 1})
        self.assertEqual(event.topic, "nothing.listening")

    def test_topics_case_insensitive(self):
        seen = []
        subscribe("Player.Move", lambda e: seen.append(e))
        emit("player.MOVE", {})
        self.assertEqual(len(seen), 1)

    def test_bad_topic_raises(self):
        with self.assertRaises(ValueError):
            emit("")
        with self.assertRaises(ValueError):
            subscribe("  ", lambda e: None)
        with self.assertRaises(ValueError):
            subscribe("ok.topic", None)

    def test_unsubscribe_handle(self):
        seen = []
        unsub = subscribe("a.b", lambda e: seen.append(e))
        emit("a.b", {})
        unsub()
        emit("a.b", {})
        self.assertEqual(len(seen), 1)

    def test_unsubscribe_by_callback(self):
        seen = []

        def _cb(event):
            seen.append(event)

        subscribe("a.b", _cb)
        subscribe("a.c", _cb)
        self.assertTrue(unsubscribe(_cb))
        emit("a.b", {})
        emit("a.c", {})
        self.assertEqual(seen, [])
        self.assertFalse(unsubscribe(_cb))

    def test_bad_listener_does_not_crash_emit(self):
        seen = []

        def _bad(event):
            raise RuntimeError("boom")

        subscribe("x.y", _bad)
        subscribe("x.y", lambda e: seen.append(e))
        event = emit("x.y", {})  # must not raise
        self.assertEqual(len(seen), 1)
        self.assertEqual(event.topic, "x.y")

    def test_listener_count(self):
        subscribe("a.b", lambda e: None)
        subscribe("a.*", lambda e: None)
        self.assertEqual(listener_count(), 2)
        self.assertEqual(listener_count("a.b"), 2)  # both patterns match
        self.assertEqual(listener_count("zzz"), 0)


class TestWildcards(BusTestCase):
    def test_star_matches_one_segment(self):
        seen = []
        subscribe("player.*", lambda e: seen.append(e.topic))
        emit("player.move", {})
        emit("player.move.fast", {})
        self.assertEqual(seen, ["player.move"])

    def test_double_star_matches_remainder(self):
        seen = []
        subscribe("player.**", lambda e: seen.append(e.topic))
        emit("player.move", {})
        emit("player.move.fast", {})
        emit("other.thing", {})
        self.assertEqual(seen, ["player.move", "player.move.fast"])

    def test_global_double_star(self):
        seen = []
        subscribe("**", lambda e: seen.append(e.topic))
        emit("a", {})
        emit("a.b.c", {})
        self.assertEqual(seen, ["a", "a.b.c"])

    def test_exact_does_not_overmatch(self):
        seen = []
        subscribe("player.move", lambda e: seen.append(e))
        emit("player.move.fast", {})
        self.assertEqual(seen, [])


class TestPriorities(BusTestCase):
    def test_higher_priority_runs_first(self):
        order = []
        subscribe("t.e", lambda e: order.append("low"), priority=0)
        subscribe("t.e", lambda e: order.append("high"), priority=10)
        subscribe("t.e", lambda e: order.append("mid"), priority=5)
        emit("t.e", {})
        self.assertEqual(order, ["high", "mid", "low"])

    def test_tie_keeps_subscribe_order(self):
        order = []
        subscribe("t.e", lambda e: order.append("first"), priority=1)
        subscribe("t.e", lambda e: order.append("second"), priority=1)
        emit("t.e", {})
        self.assertEqual(order, ["first", "second"])


class TestQueue(BusTestCase):
    def test_post_defers_until_drain(self):
        seen = []
        subscribe("q.e", lambda e: seen.append(e))
        post("q.e", {"n": 1})
        post("q.e", {"n": 2})
        self.assertEqual(seen, [])
        self.assertEqual(queue_size(), 2)
        self.assertEqual(drain(), 2)
        self.assertEqual([e.payload["n"] for e in seen], [1, 2])
        self.assertEqual(queue_size(), 0)

    def test_drain_limit(self):
        seen = []
        subscribe("q.e", lambda e: seen.append(e))
        post("q.e", {"n": 1})
        post("q.e", {"n": 2})
        self.assertEqual(drain(limit=1), 1)
        self.assertEqual(len(seen), 1)
        self.assertEqual(queue_size(), 1)

    def test_posts_during_drain_wait_for_next(self):
        def _repost(event):
            if event.payload.get("n") == 1:
                post("q.e", {"n": 2})

        subscribe("q.e", _repost)
        post("q.e", {"n": 1})
        self.assertEqual(drain(), 1)  # reposted event stays queued
        self.assertEqual(queue_size(), 1)
        self.assertEqual(drain(), 1)

    def test_drain_empty_is_zero(self):
        self.assertEqual(drain(), 0)


class TestSticky(BusTestCase):
    def test_late_subscriber_catch_up(self):
        emit("game.state", {"tick": 7}, sticky=True)
        seen = []
        subscribe("game.state", lambda e: seen.append(e), receive_sticky=True)
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0].payload["tick"], 7)

    def test_no_catch_up_by_default(self):
        emit("game.state", {"tick": 7}, sticky=True)
        seen = []
        subscribe("game.state", lambda e: seen.append(e))
        self.assertEqual(seen, [])

    def test_wildcard_catch_up(self):
        emit("game.a", {"v": 1}, sticky=True)
        emit("game.b", {"v": 2}, sticky=True)
        seen = []
        subscribe("game.**", lambda e: seen.append(e.topic), receive_sticky=True)
        self.assertEqual(sorted(seen), ["game.a", "game.b"])

    def test_get_and_clear_sticky(self):
        emit("s.t", {"v": 1}, sticky=True)
        got = get_sticky("s.t")
        self.assertIsNotNone(got)
        self.assertEqual(got["payload"], {"v": 1})
        self.assertIsNone(get_sticky("s.missing"))
        self.assertEqual(bus.clear_sticky("s.t"), 1)
        self.assertIsNone(get_sticky("s.t"))
        emit("s.a", {}, sticky=True)
        emit("s.b", {}, sticky=True)
        self.assertEqual(bus.clear_sticky(), 2)


class TestHistoryReplay(BusTestCase):
    def test_history_query(self):
        emit("h.a", {"n": 1})
        emit("h.b", {"n": 2})
        emit("h.a", {"n": 3})
        got = history("h.a")
        self.assertEqual([e["payload"]["n"] for e in got], [1, 3])
        self.assertTrue(all(e["topic"] == "h.a" for e in got))

    def test_history_since_id_and_limit(self):
        e1 = emit("h.x", {})
        emit("h.x", {})
        got = history("h.x", since_id=e1.event_id)
        self.assertEqual(len(got), 1)
        got = history("h.x", limit=1)
        self.assertEqual(len(got), 1)

    def test_replay_redelivers_without_growing_history(self):
        seen = []
        emit("r.a", {"n": 1})
        before = len(history("**", limit=500))
        subscribe("r.a", lambda e: seen.append(e))
        self.assertEqual(replay("r.a"), 1)
        self.assertEqual(len(seen), 1)
        self.assertTrue(seen[0].replay)
        self.assertEqual(len(history("**", limit=500)), before)  # no growth

    def test_clear_history(self):
        emit("c.a", {})
        self.assertGreater(bus.clear_history(), 0)
        self.assertEqual(history(), [])


class TestXmlDefs(BusTestCase):
    def test_known_topics_loaded(self):
        topics = bus.list_event_topics()
        for expected in ("player.move", "ecs.entity_created", "ecs.tick", "game.tick"):
            self.assertIn(expected, topics)

    def test_get_event_def(self):
        defn = bus.get_event_def("player.move")
        self.assertIsNotNone(defn)
        self.assertEqual(defn["topic"], "player.move")
        names = {f["name"] for f in defn["fields"]}
        self.assertIn("player_id", names)
        self.assertIsNone(bus.get_event_def("no.such.topic"))

    def test_validate_ok(self):
        ok, errors = validate("player.move", {"player_id": 1, "pos": [0, 0, 0]})
        self.assertTrue(ok)
        self.assertEqual(errors, [])

    def test_validate_missing_required(self):
        ok, errors = validate("player.move", {"player_id": 1})
        self.assertFalse(ok)
        self.assertTrue(any("pos" in e for e in errors))

    def test_validate_bad_type(self):
        ok, errors = validate("player.move", {"player_id": "one", "pos": []})
        self.assertFalse(ok)
        self.assertTrue(any("player_id" in e for e in errors))

    def test_validate_unknown_topic_passes(self):
        ok, errors = validate("custom.whatever", {"anything": object()})
        self.assertTrue(ok)
        self.assertEqual(errors, [])

    def test_emit_still_delivers_on_mismatch(self):
        seen = []
        subscribe("player.move", lambda e: seen.append(e))
        emit("player.move", {"wrong": 1})  # warns, still delivers
        self.assertEqual(len(seen), 1)


class TestEcsHook(BusTestCase):
    def test_attach_emits_create_destroy(self):
        from game.core.ecs import World

        world = World()
        detach = attach_world(world)
        try:
            created, destroyed = [], []
            subscribe("ecs.entity_created", lambda e: created.append(e.payload["entity_id"]))
            subscribe("ecs.entity_destroyed", lambda e: destroyed.append(e.payload["entity_id"]))
            eid = world.create_entity()
            self.assertEqual(created, [eid])
            self.assertTrue(world.destroy_entity(eid))
            self.assertEqual(destroyed, [eid])
        finally:
            detach()

    def test_detach_restores_quiet_world(self):
        from game.core.ecs import World

        world = World()
        detach = attach_world(world)
        detach()
        seen = []
        subscribe("ecs.**", lambda e: seen.append(e))
        eid = world.create_entity()
        world.destroy_entity(eid)
        self.assertEqual(seen, [])

    def test_component_events_opt_in(self):
        from game.core.ecs import Position, World

        world = World()
        detach = attach_world(world, emit_components=True)
        try:
            seen = []
            subscribe("ecs.component_added", lambda e: seen.append(e.payload))
            eid = world.create_entity()
            world.add_component(eid, Position(x=1, y=2, z=3))
            self.assertEqual(seen[-1], {"entity_id": eid, "type": "Position"})
        finally:
            detach()

    def test_tick_system(self):
        from game.core.ecs import World
        from game.core.bus import WorldBusSystem

        world = World()
        ticks = []
        subscribe("ecs.tick", lambda e: ticks.append(e.payload["dt"]))
        world.add_system(WorldBusSystem())
        world.update(0.016)
        self.assertEqual(len(ticks), 1)
        self.assertAlmostEqual(ticks[0], 0.016)


class TestOutputBridge(BusTestCase):
    def test_bridge_forwards_to_output(self):
        from game.core import output as out

        out._reset_for_tests()
        try:
            disable = bus.enable_output_bridge("bridge.**")
            try:
                emit("bridge.test", {"hello": "world"})
                msgs = out.get_messages()
                self.assertTrue(any("bridge.test" in m["message"] for m in msgs))
            finally:
                disable()
        finally:
            out._reset_for_tests()
        self.assertEqual(bus.disable_output_bridge(), 0)


class TestBusCommands(BusTestCase):
    def test_commands_via_registry(self):
        from game.core.command_registry import execute

        res = execute("bus.emit", topic="cmd.ping", payload={"n": 1})
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["result"]["topic"], "cmd.ping")

        res = execute("bus.post", topic="cmd.queued", payload={})
        self.assertEqual(res["status"], "success")
        self.assertEqual(queue_size(), 1)

        res = execute("bus.drain")
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["result"], 1)

        res = execute("bus.history", pattern="cmd.**", limit=10)
        self.assertEqual(res["status"], "success")
        self.assertGreaterEqual(len(res["result"]), 2)

        res = execute("bus.topics")
        self.assertEqual(res["status"], "success")
        self.assertIn("events", res["result"])
        self.assertIn("subscriptions", res["result"])

        res = execute("bus.emit", topic="cmd.stick", payload={})
        self.assertEqual(res["status"], "success")
        emit("cmd.stick", {}, sticky=True)  # sticky via direct API (command has no sticky flag)
        res = execute("bus.sticky", topic="cmd.stick")
        self.assertEqual(res["status"], "success")
        self.assertIsNotNone(res["result"])

        res = execute("bus.clear_queue")
        self.assertEqual(res["status"], "success")
        res = execute("bus.clear_sticky", topic="cmd.stick")
        self.assertEqual(res["status"], "success")
        self.assertEqual(res["result"], 1)


if __name__ == "__main__":
    unittest.main()
