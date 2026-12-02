use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use voktty_workspace_kit::render_template;

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .current_dir(root)
        .env("XDG_DATA_HOME", root.join("absent-private-data"))
        .env("VOKTTY_CONTROL_ADDR", "invalid-fixture-endpoint")
        .env_remove("VOKTTY_CONTROL_TOKEN")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn git(root: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn init_git_repo(root: &Path) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.com"]);
}

fn write_kit(root: &Path) {
    for file in render_template(
        json!({"project_name":"Check fixture", "created_at":"2026-11-01"})
            .as_object()
            .unwrap(),
    )
    .unwrap()
    {
        if !file.path.starts_with(".voktty/")
            && file.path != "AGENTS.md"
            && file.path != "CLAUDE.md"
        {
            continue;
        }
        let path = root.join(file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, file.text).unwrap();
    }
}

fn commit_all(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "--no-gpg-sign", "-q", "-m", message]);
}

fn result(output: &Output) -> Value {
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    value["result"].clone()
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().and_then(|n| n.to_str()) == Some(".git") {
            continue;
        }
        if path.is_dir() {
            files.extend(snapshot_tree(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn live_size_lines(root: &Path, before: &[(&str, usize)]) -> String {
    let mut out = String::new();
    for (rel, old_bytes) in before {
        let now_bytes = fs::read(root.join(".voktty").join(rel)).unwrap().len();
        out.push_str(&format!(
            "VOKTTY-SIZE-1\t2026-11-01\tsolo\t{rel}\t{old_bytes}\t{now_bytes}\n"
        ));
    }
    out
}

#[test]
fn check_works_without_global_store_and_leaves_files_unchanged() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::create_dir_all(root.path().join("child space")).unwrap();
    fs::write(root.path().join("child space/keep.txt"), "ok").unwrap();
    commit_all(root.path(), "init kit");

    let before = snapshot_tree(root.path());
    let output = cli(
        root.path(),
        &["memory", "check", "--project", "child space", "--json"],
    );
    assert!(output.status.success());
    let value = result(&output);
    assert_eq!(value["schema"], 1);
    assert_eq!(value["transport"], "local");
    assert_eq!(value["passed"], true);
    assert_eq!(value["before"]["ref"], "HEAD");
    assert_eq!(value["warnings"], json!([]));
    assert_eq!(value["blockingIssues"], json!([]));
    assert_eq!(
        fs::canonicalize(value["root"].as_str().unwrap()).unwrap(),
        fs::canonicalize(root.path()).unwrap()
    );
    assert_eq!(snapshot_tree(root.path()), before);
    assert!(!root.path().join("absent-private-data").exists());
    assert_eq!(
        result(&cli(root.path(), &["memory", "status", "--json"]))["capabilities"]["check"],
        true
    );
}

#[test]
fn deleting_open_id_from_tracking_fails_and_names_the_id() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        "# Tracking\n\n## Up next\n\n- [T-1] Initial setup\n- [T-42] Keep this task\n",
    )
    .unwrap();
    commit_all(root.path(), "init tracking");

    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        "# Tracking\n\n## Up next\n\n- [T-1] Initial setup\n",
    )
    .unwrap();
    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert_eq!(output.status.code(), Some(5));
    let value = result(&output);
    assert_eq!(value["passed"], false);
    let issues = value["blockingIssues"].as_array().unwrap();
    assert!(issues.iter().any(|issue| {
        issue["code"] == "PRESERVATION_MISSING_LIVE_ITEMS"
            && issue["subjects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "T-42")
    }));
}

#[test]
fn closing_and_archiving_according_to_compact_md_passes() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    let tracking_before =
        "# Tracking\n\n- [T-7 done] Archived task · closed 2026-01-01\nComplete reason.\n";
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        tracking_before,
    )
    .unwrap();
    commit_all(root.path(), "closed task ready for archive");

    let live_before: Vec<(&str, usize)> = [
        "CONTEXT.md",
        "PROJECT.md",
        "continuity/CHANGELOG.md",
        "plans/INDEX.md",
        "plans/TRACKING.md",
        "rituals/SCHEDULE.md",
    ]
    .into_iter()
    .map(|rel| {
        (
            rel,
            fs::read(root.path().join(".voktty").join(rel))
                .unwrap()
                .len(),
        )
    })
    .collect();

    let fragment = "- [T-7 done] Archived task · closed 2026-01-01\nComplete reason.\n";
    let fragment_sha = hex::encode(Sha256::digest(fragment.as_bytes()));
    fs::create_dir_all(root.path().join(".voktty/archive/2026-01")).unwrap();
    fs::write(
        root.path().join(".voktty/archive/2026-01/TRACKING.md"),
        fragment,
    )
    .unwrap();
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        "# Tracking\n\nArchived: [T-7](../archive/2026-01/TRACKING.md)\n",
    )
    .unwrap();
    let log_append = format!(
        "VOKTTY-FRAGMENT-1\t2026-11-01\tsolo\tplans/TRACKING.md\t3\tarchive/2026-01/TRACKING.md\t{}\t{}\n{}",
        fragment.len(),
        fragment_sha,
        live_size_lines(root.path(), &live_before)
    );
    let mut log_text = fs::read_to_string(root.path().join(".voktty/archive/LOG.md")).unwrap();
    if !log_text.is_empty() && !log_text.ends_with('\n') {
        log_text.push('\n');
    }
    log_text.push_str(&log_append);
    fs::write(root.path().join(".voktty/archive/LOG.md"), log_text).unwrap();

    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value = result(&output);
    assert_eq!(value["passed"], true);
    assert_eq!(value["blockingIssues"], json!([]));
}

