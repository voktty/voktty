"""Optional launcher. All workspace access stays in the native CLI."""
import argparse
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", default="voktty-cli")
    parser.add_argument("command", choices=["review", "events", "assignment", "ack", "finish", "query", "brief", "delta", "measure", "check", "status"])
    parser.add_argument("args", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    try:
        return subprocess.run([options.cli, "memory", options.command, *options.args],
                              timeout=45, check=False).returncode
    except (OSError, subprocess.TimeoutExpired) as error:
        print(type(error).__name__, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
