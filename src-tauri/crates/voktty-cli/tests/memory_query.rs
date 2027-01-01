use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in voktty_workspace_kit::render_template(
        json!({"project_name":"Test project","created_at":"2026-11-01"})
            .as_object()
            .unwrap(),
    )
    .unwrap()
    {
        let path = dir.path().join(file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, file.text).unwrap();
    }
    fs::write(
        dir.path().join(".voktty/plans/task.md"),
        "# T-42\n## H3\nCheck the queue\n## H4\nOther",
    )
    .unwrap();
    let inbox = dir.path().join(".voktty/mailbox");
    fs::create_dir_all(&inbox).unwrap();
    fs::write(inbox.join("private.md"), "T-42 confidential").unwrap();
    dir
}

fn cli(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .current_dir(root)
        .arg("memory")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    serde_json::from_slice(if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap_or_else(|_| panic!("{output:?}"))
}

#[test]
fn selects_a_milestone_and_detects_changes() {
    let dir = fixture();
    let root = dir.path();
    let result = cli(root, &["brief", "T-42", "--section", "H3"]);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["result"]["items"][0]["text"],
        "## H3\nCheck the queue"
    );
    let digest = result["result"]["digest"].as_str().unwrap();
    let args = ["delta", "T-42", "--section", "H3", "--since", digest];
    assert_eq!(cli(root, &args)["result"]["changed"], false);
    fs::write(root.join(".voktty/CONTEXT.md"), "T-42 updated").unwrap();
    assert_eq!(cli(root, &args)["result"]["changed"], true);
    let response = cli(root, &["query", "T-42"]);
    assert!(!response.to_string().contains("confidential"));
    assert_eq!(response["result"]["matches"], 2);
}

#[test]
fn external_plans_require_matching_opt_in() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join(".voktty/kit.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["plans"]["dir"] = json!("docs/plans");
    fs::write(path, config.to_string()).unwrap();
    fs::create_dir_all(root.join("docs/plans")).unwrap();
    fs::write(root.join("docs/plans/feature.md"), "T-990 external").unwrap();
    assert_ne!(cli(root, &["query", "T-990"])["ok"], true);
    let result = cli(root, &["query", "T-990", "--plans-dir", "docs/plans"]);
    assert_eq!(result["result"]["matches"], 1, "{result}");
}

#[cfg(unix)]
#[test]
fn refuses_linked_documents() {
    let dir = fixture();
    let root = dir.path();
    std::os::unix::fs::symlink("../mailbox/private.md", root.join(".voktty/plans/link.md"))
        .unwrap();
    assert_ne!(cli(root, &["query", "T-42"])["ok"], true);
}

struct DisplayAccess(std::path::PathBuf);

impl voktty_memory_local::MemoryReadAccess for DisplayAccess {
    fn allows_workspace_root(&self, path: &Path) -> bool {
        path == self.0
    }

    fn allows_metadata(&self, path: &Path) -> bool {
        path.starts_with(&self.0)
            || self.0.ancestors().any(|ancestor| {
                let marker = ancestor.join(".voktty");
                path == ancestor || path == marker || path.parent() == Some(marker.as_path())
            })
    }

    fn allows_enumeration(&self, path: &Path) -> bool {
        self.allows_metadata(path)
    }

    fn allows_read(&self, path: &Path) -> bool {
        path.starts_with(&self.0) && !path.starts_with(self.0.join(".voktty/mailbox"))
    }
}