#[test]
fn unclosed_plan_missing_from_index_fails() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::write(
        root.path().join(".voktty/plans/2026-11-01-work.md"),
        "# Plan: work\nState: open\n",
    )
    .unwrap();
    commit_all(root.path(), "unindexed plan");

    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert_eq!(output.status.code(), Some(5));
    let value = result(&output);
    assert_eq!(value["passed"], false);
    assert!(value["blockingIssues"].as_array().unwrap().iter().any(|i| {
        i["code"] == "INDEX_MISSING_PLANS"
            && i["subjects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "plans/2026-11-01-work.md")
    }));
}

#[test]
fn changing_only_agents_md_reports_warning_and_exits_zero() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    commit_all(root.path(), "init");

    let mut agents = fs::read_to_string(root.path().join("AGENTS.md")).unwrap();
    agents.push_str("\n# Extra project rule\n");
    fs::write(root.path().join("AGENTS.md"), agents).unwrap();

    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert!(output.status.success());
    let value = result(&output);
    assert_eq!(value["passed"], true);
    assert_eq!(value["blockingIssues"], json!([]));
    assert!(value["warnings"].as_array().unwrap().iter().any(|w| {
        w["code"] == "PROTECTED_CHANGED_FILES"
            && w["subjects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "AGENTS.md")
    }));

    let plain = cli(root.path(), &["memory", "check"]);
    assert!(plain.status.success());
    let stdout = String::from_utf8(plain.stdout).unwrap();
    assert!(stdout.contains("Warning [PROTECTED_CHANGED_FILES]: AGENTS.md"));
}

#[test]
fn duplicate_id_definition_fails_and_names_id() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        "# Tracking\n\n- [T-9] First definition\n- [T-9] Duplicate definition\n",
    )
    .unwrap();
    commit_all(root.path(), "duplicate id");

    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert_eq!(output.status.code(), Some(5));
    let value = result(&output);
    assert_eq!(value["passed"], false);
    assert!(value["blockingIssues"].as_array().unwrap().iter().any(|i| {
        i["code"] == "PRESERVATION_DUPLICATE_IDS"
            && i["subjects"].as_array().unwrap().iter().any(|s| s == "T-9")
    }));
}

#[test]
fn invalid_or_missing_before_ref_fails_as_usage_error_before_comparing() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    commit_all(root.path(), "init");

    for args in [
        vec!["memory", "check", "--before", "-bad", "--json"],
        vec!["memory", "check", "--before", "--help", "--json"],
        vec![
            "memory",
            "check",
            "--before",
            "nonexistent-ref-xyz",
            "--json",
        ],
    ] {
        let output = cli(root.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
    assert!(!root.path().join("absent-private-data").exists());
}

#[test]
fn baseline_without_installed_kit_fails_clearly_without_comparing() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    fs::write(root.path().join("README.md"), "no kit yet\n").unwrap();
    commit_all(root.path(), "no kit");

    write_kit(root.path());
    let output = cli(
        root.path(),
        &["memory", "check", "--before", "HEAD", "--json"],
    );
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(err["ok"], false);
    assert_eq!(err["error"]["code"], "memory_baseline_missing");
}

#[test]
fn before_flag_compares_against_older_commit() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        "# Tracking\n\n- [T-5] Must survive\n",
    )
    .unwrap();
    commit_all(root.path(), "c1");
    let c1 = String::from_utf8(git(root.path(), &["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned();

    fs::write(root.path().join("AGENTS.md"), "updated agents\n").unwrap();
    commit_all(root.path(), "c2");

    let output = cli(root.path(), &["memory", "check", "--before", &c1, "--json"]);
    assert!(output.status.success());
    let value = result(&output);
    assert_eq!(value["before"]["commit"], c1);
    assert_eq!(value["passed"], true);
    assert!(value["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["code"] == "PROTECTED_CHANGED_FILES"));
}

#[test]
fn size_limit_exceedance_is_reported_as_advisory_without_failing_check() {
    let root = tempfile::tempdir().unwrap();
    init_git_repo(root.path());
    write_kit(root.path());
    fs::write(
        root.path().join(".voktty/plans/TRACKING.md"),
        format!("# Tracking\n\n## Up next\n\n{}", "- item\n".repeat(4000)),
    )
    .unwrap();
    commit_all(root.path(), "oversized live tracking committed");

    let output = cli(root.path(), &["memory", "check", "--json"]);
    assert!(output.status.success());
    let value = result(&output);
    assert_eq!(value["passed"], true);
    assert_eq!(value["measurements"]["exceeded"], true);
    assert!(value["measurements"]["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["path"] == "plans/TRACKING.md"
            && m["metric"] == "chars"
            && m["status"] == "exceeded"));
}
