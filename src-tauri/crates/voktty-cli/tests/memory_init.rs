#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use voktty_workspace_kit::{prepare_deployment, render_template, resource, PathFact, RootLinks};

struct Fixture {
    _dir: tempfile::TempDir,
    project: PathBuf,
    data: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let project = dir.path().join("project space");
        fs::create_dir(&project).unwrap();
        let data = dir.path().join("private-data");
        Self {
            _dir: dir,
            project,
            data,
        }
    }
    fn init(&self, extra: &[&str]) -> Output {
        self.invoke(extra, true)
    }
    fn invoke(&self, extra: &[&str], json: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_voktty-cli"));
        command
            .current_dir(&self.project)
            .env("XDG_DATA_HOME", &self.data)
            .env("VOKTTY_CONTROL_ADDR", "invalid-fixture-endpoint")
            .env_remove("VOKTTY_CONTROL_TOKEN")
            .args(["memory", "init", "--project"])
            .arg(&self.project)
            .args([
                "--set",
                "project_name=CLI fixture",
                "--set",
                "created_at=2026-10-31",
            ])
            .args(extra)
            .stdin(Stdio::null());
        if json {
            command.arg("--json");
        }
        command.output().unwrap()
    }
}
fn result(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    value["result"].clone()
}
fn error(output: &Output, code: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let value: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(value["error"]["code"], code, "{value}");
}

#[test]
fn bare_initialization_uses_the_current_folder_and_links_agents_without_private_state() {
    let f = Fixture::new();
    fs::write(&f.data, b"unusable global state").unwrap();
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(&f.project)
            .env("XDG_DATA_HOME", &f.data)
            .args(["memory", "init", "--json"])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    result(&invoke());
    assert!(f.project.join("AGENTS.md").exists());
    assert!(f.project.join("CLAUDE.md").exists());
    let config: Value =
        serde_json::from_slice(&fs::read(f.project.join(".voktty/kit.json")).unwrap()).unwrap();
    assert_eq!(config["project"], "project space");
    assert_eq!(result(&invoke())["created"], json!([]));
    assert_eq!(fs::read(&f.data).unwrap(), b"unusable global state");
}