#[test]
fn publishes_once_after_review() {
    use std::io::Write;
    let dir = fixture();
    let run = |options: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(dir.path())
            .args(["memory", "finish", "--json"])
            .args(options)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let agent = format!("dev_{}-2", "a".repeat(122));
        let data = json!({"agent":agent,"task":"T-42","milestone":"H3","base":"unknown","revision":"unknown","deliveredAt":"2026-11-01-1320","state":"partial","tested":"unit","skipped":"e2e","next":"verify","references":".voktty/plans/task.md","risks":"pending"});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap_or_default()
    };
    let preview = run(&["--preview"]);
    let path = dir.path().join(preview["result"]["path"].as_str().unwrap());
    assert!(!path.exists());
    assert!(run(&["--accept-review", "wrong"]).is_null());
    assert!(!path.exists());
    for _ in 0..2 {
        assert_eq!(
            run(&[
                "--accept-review",
                preview["result"]["review"].as_str().unwrap()
            ])["result"]["published"],
            true
        );
        assert!(path.exists());
    }
    let root = dir.path().canonicalize().unwrap();
    let display = voktty_memory_local::read_local_memory_documents(
        &root,
        root.to_str().unwrap(),
        &DisplayAccess(root.clone()),
        &voktty_memory_local::DiscoveryControl::default(),
    )
    .unwrap();
    let documents = serde_json::to_value(display.files).unwrap();
    let files = documents.as_array().unwrap();
    let published: Vec<_> = files
        .iter()
        .filter(|file| file["path"] == preview["result"]["path"])
        .collect();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0]["fact"]["text"], preview["result"]["text"]);
    assert!(files.iter().any(|f| f["path"] == ".voktty/plans/task.md"));
    assert!(!files
        .iter()
        .any(|f| f["path"] == ".voktty/mailbox/private.md"));
    let brief = cli(dir.path(), &["brief", "T-42"]);
    assert_eq!(
        brief["result"]["latestHandoff"]["reference"],
        ".voktty/plans/task.md"
    );
    let digest = brief["result"]["latestHandoff"]["digest"].as_str().unwrap();
    let verify = || cli(dir.path(), &["brief", "T-42", "--handoff", digest]);
    assert_eq!(verify()["ok"], false);
    let original = fs::read_to_string(&path).unwrap();
    let tied = path.with_file_name("2026-11-01-1320-another.md");
    fs::write(&tied, &original).unwrap();
    let ambiguous = cli(dir.path(), &["brief", "T-42"]);
    assert_eq!(ambiguous["result"]["latestHandoff"]["ambiguous"], true);
    assert!(ambiguous["result"]["latestHandoff"]["reference"].is_null());
    assert_eq!(verify()["ok"], false);
    let truncated = original.split("- branch: ").next().unwrap();
    for damaged in [
        truncated.to_owned(),
        format!("{original}- state: delivered\n"),
    ] {
        fs::write(&path, &damaged).unwrap();
        let hash = preview["result"]["review"].as_str().unwrap();
        assert!(run(&["--accept-review", hash]).is_null());
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
    }
}

#[test]
fn truncated_publication_does_not_restore_an_older_verdict() {
    let dir = fixture();
    let root = dir.path();
    let folder = root.join(".voktty/continuity/handoffs");
    fs::create_dir_all(&folder).unwrap();
    let body = "# Handoff v1 · T-4 · H2\n- task: T-4\n- state: delivered\n";
    fs::write(folder.join("2026-10-12-1150-old.md"), body).unwrap();
    let before = cli(root, &["brief", "T-4"]);
    let digest = before["result"]["digest"].as_str().unwrap();
    let path = folder.join(format!("2026-10-12-1200-dev-{}.md", "a".repeat(64)));
    fs::write(&path, body).unwrap();
    assert!(cli(root, &["brief", "T-4"])["result"]["latestHandoff"].is_null());
    let delta = cli(root, &["delta", "T-4", "--since", digest]);
    assert_eq!(delta["result"]["changed"], true);
    assert!(delta["result"]["latestHandoff"].is_null());
    fs::write(path, format!("{body}- integratedAt: unknown\r\n")).unwrap();
    let restored = cli(root, &["brief", "T-4"]);
    assert_eq!(restored["result"]["latestHandoff"]["state"], "delivered");
}

