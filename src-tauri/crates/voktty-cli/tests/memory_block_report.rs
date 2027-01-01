use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn coordination_reports_only_the_latest_unambiguous_task_declaration() {
    let project = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(project.path())
            .arg("memory")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take()
    };
    run(&["init"]);
    let brief = || run(&["brief", "t-4", "--coordination"]);
    let report = |result: Value| {
        result
            .pointer("/worktree/coordination/blockReport")
            .unwrap()
            .clone()
    };
    assert!(report(brief()).is_null());
    let folder = ".voktty/continuity/handoffs";
    fs::create_dir_all(project.path().join(folder)).unwrap();
    let write = |date: &str, task: &str, fields: &str| {
        let path = format!("{folder}/{date}.md");
        fs::write(
            project.path().join(&path),
            format!("# Handoff v1 · {task} · H1\r\n- task: {task}\r\n- state: {fields}\r\n"),
        )
        .unwrap();
        path
    };
    let first = write("2020-01-01-1200-dev", "T-4", "blocked");
    write("2020-01-01-1210-other", "T-42", "delivered");
    let page = brief();
    let blocked = report(page.clone());
    assert_eq!(blocked["source"], first);
    assert_eq!(blocked["reportedBlocked"], true);
    assert!(blocked["ageSeconds"].is_u64());
    let delta = || {
        run(&[
            "delta",
            "t-4",
            "--coordination",
            "--since",
            page["digest"].as_str().unwrap(),
        ])
    };
    assert_eq!(delta()["changed"], false);
    assert_eq!(report(delta())["reportedBlocked"], true);
    write("2020-01-01-1200-lead", "T-4", "partial");
    assert!(report(brief()).is_null());
    write("2020-01-01-1201-dev", "T-4", "delivered");
    assert_eq!(delta()["changed"], true);
    assert_eq!(report(delta())["reportedBlocked"], false);
    for (time, fields) in [
        ("1202", "blocked\n- task: T-5"),
        ("1203", "blocked\n- state: partial"),
        ("1204", "blocked\n- id: interrupted"),
    ] {
        write(&format!("2020-01-01-{time}-dev"), "T-4", fields);
        assert!(report(brief()).is_null());
    }
    write("2999-01-01-1200-dev", "T-4", "blocked");
    assert!(report(brief())["ageSeconds"].is_null());
}
