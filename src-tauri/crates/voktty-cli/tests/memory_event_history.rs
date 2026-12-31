use serde_json::Value;
use std::process::Command;

#[test]
fn history_retains_replaced_evidence_without_sharing_receipts() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(project.path())
            .arg("memory")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take()
    };
    run(&["init"]);
    let private = state.path().to_str().unwrap();
    let empty = run(&["events", "one", "--history", "--state-dir", private]);
    assert_eq!(empty["retained"], 0);
    assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
    let read = |name| run(&["events", name, "--state-dir", private]);
    let source = project
        .path()
        .join(".voktty/continuity/handoffs/private-name.md");
    std::fs::write(&source, "first observation").unwrap();
    let original = read("one");
    assert!(original["validThrough"].is_u64());
    assert_eq!(read("one")["validThrough"], original["validThrough"]);
    let second = read("two");
    assert_ne!(original["batch"], second["batch"]);
    let event = |page: &Value| {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "handoff")
            .unwrap()["id"]
            .clone()
    };
    let id = event(&original);
    assert_eq!(id, event(&second));
    std::fs::write(&source, "later observation").unwrap();
    let changed = read("one");
    assert_ne!(id, event(&changed));
    let history = run(&[
        "events",
        "one",
        "--history",
        "--state-dir",
        private,
        "--limit",
        "1",
    ]);
    assert_eq!(history["items"][0]["id"], event(&changed));
    assert_eq!(history["batch"], Value::Null);
    let other = run(&[
        "events",
        "one",
        "--history",
        "--state-dir",
        private,
        "--plans-dir",
        "docs/plans",
    ]);
    assert_eq!(other["retained"], 0);
    std::fs::remove_file(&source).unwrap();
    let older = run(&[
        "events",
        "two",
        "--history",
        "--state-dir",
        private,
        "--cursor",
        history["cursor"].as_str().unwrap(),
    ]);
    assert_eq!(event(&older), id);
    assert!(!older.to_string().contains("private-name"));
    assert!(!older.to_string().contains("first observation"));
    std::fs::write(&source, "later observation").unwrap();
    assert_eq!(read("one"), changed);
    assert!(run(&[
        "ack",
        "one",
        "--state-dir",
        private,
        "--batch",
        changed["batch"].as_str().unwrap()
    ])["acknowledged"]
        .as_bool()
        .unwrap());
    assert!(read("one")["items"].as_array().unwrap().is_empty());
    assert!(read("one")["validThrough"].is_null());
    assert_eq!(event(&read("two")), event(&changed));
}
