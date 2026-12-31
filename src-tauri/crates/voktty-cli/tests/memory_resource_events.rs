use serde_json::{json, Value};
use std::process::Command;

#[test]
fn age_alerts_isolate_thresholds_preserve_claims_and_recheck_revisions() {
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
        output
            .status
            .success()
            .then(|| serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take())
    };
    run(&["init"]).unwrap();
    let locks = project.path().join(".voktty/locks");
    std::fs::create_dir_all(&locks).unwrap();
    let path = locks.join("worker.lock");
    let write = |stamp: &str, owner: &str| {
        let record = json!({"agent":"dev","owner":owner,"task":"private task","paths":[],
            "resources":["build"],"resourceSlots":{"build":1},"updatedAt":stamp})
        .to_string();
        std::fs::write(&path, &record).unwrap();
        record
    };
    let private = state.path().to_str().unwrap();
    let page = |ttl: &str| {
        run(&[
            "events",
            "reader",
            "--state-dir",
            private,
            "--resource-ttl-seconds",
            ttl,
        ])
    };
    let ack = |batch: &str| {
        run(&[
            "ack",
            "reader",
            "--state-dir",
            private,
            "--resource-ttl-seconds",
            "60",
            "--batch",
            batch,
        ])
    };
    write("2000-01-01T00:00:00Z", "first");
    assert!(page("0").is_none());
    let first = page("60").unwrap();
    assert_eq!(first["items"][0]["kind"], "resource");
    assert!(!first.to_string().contains("private task"));
    assert_eq!(page("60").unwrap(), first);
    assert_ne!(page("61").unwrap()["batch"], first["batch"]);
    let record = write("2000-01-01T00:00:00Z", "second");
    ack(first["batch"].as_str().unwrap()).unwrap();
    let next = page("60").unwrap();
    assert_ne!(first["items"], next["items"]);
    ack(next["batch"].as_str().unwrap()).unwrap();
    assert_eq!(page("60").unwrap()["items"], json!([]));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), record);
    write("2999-01-01T00:00:00Z", "future");
    assert_eq!(page("60").unwrap()["items"], json!([]));
    write("2020-99-99T00:00:00Z", "bad");
    assert!(page("60").is_none());
    assert_eq!(
        run(&[
            "events",
            "reader",
            "--state-dir",
            private,
            "--resource-ttl-seconds",
            "60",
            "--history"
        ])
        .unwrap()["retained"],
        2
    );
    assert_eq!(
        run(&["events", "reader", "--state-dir", private, "--history"]).unwrap()["retained"],
        0
    );
}
