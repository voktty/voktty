use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn assignment_cannot_claim_a_slot_with_unknown_free_memory() {
    let dir = tempfile::tempdir().unwrap();
    let cli = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_voktty-cli"));
        command.current_dir(dir.path()).arg("memory");
        command
    };
    assert!(cli().arg("init").output().unwrap().status.success());
    let path = dir.path().join(".voktty/kit.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["policies"]["resources"] = json!([{"name":"build","slots":2,"minFreeMemGb":4}]);
    std::fs::write(path, config.to_string()).unwrap();
    for (resource, allowed) in [("build", false), ("BUILD#2", false), ("test", true)] {
        let mut child = cli()
            .args(["assignment", "--preview", "--json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({
            "role":"dev","limits":"src","deliverables":"patch","budget":"1h","verification":"unit",
            "reservation":{"agent":"dev","task":"T-1","owner":"dev-1","paths":["src"],
                "resources":[resource],"updatedAt":"2026-11-01T13:20:00Z"}
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.success(), allowed, "{output:?}");
        if !allowed {
            assert!(String::from_utf8_lossy(&output.stderr).contains("free memory observation"));
        }
    }
}
