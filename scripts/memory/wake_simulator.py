"""Exercise wake admission with synthetic identities and a private test database."""
import hashlib
import json
import re
import sqlite3
from dataclasses import astuple, replace
from threading import RLock

from watch import Grant, Target, route


def digest(value):
    return hashlib.sha256(json.dumps(value, separators=(",", ":")).encode()).digest()


class SimulatedRuntime:
    def __init__(self, database, clock):
        self._lock = RLock()
        self._clock = clock
        self._target = None
        self._session_target = None
        self._grant = None
        self._period = None
        self._db = sqlite3.connect(database, timeout=1, check_same_thread=False)
        self._db.executescript("""
            CREATE TABLE IF NOT EXISTS sessions (
                id BLOB PRIMARY KEY, generation INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS periods (
                id BLOB PRIMARY KEY, policy BLOB, turns INTEGER, cost INTEGER,
                observed INTEGER, stopped INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS actions (
                period BLOB, event TEXT, cost INTEGER, PRIMARY KEY(period, event)
            );
        """)

    def close(self):
        with self._lock:
            self._db.close()

    def observe(self, target: Target | None):
        """Capture a fresh runtime observation, retiring old session snapshots."""
        with self._lock, self._db as db:
            db.execute("BEGIN IMMEDIATE")
            if self._session_target and self._session_target != target:
                db.execute("UPDATE sessions SET generation = generation + 1 WHERE id = ?",
                           (self._session,))
            if target:
                session = digest((target.project, target.transport, target.session))
                db.execute("INSERT OR IGNORE INTO sessions(id) VALUES (?)", (session,))
                generation, = db.execute("SELECT generation FROM sessions WHERE id = ?",
                                         (session,)).fetchone()
                if self._grant and generation != self._generation:
                    self._grant = None
                self._session, self._generation = session, generation
            db.commit()
            self._session_target = target
            self._target = target
            if self._grant and self._grant.target != target:
                self._grant = None

    def _current(self):
        return self._target is not None and self._db.execute(
            "SELECT 1 FROM sessions WHERE id = ? AND generation = ?",
            (self._session, self._generation)).fetchone() is not None

    def idle_target(self):
        with self._lock:
            return self._target if self._current() else None

    def authorize(self, grant: Grant, turn_cap: int):
        """Explicitly bind one period and a maximum charge per simulated turn."""
        if not all(isinstance(s, str) and 0 < len(s.strip()) <= 256
                   for s in (*astuple(grant.target), grant.period)):
            return False
        if not all(type(n) is int and 0 < n < 2**63
                   for n in (grant.turns, grant.cost_micros, turn_cap, grant.expires)):
            return False
        if type(grant.starts) is not int or not 0 <= grant.starts < grant.expires:
            return False
        period = digest((astuple(grant.target), grant.period))
        policy = digest((astuple(grant), turn_cap))
        with self._lock, self._db as db:
            if self._target != grant.target or self._grant is not None:
                return False
            db.execute("BEGIN IMMEDIATE")
            if not self._current():
                return False
            now = self._clock()
            if now >= grant.expires:
                db.execute("UPDATE periods SET stopped = 1 WHERE id = ? AND policy = ?",
                           (period, policy))
                return False
            if not grant.starts <= now < grant.expires:
                return False
            db.execute("""INSERT OR IGNORE INTO periods(id, policy, turns, cost, observed)
                          VALUES (?, ?, ?, ?, ?)""",
                       (period, policy, grant.turns, grant.cost_micros, now))
            if not db.execute("""UPDATE periods SET observed = ?
                                 WHERE id = ? AND policy = ? AND stopped = 0 AND observed <= ?""",
                              (now, period, policy, now)).rowcount:
                return False
            db.commit()
            # Reauthorizing identical terms must retire outstanding polls.
            self._grant = replace(grant)
            self._period = period
            self._cap = turn_cap
            return True

    def poll_once(self, poll, *, mode="off"):
        if mode == "off":
            return None
        if mode == "notice":
            return route(poll(), mode=mode, now=self._clock())
        if mode != "wake":
            raise ValueError("invalid mode")
        with self._lock:
            observed = self._grant
            if not observed or self.idle_target() != observed.target:
                return None
            generation = self._generation
        items = poll()
        with self._lock:
            if self._grant is not observed or self._generation != generation:
                return None
            return route(items, mode=mode, now=self._clock(), grant=self._grant,
                         observed_grant=observed, runtime=self)

    def stop(self):
        with self._lock, self._db as db:
            if self._period:
                self._grant = None
                db.execute("UPDATE periods SET stopped = 1 WHERE id = ?", (self._period,))

    def submit_once(self, grant, event_id):
        if not isinstance(event_id, str) or not re.fullmatch("[a-f0-9]{64}", event_id):
            return False
        with self._lock, self._db as db:
            if not self._grant or self._grant != grant or self._target != grant.target:
                return False
            db.execute("BEGIN IMMEDIATE")
            if not self._current():
                return False
            now = self._clock()
            if not grant.starts <= now < grant.expires:
                self._grant = None
                db.execute("UPDATE periods SET stopped = 1 WHERE id = ?", (self._period,))
                return False
            if not db.execute("""UPDATE periods SET observed = ?
                                 WHERE id = ? AND stopped = 0 AND observed <= ?
                                 AND turns > 0 AND cost >= ?""",
                              (now, self._period, now, self._cap)).rowcount:
                return False
            if not db.execute("INSERT OR IGNORE INTO actions VALUES (?, ?, ?)",
                              (self._period, event_id, self._cap)).rowcount:
                return False
            db.execute("UPDATE periods SET turns = turns - 1, cost = cost - ? WHERE id = ?",
                       (self._cap, self._period))
            db.execute("UPDATE sessions SET generation = generation + 1 WHERE id = ?",
                       (self._session,))
            db.commit()
            self._generation += 1
            self._target = None
            return True
