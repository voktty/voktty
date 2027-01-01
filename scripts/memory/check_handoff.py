"""Verify branch evidence, outstanding work and integration in a disposable repository."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
import socket
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def verify(cli, root):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "VOKTTY_"))}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def run(command, data=None):
        return subprocess.run(command, cwd=root, env=env, capture_output=True, timeout=30,
                              input=data, check=True).stdout.decode("utf-8").strip()

    def git(*args):
        return run(["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                    *args])

    def memory(*args, verdict=None):
        data = json.dumps(verdict).encode() if verdict else None
        return json.loads(run([cli, "memory", *args, "--json"], data))["result"]

    git("init", "-q", "-b", "main")
    memory("init")
    config = root / ".voktty/kit.json"
    settings = json.loads(config.read_text(encoding="utf-8"))
    settings["values"]["primary_branch"] = "main"
    config.write_text(json.dumps(settings), encoding="utf-8")
    git("add", "-f", ".voktty")
    git("commit", "-qm", "Install fixture")
    base = git("rev-parse", "HEAD")
    git("checkout", "-qb", "delivery")
    (root / "change.txt").write_text("fixture", encoding="utf-8")
    git("add", "change.txt")
    git("commit", "-qm", "Deliver change")
    verdict = dict(agent="dev", task="T-42", milestone="H3", base=base,
                   revision=git("rev-parse", "HEAD"), deliveredAt="2026-01-01-1200",
                   state="blocked", tested="unit", skipped="integration", risks="lock held",
                   next="release lock and verify", references="change.txt")

    def publish(expected):
        preview = memory("finish", "--preview", verdict=verdict)
        def finish():
            return memory("finish", "--accept-review", preview["review"], verdict=verdict)

        with ThreadPoolExecutor(2) as pool:
            attempts = [pool.submit(finish) for _ in range(2)]
            result, retry = [attempt.result() for attempt in attempts]
        if retry != result:
            raise RuntimeError("Concurrent publication returned different evidence")
        brief = memory("brief", "T-42")
        latest = brief["latestHandoff"]
        if not result["published"] or latest["path"] != result["path"]:
            raise RuntimeError("Missing handoff source")
        for key in ("state", "tested", "skipped", "risks", "next", "revision"):
            if latest[key] != verdict[key]:
                raise RuntimeError(f"Incorrect handoff field: {key}")
        if latest["integration"] != expected:
            raise RuntimeError("Incorrect ancestry evidence")
        verified = memory("brief", "T-42", "--handoff", latest["digest"])
        if not verified["latestHandoff"]["revisionInHead"]:
            raise RuntimeError("Missing successor check")
        return brief["digest"], latest["digest"]

    def reject(expected, reason, task="T-42"):
        try:
            memory("brief", task, "--handoff", expected)
        except subprocess.CalledProcessError as error:
            if reason in error.stderr:
                return
            raise
        raise RuntimeError("Unexpected handoff acceptance")

    digest, first = publish("unverified")
    try:
        memory("brief", "T-42", "--handoff", first, "--offer-to", "next")
    except subprocess.CalledProcessError as error:
        if b"local team session" not in error.stderr:
            raise
    else:
        raise RuntimeError("Unauthenticated handoff accepted")

    def exchange(flag, value, action, accepted):
        reservation = "reservation" in flag
        method = "memory.reservation" if reservation else "memory.handoff"
        result_key = "reservationReceipt" if reservation else "handoffReceipt"
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(10)
            session = "next" if action in ("accept", "from") else "owner"
            synthetic = dict(env, VOKTTY_CONTROL_ADDR=f"127.0.0.1:{listener.getsockname()[1]}",
                             VOKTTY_CONTROL_TOKEN="a" * 64, VOKTTY_AGENT_TOKEN="b" * 32,
                             VOKTTY_SESSION_ID=session)
            command = [cli, "memory", "brief", "T-42", "--handoff", first, flag, value, "--json"]
            with ThreadPoolExecutor(1) as pool:
                pending = pool.submit(subprocess.run, command, cwd=root, env=synthetic,
                                      capture_output=True, timeout=20, check=True)
                channel, _ = listener.accept()
                with channel, channel.makefile("rb") as stream:
                    channel.settimeout(5)
                    request = json.loads(stream.readline(65537))
                    if (request["method"] != method or
                            (reservation and request["params"]["task"] != "T-42") or
                            request["caller"]["session_id"] != session or
                            request["params"]["head"] != verdict["revision"] or
                            request["params"]["digest"] != first or
                            request["params"]["action"] != {action: value}):
                        raise RuntimeError("Incorrect handoff request")
                    receipt = {"offer": "c" * 64,
                               "transferred" if reservation else "accepted": accepted}
                    reply = dict(protocol=1, id=request["id"], ok=True, result=receipt)
                    channel.sendall(json.dumps(reply).encode() + b"\n")
                if json.loads(pending.result().stdout)["result"][result_key] != receipt:
                    raise RuntimeError("Incorrect handoff receipt")

    exchange("--offer-to", "next", "offer", False)
    exchange("--offer-from", "owner", "from", False)
    exchange("--accept-offer", "c" * 64, "accept", True)
    exchange("--inspect-offer", "c" * 64, "inspect", True)
    exchange("--offer-reservation-to", "next", "offer", False)
    exchange("--accept-reservation", "c" * 64, "accept", True)
    git("checkout", "-q", "main")
    reject(first, b"incompatible")
    git("merge", "--ff-only", "delivery")
    delta = memory("delta", "T-42", "--since", digest)
    merged = delta["latestHandoff"]
    # Integration is recorded at publication. Check current ancestry independently.
    current = memory("brief", "T-42", "--handoff", first)["latestHandoff"]
    if (not delta["changed"] or merged["integration"] != "unverified"
            or not current["revisionInHead"]
            or merged["digest"] != first or merged["state"] != "blocked"
            or merged["skipped"] != "integration" or merged["risks"] != "lock held"):
        raise RuntimeError("Merge must preserve the blocker and outstanding verification")

    verdict.update(deliveredAt="2026-01-01-1210", tested="unit and integration",
                   skipped="none", next="release lock")
    _, second = publish("verified locally")
    reject(first, b"stale")
    resumed = memory("brief", "T-42", "--handoff", second)["latestHandoff"]
    if (resumed["state"] != "blocked" or resumed["risks"] != "lock held"
            or resumed["skipped"] != "none" or resumed["tested"] != verdict["tested"]
            or resumed["path"] == merged["path"]):
        raise RuntimeError("Fresh session lost the blocker after verification")

    reject(second, b"stale", task="t-42")
    peer = dict(verdict, agent="reviewer", state="delivered", next="review")
    preview = memory("finish", "--preview", verdict=peer)
    saved = memory("finish", "--accept-review", preview["review"], verdict=peer)
    tie = memory("brief", "T-42")["latestHandoff"]
    if tie != dict(ambiguous=True, candidates=sorted([resumed["path"], saved["path"]]), omitted=0):
        raise RuntimeError("Conflicting handoff selected a winner")
    reject(second, b"ambiguous")

    verdict.update(deliveredAt="2026-01-01-1220", state="delivered", risks="none", next="review")
    publish("verified locally")
    reject(second, b"stale")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    with TemporaryDirectory() as folder:
        verify(parser.parse_args().cli.resolve(strict=True), Path(folder))
    print("Branch delivery, blocked verification and integrated handoff passed")
