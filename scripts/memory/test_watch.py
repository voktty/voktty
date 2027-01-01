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

        def wake(candidate):
            return route(event, mode="wake", now=15, grant=candidate,
                         observed_grant=candidate, runtime=runtime)

        for candidate in (None, replace(target, transport="ssh:2"),
                          replace(target, coordinator="other"), replace(target, session="new")):
            runtime.target = candidate
            self.assertIsNone(wake(grant))
        runtime.target = target
        for invalid in (replace(grant, expires=15), replace(grant, turns=0),
                        replace(grant, cost_micros=0)):
            self.assertIsNone(wake(invalid))
        runtime.stopped = True
        self.assertIsNone(wake(grant))
        self.assertFalse(runtime.actions)
        runtime.stopped = False
        self.assertEqual(wake(grant), "a" * 64)
        self.assertIsNone(wake(grant))
        self.assertEqual(len(runtime.actions), 1)

    def test_cli_event_kinds(self):
        target = Target("project", "local", "session", "leader")
        runtime = Adapter(target)
        grant = Grant(target, "period", 10, 20, 4, 100)
        eligible = ("messages", "resolved", "test", "handoff")
        passive = ("approval", "compaction", "message", "unblocked", "verdict", "branch", "resource")
        for index, kind in enumerate(eligible + passive):
            event = {"id": f"{index:064x}", "kind": kind}
            result = route([None, event], mode="wake", now=15, grant=grant,
                           observed_grant=grant, runtime=runtime)
            self.assertEqual(result, event["id"] if kind in eligible else None, kind)
        self.assertEqual(len(runtime.actions), 4)

    def test_poll_cannot_be_reassigned_to_a_new_grant(self):
        target = Target("project", "ssh:1", "session", "leader")
        runtime = Adapter(target)
        grant = Grant(target, "period", 10, 20, 1, 100)
        items = [{"id": "a" * 64, "kind": "messages", "grant": grant}]
        for old in (None, replace(grant, period="old"), replace(grant, cost_micros=50),
                    replace(grant, target=replace(target, session="other")),
                    replace(grant, target=replace(target, project="other"))):
            self.assertIsNone(route(items, mode="wake", now=15, grant=grant,
                                    observed_grant=old, runtime=runtime))
        self.assertFalse(runtime.actions)
