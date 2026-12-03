use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;

fn run_cli(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .arg("--json")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn migrate_preview_is_non_destructive_and_applies_396_file_fixture_then_passes_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();

    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);

    fs::create_dir_all(root.join("PROMPTS/planes/encargos")).unwrap();
    fs::create_dir_all(root.join("PROMPTS/continuidad/relevos")).unwrap();
    fs::create_dir_all(root.join(".claude/skills")).unwrap();
    fs::write(
        root.join(".claude/skills/deploy.md"),
        "Read PROMPTS/iniciar.txt first.\nThen update PROMPTS/planes/SEGUIMIENTO.md.\n",
    )
    .unwrap();
    fs::write(
        root.join("PROMPTS/CONTEXTO_ACTUAL.md"),
        "# Contexto\n\n## Decisiones\n- Keep single lock per browser profile.\n",
    )
    .unwrap();
    fs::write(
        root.join("PROMPTS/planes/SEGUIMIENTO.md"),
        "# Seguimiento\n\n## Up next\n- Audit mail retries\n- [T-5] Existing task\n\n## Pendiente dueño\n- Approve production cutover\n",
    )
    .unwrap();
    fs::write(root.join("PROMPTS/planes/INDICE.md"), "# Indice\n").unwrap();
    for i in 0..340 {
        fs::write(
            root.join(format!("PROMPTS/planes/encargos/2026-11-plan-{i:03}.md")),
            format!("# Plan {i}\nState: open\n"),
        )
        .unwrap();
    }
    for i in 0..53 {
        fs::write(
            root.join(format!(
                "PROMPTS/continuidad/relevos/2026-10-{:02}-worker-{i:02}.md",
                (i % 28) + 1
            )),
            format!("# Handoff {i}\nDone.\n"),
        )
        .unwrap();
    }

    // Initialize schema 2 kit first (with external plans.dir supported).
    let init_preview = run_cli(
        &root,
        &[
            "memory",
            "init",
            "--project",
            root.to_str().unwrap(),
            "--activation",
            "pending",
            "--preview",
        ],
    );
    assert!(init_preview.status.success());
    let init_json: Value = serde_json::from_slice(&init_preview.stdout).unwrap();
    let init_digest = init_json["result"]["planDigest"].as_str().unwrap();

    let init_apply = run_cli(
        &root,
        &[
            "memory",
            "init",
            "--project",
            root.to_str().unwrap(),
            "--activation",
            "pending",
            "--accept-plan",
            init_digest,
        ],
    );
    assert!(
        init_apply.status.success(),
        "{}",
        String::from_utf8_lossy(&init_apply.stderr)
    );

    // 1. Preview migration without writing anything.
    let preview = run_cli(
        &root,
        &[
            "memory",
            "migrate",
            "--project",
            root.to_str().unwrap(),
            "--from",
            "PROMPTS",
            "--plans-dir",
            "PROMPTS/planes/encargos",
            "--preview",
        ],
    );
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview_json: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let stats = &preview_json["result"]["stats"];
    assert_eq!(stats["totalSourceFiles"], 396);
    assert_eq!(stats["classifiedFiles"], 396);
    assert_eq!(stats["unclassifiedFiles"], 0);
    assert_eq!(stats["legacyReferenceCount"], 2);
    let digest = preview_json["result"]["planDigest"].as_str().unwrap();

    // Ensure preview wrote zero migrated tracking items yet.
    let tracking_before = fs::read_to_string(root.join(".voktty/plans/TRACKING.md")).unwrap();
    assert!(!tracking_before.contains("[T-6] Audit mail retries"));

    // Wrong digest is refused cleanly.
    let bad = run_cli(
        &root,
        &[
            "memory",
            "migrate",
            "--project",
            root.to_str().unwrap(),
            "--from",
            "PROMPTS",
            "--plans-dir",
            "PROMPTS/planes/encargos",
            "--accept-plan",
            &"0".repeat(64),
        ],
    );
    assert!(!bad.status.success());

    // 2. Apply with reviewed digest.
    let applied = run_cli(
        &root,
        &[
            "memory",
            "migrate",
            "--project",
            root.to_str().unwrap(),
            "--from",
            "PROMPTS",
            "--plans-dir",
            "PROMPTS/planes/encargos",
            "--accept-plan",
            digest,
        ],
    );
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let tracking_after = fs::read_to_string(root.join(".voktty/plans/TRACKING.md")).unwrap();
    assert!(tracking_after.contains("[T-6] Audit mail retries"));
    assert!(tracking_after.contains("[T-5] Existing task"));
    assert!(tracking_after.contains("[Q-1] Approve production cutover"));
    let context_after = fs::read_to_string(root.join(".voktty/CONTEXT.md")).unwrap();
    assert!(context_after.contains("[D-1] Keep single lock per browser profile."));

    // 3. Commit baseline and run `voktty memory check` across all 340+ external plans!
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "migrated memory"]);

    let check = run_cli(
        &root,
        &["memory", "check", "--project", root.to_str().unwrap()],
    );
    assert!(
        check.status.success(),
        "check failed: {}\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let check_json: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check_json["result"]["passed"], true);
}

#[test]
fn migrate_splits_oversized_legacy_startup_documents_and_passes_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);

    fs::create_dir_all(root.join("PROMPTS/continuidad")).unwrap();
    fs::create_dir_all(root.join("PROMPTS/planes")).unwrap();
    for (rel, lines) in [
        ("iniciar.txt", 8_000),
        ("INDICE.md", 20),
        ("continuidad/SNAPSHOT_ACTUAL.md", 10_000),
    ] {
        let mut contents = String::from("# Legacy memory\n\n");
        contents.push_str(&"A historical note kept for migration.\n".repeat(lines));
        fs::write(root.join("PROMPTS").join(rel), contents).unwrap();
    }
    fs::write(
        root.join("PROMPTS/planes/PLAN_DEMO.md"),
        "# Plan Demo\nState: open\n",
    )
    .unwrap();

    let init_preview = run_cli(
        &root,
        &["memory", "init", "--project", root.to_str().unwrap(), "--preview"],
    );
    let init_digest = serde_json::from_slice::<Value>(&init_preview.stdout).unwrap()["result"]
        ["planDigest"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(run_cli(
        &root,
        &[
            "memory",
            "init",
            "--project",
            root.to_str().unwrap(),
            "--accept-plan",
            &init_digest
        ]
    )
    .status
    .success());

    let preview = run_cli(
        &root,
        &[
            "memory",
            "migrate",
            "--project",
            root.to_str().unwrap(),
            "--from",
            "PROMPTS",
            "--preview",
        ],
    );
    assert!(preview.status.success());
    let pjson: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(pjson["result"]["stats"]["unclassifiedFiles"], 0);
    let digest = pjson["result"]["planDigest"].as_str().unwrap();

    let applied = run_cli(
        &root,
        &[
            "memory",
            "migrate",
            "--project",
            root.to_str().unwrap(),
            "--from",
            "PROMPTS",
            "--accept-plan",
            digest,
        ],
    );
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    // Both oversized startup files must be split below 256 KiB.
    for f in pjson["result"]["generatedFiles"].as_array().unwrap() {
        assert!(f["bytes"].as_u64().unwrap() <= 256 * 1024);
    }

    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "voktty prompts migrated"]);
    let check = run_cli(
        &root,
        &["memory", "check", "--project", root.to_str().unwrap()],
    );
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let cjson: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(cjson["result"]["passed"], true);
}