#[test]
fn tied_handoffs_require_selection_within_the_requested_task() {
    let dir = fixture();
    let root = dir.path();
    let folder = ".voktty/continuity/handoffs";
    fs::create_dir_all(root.join(folder)).unwrap();
    let write = |minute, agent, task, state| {
        let path = format!("{folder}/2026-10-12-{minute}-{agent}.md");
        let body = format!(
            "# Handoff v1 · {task} · H2\r\n- task: {task}\r\n- state: {state}\r\n- next: see T-4\r\n"
        );
        fs::write(root.join(&path), body).unwrap();
        path
    };
    write("1150", "older", "T-4", "partial");
    let first = write("1200", "alpha", "T-4", "blocked");
    let other = write("1210", "other", "T-42", "partial");
    let before = cli(root, &["brief", "T-4"]);
    assert_eq!(before["result"]["latestHandoff"]["path"], first);
    let second = write("1200", "beta", "T-4", "delivered");
    write("1215", "invalid", "T-42\n- task: T-4", "partial");
    let brief = cli(root, &["brief", "T-4"]);
    let tie = &brief["result"]["latestHandoff"];
    assert_eq!(
        &cli(root, &["brief", "t-4"])["result"]["latestHandoff"],
        tie
    );
    assert_eq!(
        tie,
        &json!({"ambiguous":true,"candidates":[first,second],"omitted":0})
    );
    let digest = before["result"]["digest"].as_str().unwrap();
    let delta = cli(root, &["delta", "T-4", "--since", digest]);
    assert_eq!(&delta["result"]["latestHandoff"], tie);
    let digest = brief["result"]["digest"].as_str().unwrap();
    let unchanged = cli(root, &["delta", "T-4", "--since", digest]);
    assert!(unchanged["result"]["latestHandoff"].is_null());
    let limited = cli(root, &["brief", "T-4", "--limit", "1", "--budget", "1024"]);
    assert_eq!(limited["result"]["latestHandoff"]["ambiguous"], true);
    assert_eq!(limited["result"]["latestHandoff"]["omitted"], 1);
    assert!(limited.to_string().len() <= 1024);
    assert_eq!(
        cli(root, &["brief", "T-42"])["result"]["latestHandoff"]["path"],
        other
    );
    let newest = write("1220", "alpha", "T-4", "partial");
    let resolved = cli(root, &["brief", "T-4"]);
    assert_eq!(resolved["result"]["latestHandoff"]["path"], newest);
    assert_eq!(resolved["result"]["latestHandoff"]["ambiguous"], false);
}

#[test]
fn handoff_reference_requires_a_single_observed_target_and_spare_budget() {
    let dir = fixture();
    let root = dir.path();
    let path = ".voktty/continuity/handoffs/2026-10-12-1230-dev.md";
    fs::create_dir_all(root.join(".voktty/continuity/handoffs")).unwrap();
    let write = |target: &str| {
        let body = format!(
            "# Handoff v1 · T-45 · H2\n- task: T-45\n- state: blocked\n- references: {target}\n"
        );
        fs::write(root.join(path), body).unwrap();
    };
    for target in [
        path,
        "../private.md",
        ".voktty/mailbox/private.md",
        ".voktty/PROJECT.md\n- references: .voktty/CONTEXT.md",
    ] {
        write(target);
        let brief = cli(root, &["brief", "T-45"]);
        let latest = &brief["result"]["latestHandoff"];
        assert_eq!(latest["state"], "blocked");
        assert!(latest.get("reference").is_none());
    }
    write(".voktty/PROJECT.md\n- task: T-46");
    for task in ["T-45", "T-46"] {
        let brief = cli(root, &["brief", task]);
        assert_eq!(brief["ok"], true);
        assert!(brief["result"]["latestHandoff"].is_null());
    }
    let target = format!(".voktty/plans/{}.md", "a".repeat(160));
    fs::write(root.join(&target), "Evidence").unwrap();
    write(&target);
    let brief = cli(root, &["brief", "T-45"]);
    assert_eq!(brief["result"]["latestHandoff"]["reference"], target);
    let budget = (brief.to_string().len() - 1).to_string();
    let small = cli(root, &["brief", "T-45", "--budget", &budget]);
    assert_eq!(small["result"]["latestHandoff"]["state"], "blocked");
    assert!(small["result"]["latestHandoff"].get("reference").is_none());
}

