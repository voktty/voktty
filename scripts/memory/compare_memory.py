"""Compare synthetic full reads and native CLI queries without project data."""
import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from measure_memory import PROFILES, contains_evidence, corpus, full_read, measure


TASK = "T-43"
TRACKING = "plans/TRACKING.md"
SUMMARY = "Restore directory access. Delivered on branch. See Q-7, TEST-4 and NEXT-43."
FOLLOW_UPS = (
    ("Q-7", TRACKING, "waiting for owner"),
    ("TEST-4", "continuity/CHANGELOG.md", "verification failed: timeout"),
    ("NEXT-43", "plans/recovery.md", "Retry after owner approval."),
)


def plain_size(reply, result):
    if f"Digest {result['digest']}\n" not in reply:
        raise ValueError("Plain output has a different revision")
    if result.get("changed") is False and "Unchanged" not in reply.splitlines():
        raise ValueError("Missing unchanged marker")
    for item in result["items"]:
        evidence = f"{item['path']}:{item['line']}-{item['endLine']}\n{item['text']}\n"
        if evidence not in reply:
            raise ValueError("Plain output lost source or evidence")
    return len(reply.encode())


def resume_trial(run, external, baseline_bytes, plain=None):
    """Recheck independent sources even when the task selection is unchanged."""
    initial = []
    report = {}
    for mode in ("cold", "retained", "lost"):
        replies = []
        commands = []
        start = time.perf_counter_ns()

        def request(*args):
            commands.append(args)
            reply = run(*args)
            replies.append(reply)
            result = json.loads(reply)["result"]
            if result["cursor"] or result["omitted"] or result["ambiguous"]:
                raise ValueError("Incomplete task evidence")
            return result

        if mode == "retained":
            digest = json.loads(initial[0])["result"]["digest"]
            delta = request("delta", TASK, "--since", digest)
            if delta["changed"] is not False or delta["digest"] != digest:
                raise ValueError("Unexpected task revision")
            summary = initial[0]
        else:
            request("brief", TASK)
            summary = replies[0]
        if not query_matches([summary], TASK, TRACKING, SUMMARY, external=external):
            raise ValueError("Missing task objective or status")
        for key, path, fact in FOLLOW_UPS:
            prefix = "docs" if external and path.startswith("plans/") else ".voktty"
            request("query", "--file", f"{prefix}/{path}", "--section", key,
                    "--require-complete")
            if not query_matches([replies[-1]], key, path, fact, external=external):
                raise ValueError(f"Missing evidence for {key}")
        elapsed = time.perf_counter_ns() - start
        sizes = [len(reply.encode()) for reply in replies]
        report[mode] = dict(calls=len(replies), elapsedNs=elapsed,
                            readBytes=sum(json.loads(r)["result"]["readBytes"] for r in replies),
                            sentBytes=sum(sizes), expansionBytes=sum(sizes[1:]),
                            repeatedBytes=sum(n for n, r in zip(sizes, replies) if r in initial),
                            baselineBytes=baseline_bytes, tokens=None, providerCache=None)
        if plain:
            rendered = [plain_size(plain(*args), json.loads(reply)["result"])
                        for args, reply in zip(commands, replies)]
            report[mode].update(plainBytes=sum(rendered), plainExpansionBytes=sum(rendered[1:]))
        if mode == "cold":
            initial = replies
    return report


def query_matches(replies, key, path, fact, *, external):
    prefix = "docs" if external and path.startswith("plans/") else ".voktty"
    return any(item["path"] == f"{prefix}/{path}"
               and contains_evidence(item["text"], key, fact)
               for reply in replies for item in json.loads(reply)["result"]["items"])


def snapshot(root):
    return {path.relative_to(root): (path.stat().st_mtime_ns,
                                     hashlib.sha256(path.read_bytes()).digest()
                                     if path.is_file() else None)
            for path in root.rglob("*")}


