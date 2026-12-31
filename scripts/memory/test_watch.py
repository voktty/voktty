from dataclasses import replace
import unittest

from watch import Grant, Target, route


class Adapter:
    def __init__(self, target):
        self.target = target
        self.actions = set()
        self.stopped = False

    def idle_target(self):
        return self.target

    def submit_once(self, grant, event_id):
        key = (grant.target, grant.period, event_id)
        if self.stopped or key in self.actions or self.target != grant.target:
            return False
        self.actions.add(key)
        return True


class RoutingTests(unittest.TestCase):
    def test_requires_an_idle_bound_runtime_and_a_live_grant(self):
        target = Target("project", "ssh:1", "session", "leader")
        runtime = Adapter(target)
        grant = Grant(target, "period", 10, 20, 1, 100)
        event = [{"id": "a" * 64, "kind": "handoff"}]
        self.assertIsNone(route(event, now=15))
        self.assertEqual(route(event, now=15, mode="notice"), "a" * 64)
        self.assertIsNone(route(event, now=15, mode="wake"))
        for candidate in (None, replace(target, transport="ssh:2"),
                          replace(target, coordinator="other"), replace(target, session="new")):
            runtime.target = candidate
            self.assertIsNone(route(event, mode="wake", now=15, grant=grant, runtime=runtime))
        runtime.target = target
        for invalid in (replace(grant, expires=15), replace(grant, turns=0),
                        replace(grant, cost_micros=0)):
            self.assertIsNone(route(event, mode="wake", now=15, grant=invalid, runtime=runtime))
        runtime.stopped = True
        self.assertIsNone(route(event, mode="wake", now=15, grant=grant, runtime=runtime))
        self.assertFalse(runtime.actions)
        runtime.stopped = False
        self.assertEqual(route(event, mode="wake", now=15, grant=grant, runtime=runtime), "a" * 64)
        self.assertIsNone(route(event, mode="wake", now=15, grant=grant, runtime=runtime))
        self.assertEqual(len(runtime.actions), 1)
