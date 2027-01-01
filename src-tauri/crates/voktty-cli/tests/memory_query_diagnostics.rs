use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn strict_query_diagnoses_absence_ambiguity_and_incomplete_output() {
    let project = tempfile::tempdir().unwrap();
    let run = |args: &[&str], code: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(project.path())
            .arg("memory")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code));
        let response = if code == 0 {
            &output.stdout
        } else {
            assert!(output.stdout.is_empty());
            &output.stderr
        };
        serde_json::from_slice::<Value>(response).unwrap()
    };
    run(&["init"], 0);
    let path = ".voktty/plans/diagnostics.md";
    fs::write(
        project.path().join(path),
        format!(
            "## H1\nT-435\n## H1\nT-435\n## H2\n{}\n",
            "wide".repeat(900)
        ),
    )
    .unwrap();
    let query = |args: &[&str], code| {
        let mut command = vec!["query", "--file", path, "--require-complete"];
        command.extend_from_slice(args);
        run(&command, code)
    };
    for (args, expected) in [
        (vec!["T-43"], "memory_no_match"),
        (vec!["--section", "H1", "--limit", "1"], "memory_ambiguous"),
        (
            vec!["--section", "H2", "--budget", "1024"],
            "memory_incomplete",
        ),
        (vec!["--limit", "1"], "memory_incomplete"),
    ] {
        let reply = query(&args, 5);
        assert_eq!(reply["error"]["code"], expected);
        assert!(reply.get("result").is_none());
    }
    let ordinary = run(
        &[
            "query",
            "--file",
            path,
            "--section",
            "H2",
            "--budget",
            "6144",
        ],
        0,
    );
    assert_eq!(query(&["--section", "H2", "--budget", "6144"], 0), ordinary);
    query(&["--cursor", "x"], 2);
    run(&["brief", "T-435", "--require-complete"], 2);
}