#[test]
fn team_assignment_requires_desktop_and_never_writes_locally() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::process::Stdio;
    use std::time::Duration;

    let dir = fixture();
    let input = json!({
        "role":"dev","limits":"src","deliverables":"patch","budget":"1h","verification":"unit",
        "reservation":{"agent":"dev","task":"T-42","owner":"session","paths":["src"],
            "resources":[],"updatedAt":"2026-11-01T13:20:00Z"}
    });
    let submit = |address: Option<String>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_voktty-cli"));
        command
            .current_dir(dir.path())
            .args(["memory", "assignment", "--preview", "--json"])
            .env("VOKTTY_AGENT_TOKEN", "a".repeat(32))
            .env("VOKTTY_SESSION_ID", "session")
            .env("VOKTTY_CONTROL_TOKEN", "b".repeat(64))
            .env_remove("VOKTTY_CONTROL_ADDR");
        if let Some(address) = address {
            command.env("VOKTTY_CONTROL_ADDR", address);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    assert!(!submit(None).status.success());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    std::thread::scope(|s| {
        let pending = s.spawn(|| submit(Some(address)));
        let start = std::time::Instant::now();
        let mut stream = loop {
            if let Ok((stream, _)) = listener.accept() {
                break stream;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "memory.assignment");
        assert_eq!(request["caller"]["session_id"], "session");
        assert_eq!(request["params"]["input"], input.to_string());
        let response = json!({"protocol":1,"id":request["id"],"ok":true,"result":{
            "review":"c".repeat(64),"reserved":false,"slots":{}
        }});
        writeln!(stream, "{response}").unwrap();
        let output = pending.join().unwrap();
        assert!(output.status.success());
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["result"]["ownerSource"], "registered");
        assert!(!dir.path().join(".voktty/locks/claims.lock").exists());
    });
}

