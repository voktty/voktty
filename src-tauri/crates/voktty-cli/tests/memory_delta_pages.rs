use serde_json::Value;
use std::process::Command;

#[test]
fn unchanged_digest_preserves_access_to_unread_pages() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(dir.path())
            .arg("memory")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].take()
    };
    run(&["init"]);
    std::fs::write(
        dir.path().join(".voktty/plans/pages.md"),
        "# T-92 first\nOne\n# T-92 second\nTwo\n",
    )
    .unwrap();
    let brief = run(&["brief", "T-92", "--limit", "1"]);
    let digest = brief["digest"].as_str().unwrap();
    let cursor = brief["cursor"].as_str().unwrap();
    let mut args = vec!["delta", "T-92", "--limit", "1", "--since", digest];
    let unchanged = run(&args);
    assert_eq!(unchanged["changed"], false);
    assert_eq!(unchanged["cursor"], cursor);
    assert!(unchanged["items"].as_array().unwrap().is_empty());
    args.extend(["--cursor", cursor]);
    let second = run(&args);
    assert_eq!(second["changed"], false);
    assert_eq!(second["items"][0]["text"], "# T-92 second\nTwo");
    assert!(second["cursor"].is_null());
}
