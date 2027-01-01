"""Replay passive memory events in a disposable kit without launching agents."""
import argparse
from dataclasses import replace
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory

from wake_simulator import SimulatedRuntime
from watch import Grant, Target, route


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def simulate(cli, root):
    project = root / "project"
    state = root / "state"
    project.mkdir()
    state.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "VOKTTY_"))}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def git(*args):
        subprocess.run(["git", *args], cwd=project, env=env, capture_output=True,
                       check=True, timeout=30)

    def run(*args, reject=False):
        result = subprocess.run([cli, "memory", *args, "--json"], cwd=project,
                                env=env, capture_output=True, timeout=30)
        if reject:
            require(result.returncode != 0, "unexpected acceptance")
            return
        result.check_returncode()
        return json.loads(result.stdout)["result"]

    def page(name):
        return run("events", name, "--state-dir", state, "--limit", "13")

    def ack(name, batch, reject=False):
        return run("ack", name, "--state-dir", state, "--batch", batch, reject=reject)

    git("init", "-q", "-b", "main")
    run("init")
    consumers = ("reviewer", "planner")
    for name in consumers:
        initial = page(name)
        if initial["items"]:
            ack(name, initial["batch"])

    folder = project / ".voktty/continuity/handoffs"
    expected = {f"event-{i:03}.md" for i in range(100)}
    for filename in expected:
        (folder / filename).write_text("# Synthetic handoff\n", encoding="utf-8")

    first = page(consumers[0])
    require(len(first["items"]) == 13, "unexpected first page")
    require(page(consumers[0]) == first, "lost receipt after restart")
    if sys.platform == "linux" and shutil.which("prlimit"):
        interrupted = subprocess.run(
            ["prlimit", "--fsize=32:32", "--", cli, "memory", "ack", consumers[0],
             "--state-dir", state, "--batch", first["batch"], "--json"],
            cwd=project, env=env, capture_output=True, timeout=30)
        require(interrupted.returncode == -signal.SIGXFSZ, "expected interrupted write")
        require(page(consumers[0]) == first, "interrupted ack changed the delivery")
    else:
        print("Skipped interrupted write (requires Linux prlimit)", file=sys.stderr)
    page(consumers[1])
    ack(consumers[1], first["batch"], reject=True)
    changed = Path(first["items"][0]["source"]).name
    require(changed in expected, "unexpected event source")
    (folder / changed).write_text("# Revised handoff\n", encoding="utf-8")
    ack(consumers[0], first["batch"])
    ack(consumers[0], first["batch"], reject=True)

    for name in consumers:
        seen = set()
        if name == consumers[0]:
            seen.update(Path(item["source"]).name for item in first["items"][1:])
        for _ in range(10):
            current = page(name)
            if not current["items"]:
                break
            for item in current["items"]:
                filename = Path(item["source"]).name
                require(filename not in seen and item["kind"] == "handoff", "duplicate event")
                require(item["id"] != first["items"][0]["id"], "stale revision")
                seen.add(filename)
            ack(name, current["batch"])
        require(seen == expected and not page(name)["items"], "incomplete delivery")

    project.rename(root / "offline")
    project.mkdir()
    run("events", consumers[0], "--state-dir", state, reject=True)
    project.rmdir()
    (root / "offline").rename(project)
    require(not page(consumers[0])["items"], "cursor lost after outage")

    def branch_page(name):
        delivery = page(name)
        require(len(delivery["items"]) == 1, "expected one branch change")
        event = delivery["items"][0]
        require(event["kind"] == "branch" and event["source"] == "HEAD",
                "unexpected branch event")
        return delivery

    git("symbolic-ref", "HEAD", "refs/heads/review")
    review = branch_page(consumers[0])
    require(review == page(consumers[0]), "branch receipt lost after restart")
    git("symbolic-ref", "HEAD", "refs/heads/delivery")
    ack(consumers[0], review["batch"])
    delivery = branch_page(consumers[0])
    require(delivery["items"] != review["items"], "branch change lost during ack")
    ack(consumers[0], delivery["batch"])
    require(not page(consumers[0])["items"], "duplicate branch delivery")
    other = branch_page(consumers[1])
    require(other["items"] == delivery["items"], "inconsistent observed branch")
    ack(consumers[1], other["batch"])
    git("symbolic-ref", "HEAD", "refs/heads/review")
    for name in consumers:
        returned = branch_page(name)
        require(returned["items"] == review["items"], "unstable branch identity")
        ack(name, returned["batch"])

    now = 15
    target = Target("fixture", "ssh:fixture", "one", "leader")
    grant = Grant(target, "period", 10, 20, 2, 100)
    runtime = SimulatedRuntime(state / "simulation.db", lambda: now)
    try:
        runtime.observe(target)
        require(runtime.authorize(grant, 10), "grant rejected")
        require(route(first["items"], mode="wake", now=now, grant=grant, runtime=runtime)
                is None, "pre-authorization batch accepted")
        for filename in sorted(expected)[:2]:
            (folder / filename).write_text("# New revision after consent\n", encoding="utf-8")
        fresh = page(consumers[0])
        require(len(fresh["items"]) == 2, "expected two new revisions")

        def wake(item):
            return runtime.poll_once(lambda: [item], mode="wake")

        item, other_item = fresh["items"]
        require(runtime.poll_once(lambda: page(consumers[0])["items"], mode="wake")
                == item["id"], "missing simulated action")
        runtime.observe(target)
        for _ in range(100):
            require(wake(item) is None, "duplicate simulated action")
        now = 14
        require(wake(other_item) is None, "clock rollback accepted")
        now = 16
        runtime.observe(replace(target, session="two"))
        require(wake(other_item) is None, "replacement session accepted")
        require(page(consumers[0]) == fresh, "routing acknowledged the batch")
    finally:
        runtime.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    with TemporaryDirectory() as directory:
        simulate(parser.parse_args().cli.resolve(strict=True), Path(directory))
    print("100 handoffs, 2 consumers, branch changes, recovery and simulated wake checks passed")
