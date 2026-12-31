"""Compare synthetic full reads and native CLI queries without project data."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from measure_memory import PROFILES, corpus, full_read, measure


def compare(cli, profile):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        external = profile == "large"
        plans = ["--plans-dir", "docs/plans"] if external else []

        def run(*args):
            result = subprocess.run([cli, "memory", *args, *plans, "--json"],
                                    cwd=root, capture_output=True, timeout=30, check=True)
            return result.stdout.decode("utf-8")

        run("init")
        for path, body in corpus(profile).items():
            dest = root / ("docs" if external and path.startswith("plans/") else ".voktty") / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(body, encoding="utf-8")

        def query(_docs, key, _iteration):
            response = run("query", key)
            return [response], json.loads(response)["result"]["readBytes"]

        baseline = measure(profile, full_read)
        result = measure(profile, query)
        for before, after in zip(baseline["cases"], result["cases"]):
            after["baselineBytes"] = before["sentBytes"]
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    args = parser.parse_args()
    reports = [compare(args.cli.resolve(strict=True), profile) for profile in PROFILES]
    print(json.dumps(reports))
    if any(not c["correct"] for r in reports for c in r["cases"]):
        raise SystemExit(1)