def create_team_branches(root, env):
    def git(*args):
        subprocess.run(["git", "-c", "user.name=Fixture", "-c",
                        "user.email=test@example.invalid", *args],
                       cwd=root, env=env, capture_output=True, timeout=30, check=True)

    git("init", "-q", "-b", "main")
    context = root / ".voktty/CONTEXT.md"
    delivery = context.read_text(encoding="utf-8")
    context.write_text(delivery.replace("not integrated", "awaiting delivery"), encoding="utf-8")
    git("add", "-f", ".voktty")
    git("commit", "-qm", "Install team memory")
    git("checkout", "-qb", "delivery")
    context.write_text(delivery, encoding="utf-8")
    git("commit", "-qam", "Record unmerged delivery")


def compare(cli, profile):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "VOKTTY_"))}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        external = profile == "large"
        plans = ["--plans-dir", "docs/plans"] if external else []

        def run(*args, wrapper=False, plain=False):
            command = ([sys.executable, "-B", Path(__file__).resolve().with_name("vm.py"),
                        "--cli", cli] if wrapper else [cli, "memory"])
            flags = [] if plain else ["--json"]
            result = subprocess.run([*command, *args, *plans, *flags],
                                    cwd=root, env=env, capture_output=True, timeout=30, check=True)
            return result.stdout.decode("utf-8")

        run("init")
        docs = corpus(profile)

        def destination(path):
            return root / ("docs" if external and path.startswith("plans/") else ".voktty") / path

        for path, body in docs.items():
            dest = destination(path)
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(body, encoding="utf-8")

        if profile == "team":
            create_team_branches(root, env)
            git = ["git", "show", "main:.voktty/CONTEXT.md"]
            original = subprocess.run(git, cwd=root, env=env, capture_output=True,
                                      check=True, timeout=30).stdout
            if b"awaiting delivery" not in original or b"not integrated" in original:
                raise ValueError("Unexpected team baseline")

        before_query = snapshot(root)
        expected = {}

        def reader(wrapper):
            def query(_docs, key, _iteration):
                response = run("query", key, wrapper=wrapper)
                if profile == "team" and "awaiting delivery" in response:
                    raise ValueError("Query returned stale evidence from main")
                if expected.setdefault(key, response) != response:
                    raise ValueError(f"Unstable query or wrapper mismatch for {profile}/{key}")
                return [response], json.loads(response)["result"]["readBytes"]
            return query

        baseline = measure(profile, full_read)
        def matches(replies, key, path, fact):
            return query_matches(replies, key, path, fact, external=external)

        result = measure(profile, reader(False), matches=matches)
        wrapper = measure(profile, reader(True), matches=matches)
        if snapshot(root) != before_query:
            raise ValueError(f"Query changed the {profile} fixture")
        for key, path, fact in [(TASK, TRACKING, SUMMARY), FOLLOW_UPS[-1]]:
            docs[path] += f"\n## {key}\n{fact}\n"
            destination(path).write_text(docs[path], encoding="utf-8")
        before_resume = snapshot(root)
        full, _ = full_read(docs, TASK, 0)
        result["resume"] = resume_trial(run, external, sum(len(r.encode()) for r in full),
                                        plain=lambda *args: run(*args, plain=True))
        if snapshot(root) != before_resume:
            raise ValueError(f"Resume changed the {profile} fixture")
        for before, after, mirrored in zip(baseline["cases"], result["cases"], wrapper["cases"]):
            after["baselineBytes"] = before["sentBytes"]
            after["wrapperColdNs"] = mirrored["coldNs"]
            after["wrapperWarmMedianNs"] = mirrored["warmMedianNs"]
        version = subprocess.run([cli, "--version"], capture_output=True, check=True,
                                 timeout=10, text=True, cwd=root, env=env).stdout.strip()
        result.update(cliVersion=version, pythonVersion=platform.python_version(),
                      wrapperParity=True, projectUnchanged=True, providerCache=None,
                      runtimeInstructions=None, wrapperP50Ns=wrapper["p50Ns"],
                      wrapperP95Ns=wrapper["p95Ns"])
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    args = parser.parse_args()
    reports = [compare(args.cli.resolve(strict=True), profile) for profile in PROFILES]
    print(json.dumps(reports))
    if any(not c["correct"] for r in reports for c in r["cases"]):
        raise SystemExit(1)
