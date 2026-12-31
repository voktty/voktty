"""Compare synthetic full reads and native CLI queries without project data."""
import argparse
import hashlib
import json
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


def compare(cli, profile):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        external = profile == "large"
        plans = ["--plans-dir", "docs/plans"] if external else []

        def run(*args, wrapper=False):
            command = ([sys.executable, "-B", Path(__file__).resolve().with_name("vm.py"),
                        "--cli", cli] if wrapper else [cli, "memory"])
            result = subprocess.run([*command, *args, *plans, "--json"],
                                    cwd=root, capture_output=True, timeout=30, check=True)
            return result.stdout.decode("utf-8")

        run("init")
        for path, body in corpus(profile).items():
            dest = root / ("docs" if external and path.startswith("plans/") else ".voktty") / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(body, encoding="utf-8")

        before_query = snapshot(root)
        expected = {}

        def reader(wrapper):
            def query(_docs, key, _iteration):
                response = run("query", key, wrapper=wrapper)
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
                                 timeout=10, text=True, cwd=root).stdout.strip()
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