#[test]
fn preview_is_read_only_for_the_project_and_explicit_creation_matches_the_shared_plan() {
    let f = Fixture::new();
    let preview = result(&f.init(&["--preview"]));
    assert_eq!(preview["planDigest"].as_str().unwrap().len(), 64);
    assert_eq!(fs::read_dir(&f.project).unwrap().count(), 0);
    let published = result(&f.init(&[
        "--yes",
        "--accept-plan",
        preview["planDigest"].as_str().unwrap(),
    ]));
    assert_eq!(published["contextActivated"], false);
    assert_eq!(published["capturesActivated"], false);
    assert_eq!(published["policyChanged"], false);
    let files = render_template(
        json!({"project_name":"CLI fixture","created_at":"2026-10-31"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    let facts: BTreeMap<_, _> = files
        .iter()
        .map(|file| (file.path.clone(), PathFact::Absent))
        .chain([(".voktty/kit.lock.json".into(), PathFact::Absent)])
        .collect();
    let manifest: Value = serde_json::from_str(resource("manifest.json").unwrap()).unwrap();
    let expected = prepare_deployment(
        manifest["version"].as_str().unwrap(),
        &files,
        &facts,
        RootLinks {
            agents: true,
            claude: true,
        },
    )
    .unwrap();
    for entry in &expected.plan.entries {
        assert_eq!(
            fs::read_to_string(f.project.join(&entry.path)).unwrap(),
            entry.proposed
        );
    }
    assert_eq!(
        published["created"].as_array().unwrap().len(),
        expected.plan.entries.len() + 1
    );
    assert_eq!(
        published["cleaned"],
        json!([".voktty/.initialization.json"])
    );
    assert!(!f.project.join(".voktty/.initialization.json").exists());
    assert!(f.project.join("AGENTS.md").exists());
    assert!(f.project.join("CLAUDE.md").exists());
    assert!(!f.data.exists());
    let again = result(&f.init(&["--yes"]));
    assert_eq!(again["created"], json!([]));
    assert_eq!(
        again["skipped"].as_array().unwrap().len(),
        expected.plan.entries.len()
    );
}

#[test]
fn explicit_project_creation_preserves_separate_ancestor_and_descendant_kits() {
    for parent_first in [true, false] {
        let f = Fixture::new();
        let child = f.project.join("nested");
        fs::create_dir(&child).unwrap();
        let other = Fixture {
            _dir: tempfile::tempdir().unwrap(),
            project: child.clone(),
            data: f.data.clone(),
        };
        let (first, second) = if parent_first {
            (&f, &other)
        } else {
            (&other, &f)
        };
        result(&first.init(&["--yes"]));
        let first_config = fs::read(first.project.join(".voktty/kit.json")).unwrap();
        result(&second.init(&["--yes"]));
        assert!(second.project.join(".voktty/kit.json").exists());
        assert!(first.project.join(".voktty/kit.json").exists());
        assert_eq!(
            fs::read(first.project.join(".voktty/kit.json")).unwrap(),
            first_config
        );
    }
}

#[test]
fn unusable_application_data_does_not_block_creation_reuse_or_repair() {
    let f = Fixture::new();
    fs::write(&f.data, b"unusable application data sentinel").unwrap();
    let flags = ["--yes", "--link-agents", "--link-claude"];
    result(&f.init(&flags));
    fs::write(
        f.project.join(".voktty/CONTEXT.md"),
        "Current project facts\n",
    )
    .unwrap();
    fs::create_dir_all(f.project.join(".voktty/sessions")).unwrap();
    fs::write(f.project.join(".voktty/sessions/kept.bin"), [0, 255]).unwrap();
    assert_eq!(result(&f.init(&flags))["created"], json!([]));
    fs::remove_file(f.project.join("AGENTS.md")).unwrap();
    let link_only = result(&f.init(&flags));
    assert!(link_only["created"]
        .as_array()
        .unwrap()
        .contains(&json!("AGENTS.md")));
    assert!(!link_only["created"]
        .as_array()
        .unwrap()
        .contains(&json!(".voktty/RULES.md")));
    fs::remove_file(f.project.join(".voktty/RULES.md")).unwrap();
    fs::remove_file(f.project.join("AGENTS.md")).unwrap();
    let repaired = result(&f.init(&flags));
    assert!(repaired["created"]
        .as_array()
        .unwrap()
        .contains(&json!(".voktty/RULES.md")));
    assert!(repaired["created"]
        .as_array()
        .unwrap()
        .contains(&json!("AGENTS.md")));
    assert_eq!(
        fs::read(f.project.join(".voktty/CONTEXT.md")).unwrap(),
        b"Current project facts\n"
    );
    assert_eq!(
        fs::read(f.project.join(".voktty/sessions/kept.bin")).unwrap(),
        [0, 255]
    );
    assert_eq!(
        fs::read(&f.data).unwrap(),
        b"unusable application data sentinel"
    );
}

#[test]
fn initialization_never_opens_or_changes_existing_global_state() {
    let f = Fixture::new();
    for name in ["app.voktty.voktty", "dev.voktty"] {
        let parent = f.data.join(name).join("project-memory");
        fs::create_dir_all(&parent).unwrap();
        fs::write(parent.join("memory-local.json"), b"opaque preferences").unwrap();
        fs::write(parent.join("memory-deployment.json"), b"opaque recovery").unwrap();
    }
    result(&f.init(&["--preview"]));
    result(&f.init(&["--yes"]));
    for name in ["app.voktty.voktty", "dev.voktty"] {
        let parent = f.data.join(name).join("project-memory");
        assert_eq!(
            fs::read(parent.join("memory-local.json")).unwrap(),
            b"opaque preferences"
        );
        assert_eq!(
            fs::read(parent.join("memory-deployment.json")).unwrap(),
            b"opaque recovery"
        );
        assert_eq!(fs::read_dir(parent).unwrap().count(), 2);
    }
}

#[test]
fn private_ignore_migration_requires_exact_review_and_preserves_reserved_binary_data() {
    let f = Fixture::new();
    fs::create_dir_all(f.project.join(".voktty/sessions")).unwrap();
    fs::write(f.project.join(".voktty/.gitignore"), "*\r\n").unwrap();
    fs::write(f.project.join(".voktty/sessions/kept.bin"), [0, 255, 7]).unwrap();
    error(&f.init(&[]), "memory_review_required");
    error(&f.init(&["--yes"]), "memory_review_required");
    assert!(!f.project.join(".voktty/INIT.md").exists());
    assert_eq!(
        fs::read(f.project.join(".voktty/.gitignore")).unwrap(),
        b"*\r\n"
    );
    let review = result(&f.init(&["--preview"]));
    let report = result(&f.init(&["--accept-plan", review["planDigest"].as_str().unwrap()]));
    assert_eq!(report["migrated"], json!([".voktty/.gitignore"]));
    assert_eq!(
        fs::read(f.project.join(".voktty/sessions/kept.bin")).unwrap(),
        [0, 255, 7]
    );
}

#[test]
fn default_root_links_preserve_existing_rules_and_refuse_stale_acceptance() {
    let f = Fixture::new();
    fs::write(
        f.project.join("AGENTS.md"),
        "Existing rules\r\nReglas propias\r\n",
    )
    .unwrap();
    fs::write(f.project.join("CLAUDE.md"), "Claude rules\n").unwrap();
    let flags = ["--link-agents", "--link-claude"];
    error(
        &f.init(&[flags[0], flags[1], "--yes"]),
        "memory_review_required",
    );
    let initial = result(&f.init(&[flags[0], flags[1], "--preview"]));
    fs::write(f.project.join("AGENTS.md"), "Changed owner rules\r\n").unwrap();
    error(
        &f.init(&[
            flags[0],
            flags[1],
            "--yes",
            "--accept-plan",
            initial["planDigest"].as_str().unwrap(),
        ]),
        "memory_changed",
    );
    assert!(!f.project.join(".voktty").exists());
    let fresh = result(&f.init(&[flags[0], flags[1], "--preview"]));
    result(&f.init(&[
        flags[0],
        flags[1],
        "--yes",
        "--accept-plan",
        fresh["planDigest"].as_str().unwrap(),
    ]));
    assert!(fs::read_to_string(f.project.join("AGENTS.md"))
        .unwrap()
        .starts_with("Changed owner rules\r\n"));
    assert!(fs::read_to_string(f.project.join("CLAUDE.md"))
        .unwrap()
        .starts_with("Claude rules\n"));
    assert!(fs::read_to_string(f.project.join("CLAUDE.md"))
        .unwrap()
        .contains("@AGENTS.md"));
}

#[test]
fn a_replaced_root_cannot_reuse_the_same_review_digest() {
    let f = Fixture::new();
    let preview = result(&f.init(&["--preview"]));
    let original = f.project.with_extension("old");
    fs::rename(&f.project, &original).unwrap();
    fs::create_dir(&f.project).unwrap();
    error(
        &f.init(&[
            "--yes",
            "--accept-plan",
            preview["planDigest"].as_str().unwrap(),
        ]),
        "memory_changed",
    );
    assert_eq!(fs::read_dir(&f.project).unwrap().count(), 0);
    assert_eq!(fs::read_dir(original).unwrap().count(), 0);
}

#[test]
fn unknown_conflicts_and_links_cannot_be_overwritten_by_yes_or_a_digest() {
    let f = Fixture::new();
    fs::create_dir(f.project.join(".voktty")).unwrap();
    fs::write(f.project.join(".voktty/INIT.md"), "Foreign instructions").unwrap();
    error(
        &f.init(&["--yes", "--accept-plan", &"0".repeat(64)]),
        "memory_file_conflict",
    );
    assert_eq!(
        fs::read_to_string(f.project.join(".voktty/INIT.md")).unwrap(),
        "Foreign instructions"
    );
    assert!(!f.project.join(".voktty/kit.json").exists());
    let linked = Fixture::new();
    std::os::unix::fs::symlink(&f.project, linked.project.join(".voktty")).unwrap();
    assert!(!linked.init(&["--yes"]).status.success());
    assert!(fs::symlink_metadata(linked.project.join(".voktty"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn invalid_values_and_conflicting_flags_do_not_initialize_private_state() {
    for flags in [
        vec!["--yes", "--preview"],
        vec!["--yes", "--set", "kit_version=999"],
        vec!["--yes", "--set", "language=not valid"],
        vec!["--accept-plan", "bad"],
    ] {
        let f = Fixture::new();
        let output = f.init(&flags);
        assert_eq!(output.status.code(), Some(2));
        error(&output, "usage");
        assert!(!f.data.exists());
    }
}

#[test]
fn human_preview_escapes_terminal_and_direction_controls_in_repository_text() {
    let f = Fixture::new();
    fs::write(
        f.project.join("AGENTS.md"),
        "Owner rule\n\u{1b}]52;bad\u{7}\u{202e}spoof\r\n",
    )
    .unwrap();
    let output = f.invoke(&["--preview", "--link-agents"], false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains('\u{202e}'));
    assert!(text.contains("\\u{1b}"));
    assert!(text.contains("\\u{202e}"));
    assert!(!f.project.join(".voktty").exists());
}

#[test]
fn preview_detects_master_branch_package_scripts_and_agents_path_with_seed_fallback() {
    let detected = Fixture::new();
    fs::create_dir_all(detected.project.join(".git")).unwrap();
    fs::write(
        detected.project.join(".git/HEAD"),
        "ref: refs/heads/master\n",
    )
    .unwrap();
    fs::write(
        detected.project.join("package.json"),
        r#"{"scripts":{"lint":"eslint .","test":"vitest run"}}"#,
    )
    .unwrap();
    fs::write(
        detected.project.join("AGENTS.md"),
        "# Existing instructions\n",
    )
    .unwrap();

    let preview = result(&detected.init(&["--preview"]));
    let entries = preview["deployment"]["entries"].as_array().unwrap();
    let kit_entry = entries
        .iter()
        .find(|entry| entry["path"] == ".voktty/kit.json")
        .unwrap();
    let kit: Value = serde_json::from_str(kit_entry["proposed"].as_str().unwrap()).unwrap();
    assert_eq!(kit["values"]["primary_branch"], "master");
    assert_eq!(kit["values"]["verify_commands"], "npm run lint\nnpm test");

    let rules_entry = entries
        .iter()
        .find(|entry| entry["path"] == ".voktty/RULES.md")
        .unwrap();
    assert!(rules_entry["proposed"]
        .as_str()
        .unwrap()
        .contains("`master`"));

    let tracking_entry = entries
        .iter()
        .find(|entry| entry["path"] == ".voktty/plans/TRACKING.md")
        .unwrap();
    let tracking = tracking_entry["proposed"].as_str().unwrap();
    assert!(tracking.contains("[T-1]"));
    assert!(tracking.contains("AGENTS.md"));
    assert!(!detected.project.join(".voktty").exists());

    // Without a manifest or git HEAD, seed defaults remain untouched.
    let empty = Fixture::new();
    let empty_preview = result(&empty.init(&["--preview"]));
    let empty_kit_entry = empty_preview["deployment"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == ".voktty/kit.json")
        .unwrap();
    let empty_kit: Value =
        serde_json::from_str(empty_kit_entry["proposed"].as_str().unwrap()).unwrap();
    assert_eq!(empty_kit["values"]["primary_branch"], "main");
    assert_eq!(
        empty_kit["values"]["verify_commands"],
        "# Add the type check, lint and test commands of this project here."
    );
}

#[test]
fn worktree_project_owned_pending_init_and_explicit_activation_preserve_existing_rules() {
    let base = Fixture::new();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&base.project, &["init", "-q", "-b", "base"]);
    git(&base.project, &["config", "user.name", "Test"]);
    git(&base.project, &["config", "user.email", "test@example.com"]);
    let original_agents = "# Project Rules\nAntes de hacer push a master espera confirmación.\nLa batería de tests usa cerrojo compartido.\n";
    fs::write(base.project.join("AGENTS.md"), original_agents).unwrap();
    git(&base.project, &["add", "AGENTS.md"]);
    git(
        &base.project,
        &["commit", "--no-gpg-sign", "-q", "-m", "initial"],
    );

    let wt_parent = tempfile::tempdir().unwrap();
    fs::set_permissions(wt_parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let wt_dir = wt_parent.path().join("wt-master");
    git(
        &base.project,
        &["worktree", "add", "-b", "master", wt_dir.to_str().unwrap()],
    );

    let run_cli = |dir: &std::path::Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
            .current_dir(dir)
            .env("XDG_DATA_HOME", &base.data)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };

    let preview = result(&run_cli(
        &wt_dir,
        &[
            "memory",
            "init",
            "--project",
            wt_dir.to_str().unwrap(),
            "--set",
            "project_name=ForgeNEX",
            "--set",
            "created_at=2026-12-02",
            "--push-policy",
            "after-release",
            "--production-policy",
            "delegated:deployer",
            "--rules-mode",
            "project-owned",
            "--activation",
            "pending",
            "--overlaps",
            "--preview",
            "--json",
        ],
    ));
    let overlaps = preview["ruleOverlaps"].as_array().unwrap();
    assert!(overlaps
        .iter()
        .any(|o| o["ruleId"] == "push-approval" && o["agentsLine"] == 2));
    assert!(overlaps
        .iter()
        .any(|o| o["ruleId"] == "heavy-tests" && o["agentsLine"] == 3));

    // Pending activation leaves AGENTS.md completely untouched even on init.
    let published = result(&run_cli(
        &wt_dir,
        &[
            "memory",
            "init",
            "--project",
            wt_dir.to_str().unwrap(),
            "--set",
            "project_name=ForgeNEX",
            "--set",
            "created_at=2026-12-02",
            "--push-policy",
            "after-release",
            "--production-policy",
            "delegated:deployer",
            "--rules-mode",
            "project-owned",
            "--activation",
            "pending",
            "--accept-plan",
            preview["planDigest"].as_str().unwrap(),
            "--json",
        ],
    ));
    assert!(!published["created"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "AGENTS.md"));
    assert_eq!(
        fs::read_to_string(wt_dir.join("AGENTS.md")).unwrap(),
        original_agents
    );

    let kit: Value =
        serde_json::from_slice(&fs::read(wt_dir.join(".voktty/kit.json")).unwrap()).unwrap();
    assert_eq!(kit["schema"], 2);
    assert_eq!(kit["values"]["primary_branch"], "master");
    assert_eq!(kit["policies"]["push"], "after-release");
    assert_eq!(kit["policies"]["production"], "delegated:deployer");
    assert_eq!(kit["rules"]["mode"], "project-owned");
    assert_eq!(kit["activation"], "pending");

    let rules = fs::read_to_string(wt_dir.join(".voktty/RULES.md")).unwrap();
    assert!(rules.contains("../AGENTS.md"));
    assert!(rules.contains("`master`"));
    assert!(rules.contains("delegated role `deployer`"));
    assert!(!rules.contains("Surgical edits over rewrites"));

    // Explicit activation previews and then writes the marker block + switches activation to active.
    let act_preview = result(&run_cli(
        &wt_dir,
        &[
            "memory",
            "activate",
            "--project",
            wt_dir.to_str().unwrap(),
            "--preview",
            "--json",
        ],
    ));
    let activated = result(&run_cli(
        &wt_dir,
        &[
            "memory",
            "activate",
            "--project",
            wt_dir.to_str().unwrap(),
            "--accept-plan",
            act_preview["planDigest"].as_str().unwrap(),
            "--json",
        ],
    ));
    assert_eq!(activated["activation"], "active");
    let updated_kit: Value =
        serde_json::from_slice(&fs::read(wt_dir.join(".voktty/kit.json")).unwrap()).unwrap();
    assert_eq!(updated_kit["activation"], "active");
    let updated_agents = fs::read_to_string(wt_dir.join("AGENTS.md")).unwrap();
    assert!(updated_agents.starts_with(original_agents));
    assert!(updated_agents.contains("<!-- voktty-workspace-kit:start -->"));
    assert!(wt_dir.join("CLAUDE.md").exists());
}

#[test]
fn schema_upgrade_keeps_integrity_records_for_bases_it_does_not_publish() {
    let f = Fixture::new();
    result(&f.init(&["--yes"]));
    let kit = f.project.join(".voktty");
    let lock = kit.join("kit.lock.json");
    let mut previous =
        voktty_workspace_kit::parse_kit_lock(&fs::read_to_string(&lock).unwrap()).unwrap();
    let readme = previous
        .bases
        .iter_mut()
        .find(|base| base.path == ".voktty/README.md")
        .unwrap();
    let original = "Previously installed guide\n";
    fs::write(kit.join("README.md"), original).unwrap();
    readme.version = "1.4.0".into();
    readme.sha256 = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(original));
    let expected = readme.clone();
    fs::write(&lock, serde_json::to_vec(&previous).unwrap()).unwrap();

    let preview = result(&f.init(&["--upgrade-schema", "--preview"]));
    let accept = [
        "--upgrade-schema",
        "--accept-plan",
        preview["planDigest"].as_str().unwrap(),
    ];
    result(&f.init(&accept));
    let upgraded =
        voktty_workspace_kit::parse_kit_lock(&fs::read_to_string(&lock).unwrap()).unwrap();
    assert!(upgraded.bases.contains(&expected));
    assert_eq!(fs::read_to_string(kit.join("README.md")).unwrap(), original);
    let again = result(&f.init(&["--upgrade-schema", "--preview"]));
    assert!(again["entries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["action"] == "skip"));
}

#[test]
fn schema_1_kit_remains_checkable_and_upgrades_to_schema_2_updating_kit_lock() {
    let f = Fixture::new();
    let files = render_template(
        json!({"project_name":"Legacy 1.3","created_at":"2026-10-28"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    for file in &files {
        let path = f.project.join(&file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &file.text).unwrap();
    }
    // Overwrite kit.json with a strict schema 1 (1.3.0) configuration.
    let mut legacy_kit: Value = serde_json::from_str(
        &files
            .iter()
            .find(|file| file.path == ".voktty/kit.json")
            .unwrap()
            .text,
    )
    .unwrap();
    legacy_kit["schema"] = json!(1);
    legacy_kit["kitVersion"] = json!("1.3.0");
    legacy_kit["values"]["kit_version"] = json!("1.3.0");
    if let Some(obj) = legacy_kit.as_object_mut() {
        obj.remove("policies");
        obj.remove("plans");
        obj.remove("rules");
        obj.remove("activation");
    }
    fs::write(
        f.project.join(".voktty/kit.json"),
        serde_json::to_string_pretty(&legacy_kit).unwrap(),
    )
    .unwrap();

    // Commit schema 1 kit so memory check can baseline against HEAD cleanly.
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&f.project)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", args);
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["add", "-A"]);
    git(&["commit", "--no-gpg-sign", "-q", "-m", "baseline"]);

    let status_out = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .current_dir(&f.project)
        .env("XDG_DATA_HOME", &f.data)
        .args(["memory", "status", "--project"])
        .arg(&f.project)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(result(&status_out)["scope"]["state"], "ready");

    let check_out = Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .current_dir(&f.project)
        .env("XDG_DATA_HOME", &f.data)
        .args(["memory", "check", "--project"])
        .arg(&f.project)
        .arg("--json")
        .output()
        .unwrap();
    assert!(check_out.status.success());

    let upgrade_preview = result(&f.init(&["--upgrade-schema", "--preview"]));
    let upgraded = result(&f.init(&[
        "--upgrade-schema",
        "--accept-plan",
        upgrade_preview["planDigest"].as_str().unwrap(),
    ]));
    let updated_paths = upgraded["updated"].as_array().unwrap();
    assert!(updated_paths.contains(&json!(".voktty/kit.json")));
    assert!(updated_paths.contains(&json!(".voktty/kit.lock.json")));

    let upgraded_kit: Value =
        serde_json::from_slice(&fs::read(f.project.join(".voktty/kit.json")).unwrap()).unwrap();
    assert_eq!(upgraded_kit["schema"], 2);
    assert_eq!(upgraded_kit["policies"]["push"], "owner");
    assert_eq!(upgraded_kit["policies"]["production"], "owner");
    assert_eq!(upgraded_kit["plans"]["dir"], "plans");
    assert_eq!(upgraded_kit["rules"]["mode"], "full");
    assert_eq!(upgraded_kit["activation"], "active");

    let upgraded_lock: Value =
        serde_json::from_slice(&fs::read(f.project.join(".voktty/kit.lock.json")).unwrap())
            .unwrap();
    let expected_version = upgraded_kit["kitVersion"].as_str().unwrap();
    assert!(upgraded_lock["bases"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["path"] == ".voktty/RULES.md" && b["version"] == expected_version));
}
