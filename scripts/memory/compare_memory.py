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

from measure_memory import PROFILES, contains_evidence, corpus, full_read, measure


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

        def run(*args, wrapper=False):
            command = ([sys.executable, "-B", Path(__file__).resolve().with_name("vm.py"),
                        "--cli", cli] if wrapper else [cli, "memory"])
            result = subprocess.run([*command, *args, *plans, "--json"],
                                    cwd=root, env=env, capture_output=True, timeout=30, check=True)
            return result.stdout.decode("utf-8")

        run("init")
        for path, body in corpus(profile).items():
            dest = root / ("docs" if external and path.startswith("plans/") else ".voktty") / path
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
