#![cfg(target_os = "linux")]

use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_voktty-cli"));
    command.current_dir(root).args(["memory", "--json"]);
    command
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    assert!(cli(root.path())
        .arg("init")
        .output()
        .unwrap()
        .status
        .success());
    fs::write(
        root.path().join(".voktty/continuity/handoffs/old.md"),
        "old",
    )
    .unwrap();
    root
}

fn command(root: &Path, mode: &str, seconds: &str) -> Command {
    let mut cmd = cli(root);
    cmd.args(["watch", mode, "--project"])
        .arg(root)
        .args(["--seconds", seconds]);
    if mode == "wake" {
        cmd.args([
            "--coordinator",
            "local-review",
            "--turns",
            "1",
            "--cost-micros",
            "0",
        ]);
    }
    cmd
}

fn start(mut cmd: Command) -> (Child, impl Iterator<Item = Value>) {
    let mut child = cmd.stdout(Stdio::piped()).spawn().unwrap();
    let stdout: ChildStdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines().map(|line| {
        let text = line.unwrap();
        assert!(!text.contains("private"));
        serde_json::from_str::<Value>(&text).unwrap()["result"].take()
    });
    assert_eq!(lines.next().unwrap()["ready"], true);
    (child, lines)
}

#[test]
fn default_off_and_incomplete_grants_do_not_open_a_project() {
    let root = tempfile::tempdir().unwrap();
    let off = cli(root.path()).arg("watch").output().unwrap();
    assert!(off.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&off.stdout).unwrap()["result"]["mode"],
        "off"
    );
    for args in [
        vec!["wake"],
        vec![
            "wake",
            "--project",
            "/",
            "--seconds",
            "1",
            "--coordinator",
            "local-review",
            "--turns",
            "1",
            "--cost-micros",
            "1",
        ],
        vec!["notice", "--project", "/", "--seconds", "0"],
        vec!["notice", "--project", "/", "--seconds", "1", "--turns", "1"],
    ] {
        let result = cli(root.path()).arg("watch").args(args).output().unwrap();
        assert!(!result.status.success());
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn single_coordinator_reviews_one_new_revision_without_acknowledging() {
    let dir = fixture();
    let root = dir.path();
    let (mut child, mut lines) = start(command(root, "wake", "12"));
    let other = command(root, "wake", "1").output().unwrap();
    assert!(!other.status.success());
    assert!(String::from_utf8_lossy(&other.stderr).contains("memory_busy"));
    for name in ["private", "second"] {
        fs::write(
            root.join(format!(".voktty/continuity/handoffs/{name}.md")),
            "private evidence",
        )
        .unwrap();
    }
    let receipt = lines.next().unwrap();
    assert_eq!(receipt["turn"], 1);
    assert_eq!(receipt["costMicros"], 0);
    assert!(receipt["findings"].is_number());
    assert!(child.wait().unwrap().success());
    assert!(lines.next().is_none());
    let state = tempfile::tempdir().unwrap();
    let page = cli(root)
        .args(["events", "reader", "--state-dir"])
        .arg(state.path())
        .output()
        .unwrap();
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert!(page["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["id"] == receipt["event"]
            && item["source"] != ".voktty/continuity/handoffs/old.md"));
}

#[test]
fn notice_expires_without_review_or_duplicate_receipts() {
    let dir = fixture();
    let root = dir.path();
    let (mut child, mut lines) = start(command(root, "notice", "5"));
    fs::write(
        root.join(".voktty/continuity/handoffs/private.md"),
        "private",
    )
    .unwrap();
    let notice = lines.next().unwrap();
    assert_eq!(notice["mode"], "notice");
    assert!(notice.get("turn").is_none());
    assert_eq!(lines.next().unwrap()["turns"], 0);
    assert!(child.wait().unwrap().success());
}

#[test]
fn replacing_the_kit_retires_authorization() {
    let dir = fixture();
    let root = dir.path();
    let (mut child, mut lines) = start(command(root, "wake", "8"));
    fs::rename(root.join(".voktty"), root.join("previous")).unwrap();
    fs::create_dir(root.join(".voktty")).unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(lines.next().is_none());
}

#[test]
fn interruption_releases_the_worker_and_restart_baselines_pending_handoffs() {
    let dir = fixture();
    let root = dir.path();
    let (mut child, mut lines) = start(command(root, "wake", "10"));
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(lines.next().is_none());
    fs::write(
        root.join(".voktty/continuity/handoffs/private.md"),
        "private",
    )
    .unwrap();
    let mut restart = command(root, "wake", "3");
    restart.args(["--after-seconds", "1"]);
    let (mut child, mut lines) = start(restart);
    assert_eq!(lines.next().unwrap()["turns"], 0);
    assert!(child.wait().unwrap().success());
}

#[test]
fn replacing_the_project_cannot_redirect_the_worker() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("project");
    fs::create_dir(&root).unwrap();
    assert!(cli(&root).arg("init").output().unwrap().status.success());
    let (mut child, mut lines) = start(command(&root, "wake", "10"));
    fs::rename(&root, parent.path().join("old")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(cli(&root).arg("init").output().unwrap().status.success());
    fs::write(
        root.join(".voktty/continuity/handoffs/private.md"),
        "private",
    )
    .unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(lines.next().is_none());
}
