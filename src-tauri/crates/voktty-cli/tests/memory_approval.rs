use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn approval_receipts_require_the_same_reader_and_live_revision() {
    check_stream("approval", "waiting_approval", "approvalRevision");
}

#[test]
fn verdict_receipts_require_the_same_reader_and_live_revision() {
    check_stream("verdict", "verdict", "verdictRevision");
}

#[test]
fn pending_messages_require_the_same_reader_and_live_revision() {
    check_stream("messages", "pending_message", "messageRevision");
}

#[test]
fn runtime_receipts_require_the_same_reader_and_live_revision() {
    check_stream("resolved", "wait_resolved", "runtimeRevision");
    check_stream("compaction", "compacting", "runtimeRevision");
    check_stream("test", "test_finished", "runtimeRevision");
}

fn check_stream(kind: &str, condition: &str, field: &str) {
    let target = if kind == "test" {
        "cargo:test"
    } else {
        "worker"
    };
    let flag = if kind == "messages" {
        "--messages-from".to_string()
    } else {
        format!("--{kind}-of")
    };
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cli = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_voktty-cli"));
        cmd.current_dir(project.path()).arg("memory");
        cmd
    };
    assert!(cli().arg("init").output().unwrap().status.success());
    let observe = |reader: &str, revision: Option<&str>, mut cmd: Command| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        cmd.args([&flag, target, "--json"])
            .env(
                "VOKTTY_CONTROL_ADDR",
                listener.local_addr().unwrap().to_string(),
            )
            .env("VOKTTY_CONTROL_TOKEN", "a".repeat(64))
            .env("VOKTTY_AGENT_TOKEN", "b".repeat(32))
            .env("VOKTTY_SESSION_ID", "session");
        let child = std::thread::spawn(move || cmd.output().unwrap());
        let start = Instant::now();
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(!child.is_finished() && start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(&socket).read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "agent.wait");
        assert_eq!(request["params"]["memoryObservation"], true);
        assert_eq!(request["params"]["until"], condition);
        assert_eq!(request["caller"]["session_id"], "session");
        let mut result = json!({"ok":true,"reader":reader,"agent":target,"matched":revision.is_some(),"text":"private-body"});
        if let Some(value) = revision {
            result[field] = json!(value);
            if kind == "approval" {
                result["status"] = json!("waiting_approval");
            }
            result["condition"] = json!(condition);
        }
        writeln!(
            socket,
            "{}",
            json!({"protocol":1,"id":request["id"],"ok":true,"result":result})
        )
        .unwrap();
        let output = child.join().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("private-body"));
        assert!(!revision.is_some_and(|id| stdout.contains(id)));
        output
            .status
            .success()
            .then(|| serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take())
    };
    let first = Some("aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee");
    let next = Some("aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff");
    if kind == "messages" {
        let brief = || {
            let mut cmd = cli();
            cmd.args(["brief", "T-1", "--coordination"]);
            cmd
        };
        let offline = brief()
            .env_remove("VOKTTY_AGENT_TOKEN")
            .args([&flag, target, "--json"])
            .output()
            .unwrap();
        assert!(offline.status.success());
        let unknown: Value = serde_json::from_slice(&offline.stdout).unwrap();
        let inbox = "/worktree/coordination/mailbox";
        assert_eq!(
            unknown["result"].pointer(inbox).unwrap(),
            &json!({"source":"agent.wait","from":target,"pending":null,
                "observedAt":null,"ageSeconds":null})
        );
        let live = observe("lead", first, brief()).unwrap();
        assert_eq!(live.pointer(inbox).unwrap()["pending"], true);
        assert!(live.pointer(inbox).unwrap()["observedAt"].is_i64());
        assert_eq!(
            live.pointer(inbox).unwrap().get("ageSeconds"),
            Some(&Value::Null)
        );
        let delta = |revision| {
            let mut cmd = cli();
            cmd.args([
                "delta",
                "T-1",
                "--coordination",
                "--since",
                live["digest"].as_str().unwrap(),
            ]);
            observe("lead", revision, cmd).unwrap()
        };
        assert_eq!(delta(first)["changed"], false);
        assert_eq!(delta(next)["changed"], true);
        assert_eq!(delta(None).pointer(inbox).unwrap()["pending"], false);
        assert_eq!(
            delta(Some("invalid")).pointer(inbox),
            unknown["result"].pointer(inbox)
        );
    }
    let run = |reader: &str, revision: Option<&str>, batch: Option<&str>, history: bool| {
        let mut cmd = cli();
        cmd.args([
            if batch.is_some() { "ack" } else { "events" },
            "one",
            "--state-dir",
        ])
        .arg(state.path());
        if let Some(value) = batch {
            cmd.args(["--batch", value]);
        }
        if history {
            cmd.arg("--history");
        }
        observe(reader, revision, cmd)
    };
    let page = run("lead", first, None, false).unwrap();
    let batch = Some(page["batch"].as_str().unwrap());
    assert!(page["validThrough"].is_u64());
    assert_eq!(page["items"][0]["kind"], kind);
    assert_eq!(run("lead", first, None, false).unwrap(), page);
    assert!(run("other", first, batch, false).is_none());
    assert!(run("lead", None, batch, false).is_none());
    assert!(run("lead", next, batch, false).is_none());
    assert!(run("lead", Some("invalid"), None, false).is_none());
    let changed = run("lead", next, None, false).unwrap();
    assert_ne!(page["items"], changed["items"]);
    let ack = run("lead", next, changed["batch"].as_str(), false).unwrap();
    assert_eq!(ack["acknowledged"], true);
    assert_eq!(ack.get("validThrough"), Some(&Value::Null));
    assert!(run("lead", next, changed["batch"].as_str(), false).is_none());
    assert_eq!(run("lead", next, None, false).unwrap()["items"], json!([]));
    assert_eq!(run("lead", None, None, true).unwrap()["retained"], 2);
    assert_eq!(run("other", None, None, true).unwrap()["retained"], 0);
}
