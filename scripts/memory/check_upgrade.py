"""Verify a reviewed kit upgrade and rollback in a disposable Git repository."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def snapshot(root):
    files = {}
    for path in root.rglob("*"):
        relative = path.relative_to(root)
        if relative.parts[0] == ".git":
            continue
        require(not path.is_symlink(), "Unexpected link in pending kit")
        if path.is_file():
            files[relative.as_posix()] = path.read_bytes()
    return files


def verify(files, version):
    kit = json.loads(files[".voktty/kit.json"])
    require(kit["kitVersion"] == kit["values"]["kit_version"] == version, "Version mismatch")
    require(kit["activation"] == "pending" and kit["rules"]["mode"] == "project-owned",
            "Activation or rules changed")
    require(not {"AGENTS.md", "CLAUDE.md"}.intersection(files), "Unexpected root instructions")
    bases = json.loads(files[".voktty/kit.lock.json"])["bases"]
    require(bases and len({row["path"] for row in bases}) == len(bases), "Invalid base inventory")
    for row in bases:
        require(hashlib.sha256(files[row["path"]]).hexdigest() == row["sha256"],
                "Lock does not describe the installed bytes")
    return {row["path"]: row for row in bases}


def check(baseline, candidate, directory):
    root = directory / "project"
    root.mkdir()
    tools = directory / "bin"
    tools.mkdir()
    git = shutil.which("git")
    require(git, "Git is required")
    (tools / Path(git).name).symlink_to(git)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "VOKTTY_"))}
    env.update(PATH=str(tools), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def run(*args):
        return subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=30, check=True).stdout

    def memory(cli, *args):
        return json.loads(run(cli, "memory", *args, "--json"))["result"]

    run(git, "init", "-q", "-b", "main")
    memory(baseline, "init", "--activation", "pending", "--rules-mode", "project-owned")
    for name, line in (("PROJECT.md", "Preserve the local build rules."),
                       ("team/roles/local.md", "Review the local tests."),
                       ("plans/wait.md", "State: waiting"),
                       ("plans/INDEX.md", "[Waiting](wait.md)")):
        with (root / ".voktty" / name).open("a", encoding="utf-8") as file:
            file.write(f"\n{line}\n")
    run(git, "add", "-f", ".voktty")
    run(git, "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
        "commit", "-qm", "Install baseline")
    before = snapshot(root)
    original = verify(before, "1.5.0")
    upgrade = ("init", "--upgrade-schema")
    review = memory(candidate, *upgrade, "--preview")
    version = review["targetVersion"]
    require(tuple(map(int, version.split("."))) > (1, 5, 0), "Expected a newer kit version")
    require(snapshot(root) == before, "Preview modified the project")
    expected = before.copy()
    allowed = {".voktty/" + name for name in
               ("kit.json", "kit.lock.json", "kit.schema.json", "RULES.md")}
    for entry in review["entries"]:
        path = entry["path"]
        require(path in allowed and entry["expected"].encode() == before[path],
                "Unexpected upgrade target or baseline")
        expected[path] = entry["proposed"].encode()
    memory(candidate, *upgrade, "--accept-plan", review["planDigest"])
    after = snapshot(root)
    require(after == expected, "Publication differs from the review")
    updated = verify(after, version)
    for path, row in original.items():
        if path not in allowed:
            require(updated.get(path) == row, "Unpublished base changed")
    again = memory(candidate, *upgrade, "--preview")
    require(all(e["action"] == "skip" for e in again["entries"]), "Upgrade is not idempotent")
    memory(candidate, "status")
    memory(candidate, "measure")
    require(memory(candidate, "check", "--before", "HEAD")["passed"], "Preservation failed")
    require(snapshot(root) == after, "Read changed the upgraded project")
    for path in allowed:
        if before[path] != after[path]:
            (root / path).write_bytes(before[path])
    require(memory(baseline, "check", "--before", "HEAD")["passed"], "Rollback check failed")
    require(snapshot(root) == before and not run(git, "status", "--porcelain"),
            "Rollback did not restore the baseline")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        check(options.baseline.resolve(strict=True), options.candidate.resolve(strict=True),
              Path(folder))
    print("Reviewed upgrade, preservation and byte-for-byte rollback passed")
