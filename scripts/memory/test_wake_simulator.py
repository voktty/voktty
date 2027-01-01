from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from wake_simulator import SimulatedRuntime
from watch import Grant, Target, route


class AdmissionTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.database = Path(directory.name) / "simulation.db"
        self.now = 12
        self.target = Target("project", "ssh:1", "session", "leader")
        self.grant = Grant(self.target, "period", 10, 20, 3, 100)

    def runtime(self):
        runtime = SimulatedRuntime(self.database, lambda: self.now)
        self.addCleanup(runtime.close)
        runtime.observe(self.target)
        return runtime

    def test_restart_preserves_deduplication_and_cost(self):
        first = self.runtime()
        self.assertTrue(first.authorize(self.grant, 45))
        items = [{"id": "a" * 64, "kind": "handoff"}]
        self.assertEqual(route(items, mode="wake", grant=self.grant, observed_grant=self.grant,
                               runtime=first, now=12), "a" * 64)
        self.assertIsNone(first.idle_target())
        first.close()
        second = self.runtime()
        self.assertFalse(second.submit_once(self.grant, "b" * 64))
        self.assertFalse(second.authorize(replace(self.grant, turns=4), 45))
        self.assertFalse(second.authorize(self.grant, 30))
        self.assertTrue(second.authorize(self.grant, 45))
        self.assertFalse(second.submit_once(self.grant, "a" * 64))
        self.assertTrue(second.submit_once(self.grant, "b" * 64))
        second.observe(self.target)
        self.assertFalse(second.submit_once(self.grant, "c" * 64))

    def test_poll_cannot_cross_reconnection_with_identical_terms(self):
        worker = self.runtime()
        items = [{"id": "a" * 64, "kind": "handoff"}]
        self.assertIsNone(worker.poll_once(lambda: self.fail("unexpected poll")))
        self.assertEqual(worker.poll_once(lambda: items, mode="notice"), "a" * 64)
        self.assertTrue(worker.authorize(self.grant, 10))

        def reconnect():
            worker.observe(None)
            worker.observe(self.target)
            self.assertTrue(worker.authorize(self.grant, 10))
            return items

        self.assertIsNone(worker.poll_once(reconnect, mode="wake"))
        self.assertEqual(worker.poll_once(lambda: items, mode="wake"), "a" * 64)

    def test_failed_charge_rolls_back_event(self):
        worker = self.runtime()
        self.assertTrue(worker.authorize(self.grant, 100))
        db = sqlite3.connect(self.database)
        self.addCleanup(db.close)
        db.execute("""CREATE TRIGGER fail_charge BEFORE UPDATE OF turns ON periods
                      BEGIN SELECT RAISE(ABORT, 'interrupted'); END""")
        with self.assertRaises(sqlite3.IntegrityError):
            worker.submit_once(self.grant, "a" * 64)
        db.execute("DROP TRIGGER fail_charge")
        self.assertTrue(worker.submit_once(self.grant, "a" * 64))

    def test_last_turn_is_exclusive(self):
        self.race(replace(self.grant, turns=1))

    def test_one_idle_observation_cannot_start_two_turns(self):
        self.race(self.grant)

    def test_disconnect_retires_other_senders(self):
        owner, sender = self.runtime(), self.runtime()
        self.assertTrue(sender.authorize(self.grant, 10))
        owner.observe(None)
        owner.observe(self.target)
        self.assertIsNone(sender.idle_target())
        self.assertFalse(sender.submit_once(self.grant, "a" * 64))
        sender.observe(self.target)
        self.assertFalse(sender.submit_once(self.grant, "a" * 64))

    def race(self, grant):
        workers = [self.runtime(), self.runtime()]
        for worker in workers:
            self.assertTrue(worker.authorize(grant, 10))
        barrier = Barrier(2)

        def submit(index):
            barrier.wait(timeout=5)
            return workers[index].submit_once(grant, str(index) * 64)

        with ThreadPoolExecutor(2) as pool:
            results = list(pool.map(submit, range(2)))
            self.assertEqual(sum(results), 1)
        for worker in workers:
            self.assertIsNone(worker.idle_target())
        winner = workers[results.index(True)]
        winner.observe(self.target)
        self.assertEqual(winner.submit_once(grant, "f" * 64), grant.turns > 1)

    def test_delivery_rechecks_identity_clock_and_stop(self):
        worker = self.runtime()
        for target in (None, replace(self.target, session="new"),
                       replace(self.target, coordinator="other")):
            self.assertTrue(worker.authorize(self.grant, 10))
            self.assertEqual(worker.idle_target(), self.target)
            worker.observe(target)
            worker.observe(self.target)
            self.assertFalse(worker.submit_once(self.grant, "a" * 64))
        self.assertTrue(worker.authorize(self.grant, 10))
        for self.now in (11, 20):
            self.assertFalse(worker.submit_once(self.grant, "a" * 64))
        self.now = 15
        self.assertFalse(worker.authorize(self.grant, 10))
        self.grant = replace(self.grant, period="next")
        self.assertTrue(worker.authorize(self.grant, 10))
        other = self.runtime()
        self.assertTrue(other.authorize(self.grant, 10))
        worker.stop()
        self.assertFalse(other.submit_once(self.grant, "b" * 64))
        self.assertFalse(self.runtime().authorize(self.grant, 10))
