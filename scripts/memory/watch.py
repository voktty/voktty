"""One-shot event routing. No daemon, shell, terminal or automatic receipt."""
from dataclasses import dataclass
import re
from typing import Protocol


@dataclass(frozen=True)
class Target:
    project: str
    transport: str
    session: str
    coordinator: str


@dataclass(frozen=True)
class Grant:
    target: Target
    period: str
    starts: int
    expires: int
    turns: int
    cost_micros: int


class Runtime(Protocol):
    def idle_target(self) -> Target | None:
        """Return the authenticated idle target, or None on uncertainty."""

    def submit_once(self, grant: Grant, event_id: str) -> bool:
        """Atomically recheck live consent, identity, deadline, idle status and
        remaining budget. Deduplicate by target, period and event across restarts.
        Only record opaque identifiers, cost and outcome. Fail closed on changes.
        """


def route(items, *, mode="off", now, grant=None, observed_grant=None, runtime=None):
    """Route at most one event. The caller retains responsibility for ack."""
    if mode == "off" or not items:
        return None
    if mode not in ("notice", "wake"):
        raise ValueError("invalid mode")
    if mode == "wake" and (not grant or observed_grant != grant or not runtime):
        return None
    for item in items[:40]:
        if not isinstance(item, dict):
            continue
        event = item.get("id")
        if not isinstance(event, str) or not re.fullmatch("[a-f0-9]{64}", event):
            continue
        if mode == "notice":
            return event
        if item.get("kind") not in ("handoff", "messages", "test", "resolved"):
            continue
        if (not grant.period or
                not all(vars(grant.target).values()) or
                not grant.starts <= now < grant.expires or
                grant.turns <= 0 or grant.cost_micros <= 0 or
                runtime.idle_target() != grant.target):
            return None
        return event if runtime.submit_once(grant, event) else None
    return None