#[test]
fn assignments_require_review_and_exclude_competitors() {
    use std::io::Write;
    let dir = fixture();
    let data = json!({
        "role":"dev", "limits":"src only", "deliverables":"patch",
        "budget":"1h", "verification":"unit",
        "reservation":{
            "agent":"dev", "task":"T-42", "owner":"dev-1", "paths":["src"],
            "resources":[], "updatedAt":"2026-11-01T13:20:00Z"
        }
    });
    let submit = |options: &[&str], data: &Value| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(dir.path())
            .args(["memory", "assignment", "--json"])
            .args(options)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-fixture"));
        if !output.status.success() {
            assert_eq!(output.status.code(), Some(2));
            assert!(output.stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let run = |args: &[&str]| submit(args, &data);
    let preview = run(&["--preview"]);
    assert_eq!(preview["result"]["ownerSource"], "declared");
    let accept = [
        "--accept-review",
        preview["result"]["review"].as_str().unwrap(),
    ];
    for pointer in ["", "/reservation"] {
        let mut forged = data.clone();
        let fields = forged.pointer_mut(pointer).unwrap();
        fields["agentToken"] = json!("private-fixture");
        fields["ownerSource"] = json!("authenticated");
        assert!(submit(&["--preview"], &forged).is_null());
        assert!(submit(&accept, &forged).is_null());
    }
    let path = dir
        .path()
        .join(".voktty/locks")
        .join(preview["result"]["lock"].as_str().unwrap());
    assert!(!path.exists());
    let applied = run(&accept);
    assert_eq!(applied["result"]["reserved"], true);
    assert_eq!(applied["result"]["ownerSource"], "declared");
    assert!(path.exists());
    let summary = cli(dir.path(), &["brief", "--agent", "dev"]);
    assert_eq!(summary["result"]["worktree"]["assignment"]["task"], "T-42");
    assert!(run(&["--preview"]).is_null());
}

#[test]
fn coordination_dates_git_observations_without_claiming_branch_age() {
    let dir = fixture();
    let root = dir.path();
    let brief = || cli(root, &["brief", "T-42", "--coordination"])["result"].clone();
    assert_eq!(
        brief()["worktree"]["coordination"]["git"],
        json!({"source":"git","scope":"worktree","observedAt":null,"ageSeconds":null})
    );
    assert!(Command::new("git")
        .current_dir(root)
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap()
        .success());
    let first = brief();
    assert_eq!(first["worktree"]["branch"], "main");
    let git = &first["worktree"]["coordination"]["git"];
    assert!(git["observedAt"].is_i64());
    assert_eq!(git.get("ageSeconds"), Some(&Value::Null));
    let digest = first["digest"].as_str().unwrap();
    let delta = cli(
        root,
        &["delta", "T-42", "--coordination", "--since", digest],
    );
    assert_eq!(delta["result"]["changed"], false);
}

#[test]
fn coordination_ages_follow_the_claims_without_changing_the_delta() {
    let dir = fixture();
    let root = dir.path();
    let kit = root.join(".voktty/kit.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&kit).unwrap()).unwrap();
    config["policies"]["resources"] = json!([{"name":"build","slots":2}]);
    fs::write(kit, config.to_string()).unwrap();
    let locks = root.join(".voktty/locks");
    fs::create_dir_all(&locks).unwrap();
    let write = |agent: &str, task: &str, updated: &str| {
        let claim = json!({"agent":agent,"task":task,"owner":agent,"paths":["src"],
            "resources":["build"],"resourceSlots":{"build":1},"updatedAt":updated});
        fs::write(locks.join(format!("{agent}.lock")), claim.to_string()).unwrap();
    };
    write("dev", "T-42", "2000-01-01T00:00:00Z");
    write("peer", "T-43", "1999-12-31T23:59:00Z");
    let brief = || cli(root, &["brief", "T-42", "--coordination"])["result"].clone();
    let first = brief();
    let view = &first["worktree"]["coordination"];
    let age = view["claims"][0]["ageSeconds"].as_i64().unwrap();
    assert_eq!(age, view["observedAt"].as_i64().unwrap() / 1000 - 946684800);
    assert_eq!(view["oldestConflictClaimAgeSeconds"], age + 60);
    assert_eq!(view["resources"][0]["oldestClaimAgeSeconds"], age + 60);
    assert_eq!(view["resources"][0]["observedSlots"], json!([1]));
    assert!(view["resources"][0]["available"].is_null());
    assert_eq!(view["policySource"], ".voktty/kit.json");
    assert_eq!(view["source"], ".voktty/locks");
    let digest = first["digest"].as_str().unwrap();
    let delta = cli(
        root,
        &["delta", "T-42", "--coordination", "--since", digest],
    );
    assert_eq!(delta["result"]["changed"], false);
    for updated in ["2999-01-01T00:00:00Z", "2000-02-31T00:00:00Z"] {
        write("dev", "T-42", updated);
        let changed = brief();
        assert_ne!(changed["digest"], digest);
        let view = &changed["worktree"]["coordination"];
        assert_eq!(view["observed"], true);
        assert_eq!(view["conflictCount"], 1);
        assert_eq!(view["claims"][0].get("ageSeconds"), Some(&Value::Null));
        assert_eq!(
            view.get("oldestConflictClaimAgeSeconds"),
            Some(&Value::Null)
        );
        assert_eq!(
            view["resources"][0].get("oldestClaimAgeSeconds"),
            Some(&Value::Null)
        );
    }
}

#[test]
fn coordination_counts_unslotted_and_inline_claims_without_inventing_slots() {
    let dir = fixture();
    let root = dir.path();
    let kit = root.join(".voktty/kit.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&kit).unwrap()).unwrap();
    config["policies"]["resources"] = json!([{"name":"build","slots":3}]);
    fs::write(kit, config.to_string()).unwrap();
    let locks = root.join(".voktty/locks");
    fs::create_dir_all(&locks).unwrap();
    for (agent, resource, slots, year) in [
        ("first", "Build#2", json!({}), 2001),
        ("second", "build", json!({}), 2000),
        ("third", "build#3", json!({"BUILD":1}), 2001),
        ("fourth", "build#7", json!({}), 2001),
        ("other", "other", json!({"build":3}), 1999),
    ] {
        let claim = json!({"agent":agent,"task":agent,"owner":agent,"paths":[],
            "resources":[resource],"resourceSlots":slots,
            "updatedAt":format!("{year}-01-01T00:00:00Z")});
        fs::write(locks.join(format!("{agent}.lock")), claim.to_string()).unwrap();
    }
    let brief = cli(root, &["brief", "first", "--coordination"]);
    let view = &brief["result"]["worktree"]["coordination"];
    let resource = &view["resources"][0];
    assert_eq!(resource["observedSlots"], json!([1, 2]));
    assert_eq!(resource["claimCount"], 4);
    assert_eq!(resource["available"], Value::Null);
    assert_eq!(
        resource["oldestClaimAgeSeconds"],
        view["observedAt"].as_i64().unwrap() / 1000 - 946684800
    );
}

#[test]
fn coordination_reports_local_contention_and_retires_stale_delta() {
    let dir = fixture();
    let root = dir.path();
    let locks = root.join(".voktty/locks");
    fs::create_dir_all(&locks).unwrap();
    let brief = || cli(root, &["brief", "T-42", "--coordination"]);
    let record = |agent: &str, task: &str, path: &str| {
        let claim = json!({
            "agent":agent,"owner":format!("private-{agent}"),"task":task,
            "paths":[path],"resources":[],"updatedAt":"2026-11-01T13:20:00Z"
        });
        fs::write(locks.join(format!("{agent}.lock")), claim.to_string()).unwrap();
    };
    record("dev", "T-42", "src");
    let first = brief();
    let digest = first["result"]["digest"].as_str().unwrap();
    record("reviewer", "T-43", "src/main.rs");
    let updated = cli(
        root,
        &["delta", "T-42", "--coordination", "--since", digest],
    );
    assert_eq!(updated["result"]["changed"], true);
    let summary = &updated["result"]["worktree"]["coordination"];
    assert_eq!(summary["conflicts"], json!(["src"]), "{summary}");
    assert_eq!(summary["matches"], 1);
    assert!(!updated.to_string().contains("private-"));
    fs::write(locks.join("claims.lock"), "busy").unwrap();
    assert_eq!(
        brief()["result"]["worktree"]["coordination"]["observed"],
        false
    );
    assert!(cli(root, &["brief", "T-42"])["result"]["worktree"]["coordination"].is_null());
    assert_eq!(cli(root, &["query", "T-42", "--coordination"])["ok"], false);
}

#[cfg(unix)]
#[test]
fn linked_reservations_cannot_supply_a_task_or_claim_a_free_resource() {
    let dir = fixture();
    let root = dir.path();
    let locks = root.join(".voktty/locks");
    fs::create_dir_all(&locks).unwrap();
    std::os::unix::fs::symlink("../mailbox/private.md", locks.join("dev.lock")).unwrap();
    let result = cli(root, &["brief", "T-42", "--coordination"]);
    assert_eq!(
        result["result"]["worktree"]["coordination"]["observed"],
        false
    );
    assert!(!result.to_string().contains("confidential"));
    assert_eq!(cli(root, &["brief", "--agent", "dev"])["ok"], false);
}

#[test]
fn receipts_do_not_hide_later_changes() {
    let dir = fixture();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let path = state.path().to_str().unwrap();
    let read = || cli(root, &["events", "dev", "--state-dir", path]);
    let first = read();
    let batch = first["result"]["batch"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"));
    assert_eq!(read(), first);
    fs::write(root.join(".voktty/plans/TRACKING.md"), "updated").unwrap();
    let ack = |consumer| {
        cli(
            root,
            &["ack", consumer, "--state-dir", path, "--batch", batch],
        )
    };
    assert_eq!(ack("other")["ok"], false);
    assert_eq!(ack("dev")["ok"], true);
    assert_eq!(read()["result"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(ack("dev")["ok"], false);
}

#[test]
fn review_distinguishes_unlinked_plans_from_unverified_indexes() {
    let dir = fixture();
    let root = dir.path();
    let plans = root.join(".voktty/plans");
    let index = plans.join("INDEX.md");
    fs::write(plans.join("done.md"), "State: closed\n").unwrap();
    fs::write(plans.join("hold.md"), "State: waiting\n").unwrap();
    fs::write(&index, "[Task](./task.md#H3)\n```\n[Hold](hold.md)\n```\n").unwrap();
    let preview = || cli(root, &["review", "--preview"])["result"].clone();
    let report = preview();
    assert_eq!(report["incomplete"], false);
    assert_eq!(
        report["findings"],
        json!([{"path":".voktty/plans/hold.md","action":"inspect unlinked plan"}])
    );
    let digest = report["digest"].as_str().unwrap();
    fs::write(&index, "[Task](task.md)\n[Hold](hold.md)").unwrap();
    assert_eq!(preview()["total"], 0);
    assert_eq!(
        cli(root, &["review", "--preview", "--since", digest])["ok"],
        false
    );
    fs::write(&index, "```\n[Task](task.md)").unwrap();
    let uncertain = preview();
    assert_eq!(uncertain["incomplete"], true);
    assert_eq!(uncertain["total"], 0);
    fs::remove_file(index).unwrap();
    assert_eq!(preview()["incomplete"], true);
}

#[test]
fn review_limits_unlinked_external_plans_to_the_authorized_directory() {
    let dir = fixture();
    let root = dir.path();
    let kit = root.join(".voktty/kit.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&kit).unwrap()).unwrap();
    config["plans"]["dir"] = json!("docs/plans");
    fs::write(kit, config.to_string()).unwrap();
    fs::create_dir_all(root.join("docs/plans/nested")).unwrap();
    let external = "docs/plans/nested/feature.md";
    fs::write(root.join(external), "State: open\n").unwrap();
    assert_eq!(cli(root, &["review", "--preview"])["ok"], false);
    let args = ["review", "--preview", "--plans-dir", "docs/plans"];
    let report = cli(root, &args);
    assert_eq!(report["result"]["total"], 2);
    assert_eq!(report["result"]["findings"][1]["path"], external);
    fs::write(
        root.join(".voktty/plans/INDEX.md"),
        "[Feature](../../docs/plans/nested/feature.md)",
    )
    .unwrap();
    let linked = cli(root, &args);
    assert_eq!(linked["result"]["total"], 1);
    assert_eq!(
        linked["result"]["findings"][0]["path"],
        ".voktty/plans/task.md"
    );
}

#[test]
fn review_preserves_duplicates() {
    let dir = fixture();
    let root = dir.path();
    let duplicate = root.join(".voktty/plans/other.md");
    std::fs::copy(root.join(".voktty/plans/task.md"), &duplicate).unwrap();
    let report = cli(root, &["review", "--preview"]);
    assert!(report.to_string().contains("duplicateOf"));
    let digest = report["result"]["digest"].as_str().unwrap();
    let verify = ["review", "--preview", "--since", digest];
    assert_eq!(cli(root, &verify), report);
    let other = fixture();
    fs::copy(&duplicate, other.path().join(".voktty/plans/other.md")).unwrap();
    assert_eq!(cli(other.path(), &verify)["ok"], false);
    fs::write(&duplicate, "changed").unwrap();
    assert_eq!(cli(root, &verify)["ok"], false);
    assert!(duplicate.exists());
}

#[test]
fn transfer_keeps_slots_and_invalid_successor_keeps_owner() {
    use voktty_memory_local::coordination::transfer_reservation;
    let dir = fixture();
    let locks = dir.path().join(".voktty/locks");
    fs::create_dir_all(&locks).unwrap();
    let lock = locks.join("task.lock");
    let before=json!({"agent":"dev","task":"T-42","owner":"dev-1","paths":["src"],"resources":["build"],"resourceSlots":{"build":2},"updatedAt":"2026-11-01T13:20:00Z"}).to_string();
    fs::write(&lock, &before).unwrap();
    assert!(transfer_reservation(dir.path(), "task", &before, "dev-1", "dev-2", "").is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), before);
    let transfer =
        |reviewed| transfer_reservation(dir.path(), "task", reviewed, "dev-1", "dev-2", "reviewer");
    let mut changed: Value = serde_json::from_str(&before).unwrap();
    changed["resourceSlots"]["build"] = json!(3);
    let replacement = changed.to_string();
    fs::write(&lock, &replacement).unwrap();
    assert!(transfer(&before).is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), replacement);
    transfer(&replacement).unwrap();
    let after: Value = serde_json::from_slice(&fs::read(lock).unwrap()).unwrap();
    assert_eq!(after["resourceSlots"]["build"], 3);
    assert_eq!(after["owner"], "dev-2");
}

#[test]
fn expands_only_observed_files() {
    let dir = fixture();
    let read = |path| cli(dir.path(), &["query", "--file", path]);
    let response = read(".voktty/plans/task.md");
    assert_eq!(response["result"]["items"][1]["text"], "## H4\nOther");
    assert_eq!(read(".voktty/mailbox/private.md")["ok"], false);
    assert_eq!(read("../outside.md")["ok"], false);
}
