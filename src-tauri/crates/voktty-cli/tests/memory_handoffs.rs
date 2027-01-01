use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use voktty_workspace_kit::handoff_plan::plan_handoff;

#[test]
fn history_preserves_competing_reports_and_rejects_stale_pages() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let run = |args: &[&str], success: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(root)
            .arg("memory")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), success);
        if !success {
            assert!(output.stdout.is_empty());
            return Value::Null;
        }
        assert!(output.stdout.len() <= 1024 || args[0] == "init");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take()
    };
    run(&["init"], true);
    let tracking = root.join(".voktty/plans/TRACKING.md");
    let before = fs::read(&tracking).unwrap();
    let publish = |task: &str, agent: &str, time: &str, state: &str| {
        let v = json!({
            "task":task,"agent":agent,"milestone":"H1","state":state,
            "deliveredAt":format!("2026-01-01-{time}"),"revision":"unknown","base":"unknown",
            "tested":"unit","skipped":"e2e","risks":"none","next":"see T-4",
            "references":".voktty/PROJECT.md"
        });
        let plan = plan_handoff(
            v.to_string().as_bytes(),
            Path::new("repo"),
            &json!({}),
            &BTreeMap::new(),
            None,
            |_| None,
        )
        .unwrap();
        let target = root.join(plan.path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, plan.text).unwrap();
        target
    };
    let page = |task: &str, cursor: Option<&str>, success| {
        let mut args = vec![
            "query",
            "--handoffs",
            task,
            "--budget",
            "1024",
            "--limit",
            "1",
        ];
        if let Some(value) = cursor {
            args.extend(["--cursor", value]);
        }
        run(&args, success)
    };
    let other = publish("T-42", "dev", "1250", "partial");
    publish("T-4 · follow up", "dev", "1301", "blocked");
    assert_eq!(page("T-4 · follow up", None, true)["matches"], 1);
    fs::write(
        other.with_file_name("2026-01-01-1300-example.md"),
        "Example\n```\n- task: T-4\n```",
    )
    .unwrap();
    assert_eq!(page("T-4", None, true)["matches"], 0);
    let older = publish("T-4", "dev", "1200", "partial");
    let first = publish("T-4", "dev", "1210", "blocked");
    publish("T-4", "lead", "1210", "delivered");
    let start = page("t-4", None, true);
    assert_eq!(start["matches"], 3);
    assert_eq!(start["conflicts"], 0);
    assert_eq!(start["items"][0]["tied"], true);
    assert_eq!(start["items"][0]["state"], "delivered");
    let cursor = start["cursor"].as_str().unwrap();
    page("T-42", Some(cursor), false);
    let second = page("t-4", Some(cursor), true);
    assert_eq!(second["items"][0]["tied"], true);
    assert_eq!(second["items"][0]["state"], "blocked");
    let last = page("t-4", second["cursor"].as_str(), true);
    assert_eq!(last["items"][0]["tied"], false);
    assert!(last["cursor"].is_null());
    let duplicate = first.with_file_name("2026-01-01-1220-copy.md");
    fs::copy(&first, &duplicate).unwrap();
    page("t-4", Some(cursor), false);
    let conflicts = page("T-4", None, true);
    assert_eq!(conflicts["conflicts"], 2);
    let copy = &conflicts["items"][0];
    assert_eq!(copy["duplicateId"], true);
    assert_eq!(copy["invalid"], true);
    assert!(copy.get("state").is_none());
    fs::write(
        &duplicate,
        fs::read_to_string(&older)
            .unwrap()
            .replace("partial", "blocked"),
    )
    .unwrap();
    assert_eq!(page("T-4", None, true)["conflicts"], 2);
    fs::write(&duplicate, "# Handoff v1 · T-4 · H3\n\n- id: cut").unwrap();
    let cut = page("T-4", None, true);
    assert_eq!(cut["conflicts"], 1);
    assert_eq!(cut["items"][0]["invalid"], true);
    assert!(cut["items"][0].get("state").is_none());
    fs::write(
        &duplicate,
        "# Handoff v1 · T-42 · H3\n\n```\n- task: T-4\n```",
    )
    .unwrap();
    assert_eq!(page("T-4", None, true)["matches"], 3);
    assert_eq!(fs::read(tracking).unwrap(), before);
    run(&["query", "--handoffs", "T-4", "--archive"], false);
    run(&["brief", "--handoffs", "T-4"], false);
}
