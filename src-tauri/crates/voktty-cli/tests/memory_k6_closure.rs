#![cfg(target_os = "linux")]

use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use voktty_memory_local::{
    acquire_slotted_reservation, CoordinationError, DetailedReservationConflict,
};
use voktty_workspace_kit::{
    parse_kit_config, render_project_owned_rules, render_template, ResourcePolicy, WorkReservation,
};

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

fn run_cli(root: &Path, data_dir: &Path, path_env: &Path, args: &[&str]) -> Output {
    let base_path = std::env::var("PATH").unwrap_or_default();
    let full_path = format!("{}:{base_path}", path_env.display());
    Command::new(env!("CARGO_BIN_EXE_voktty-cli"))
        .current_dir(root)
        .env("XDG_DATA_HOME", data_dir)
        .env("PATH", full_path)
        .env("VOKTTY_CONTROL_ADDR", "invalid-fixture")
        .env_remove("VOKTTY_CONTROL_TOKEN")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn migration_rejects_symlinked_external_plans_parent() {
    let fixture = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir(root.join("PROMPTS")).unwrap();
    fs::create_dir(outside.path().join("plans")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("docs")).unwrap();

    let output = run_cli(
        root,
        root,
        root,
        &[
            "--json",
            "memory",
            "migrate",
            "--from",
            "PROMPTS",
            "--plans-dir",
            "docs/plans",
            "--preview",
        ],
    );
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(report["error"]["code"], "memory_unsupported");
}

#[test]
fn k6_fixture_preserves_migrated_context_and_reports_startup_bytes() {
    let owned = tempfile::tempdir().unwrap();
    fs::set_permissions(owned.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let root = fs::canonicalize(owned.path()).unwrap().join("webserver");
    let data_dir = owned.path().join("data");
    let bin_dir = owned.path().join("bin");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();

    // Fake verified codex binary capturing the blind agent startup context packet.
    let codex_script = concat!(
        "#!/usr/bin/python3\n",
        "import os, sys, json\n",
        "if sys.argv[1:] == ['--version']:\n",
        "    print('codex-cli 0.165.0', flush=True)\n",
        "    sys.exit(0)\n",
        "print(json.dumps({'args': sys.argv[1:], 'cwd': os.getcwd(), 'stdin': sys.stdin.read()}))\n",
    );
    let codex_bin = bin_dir.join("codex");
    fs::write(&codex_bin, codex_script).unwrap();
    fs::set_permissions(&codex_bin, fs::Permissions::from_mode(0o700)).unwrap();

    // Populate ForgeNEX webserver-equivalent layout on branch `master`.
    git(&root, &["init", "-b", "master"]);
    git(&root, &["config", "user.email", "orchestrator@example.com"]);
    git(&root, &["config", "user.name", "ForgeNEX Orchestrator"]);

    // Legacy AGENTS.md (~47 KB equivalent rule handbook).
    let mut legacy_agents = String::from(
        "# ForgeNEX AGENTS\n\n\
        Do not push to remote without owner release sign-off.\n\
        Production deployments require explicit checks.\n\
        Never commit secrets, tokens or .env files.\n\
        Always run CRM browser tests under scripts/cerrojo-navegador.sh using exclusive browser slots.\n",
    );
    while legacy_agents.len() < 47_400 {
        legacy_agents.push_str(
            "\n- Operational detail: keep module boundaries and deployment playbooks verified before rollout.\n",
        );
    }
    fs::write(root.join("AGENTS.md"), &legacy_agents).unwrap();

    fs::create_dir_all(root.join("docs/planes")).unwrap();
    fs::create_dir_all(root.join("PROMPTS/planes")).unwrap();
    fs::create_dir_all(root.join("PROMPTS/continuidad/relevos")).unwrap();
    fs::create_dir_all(root.join("PROMPTS/sesiones/roles")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join(".claude/skills")).unwrap();

    fs::write(
        root.join("package.json"),
        r#"{"name":"webserver","scripts":{"test":"pnpm vitest run","lint":"biome lint ."}}"#,
    )
    .unwrap();

    // Legacy iniciar.txt (~8.5 KB startup guide).
    let mut legacy_init = String::from(
        "# Mando de inicio - ForgeNEX\n\
        Lee PROMPTS/CONTEXTO_ACTUAL.md y PROMPTS/planes/SEGUIMIENTO.md al iniciar.\n",
    );
    while legacy_init.len() < 8_500 {
        legacy_init.push_str(
            "\n- Procedimiento de arranque legado: comprobar estado en servidor y bitacora antes de trabajar.\n",
        );
    }
    fs::write(root.join("PROMPTS/iniciar.txt"), &legacy_init).unwrap();

    // Legacy CONTEXTO_ACTUAL.md carrying production deployments & CRM browser rule.
    fs::write(
        root.join("PROMPTS/CONTEXTO_ACTUAL.md"),
        "# Contexto actual\n\n\
        ## En produccion hoy\n\
        - CRM 1.106.2 (#355), Web 0.1.0-232, Fichaje 0.1.0-60, PantallasCloud ad4ca0a.\n\n\
        ## Decisiones\n\
        - Keep browser suite locked under scripts/cerrojo-navegador.sh with 2 slots and 4 GB min free RAM (browser:2).\n\
        - CRM test battery: run scripts/cerrojo-navegador.sh --suite crm after acquiring browser resource slot.\n",
    )
    .unwrap();

    // Legacy SEGUIMIENTO.md with ordered queue IDs and owner pending items.
    fs::write(
        root.join("PROMPTS/planes/SEGUIMIENTO.md"),
        "# Seguimiento de planes\n\n\
        ## Up next\n\
        - [T-95] Tienda publica verificada en produccion\n\
        - [T-96] Velocidad en CRM, panel y web\n\
        - [T-118] Facturacion con proveedores externos\n\
        - [T-119] Lo publico con Forja y relieve\n\n\
        ## Pendiente dueno\n\
        - [Q-39] Prueba de idioma en Facturacion y CRM\n\
        - [Q-40] Pasar a papel clave raiz de Tienda\n\
        - [Q-16] Publicar en npm @forgenex/cli 0.7.0\n\
        - [Q-43] Piloto Holded y alta OAuth Contasimple\n",
    )
    .unwrap();
    let legacy_tracking = root.join("PROMPTS/planes/SEGUIMIENTO.md");
    let legacy_text = fs::read_to_string(&legacy_tracking).unwrap();
    let overflow = (200..220)
        .map(|id| format!("- [T-{id}] Follow-up task\n"))
        .collect::<String>();
    fs::write(
        legacy_tracking,
        legacy_text
            .replace("- [T-118]", "- [T-18] SDK task\n- [T-118]")
            .replace(
                "## Pendiente dueno",
                &format!("{overflow}\n## Pendiente dueno"),
            ),
    )
    .unwrap();
    let mut legacy_index = String::from("# Indice de planes\n\n");
    // 335 external plans matching webserver scale under docs/planes/.
    for i in 0..335 {
        let state = if i < 325 { "closed" } else { "open" };
        fs::write(
            root.join(format!("docs/planes/2026-11-plan-{i:03}.md")),
            format!(
                "# Plan {i}\nState: {state}\n{}",
                if i == 325 {
                    "\n- [T-18] SDK plan definition\n"
                } else {
                    ""
                }
            ),
        )
        .unwrap();
        legacy_index.push_str(&format!(
            "- [Plan {i}](../../docs/planes/2026-11-plan-{i:03}.md) - {state}\n"
        ));
    }
    fs::write(root.join("PROMPTS/planes/INDICE.md"), &legacy_index).unwrap();
    fs::write(
        root.join("PROMPTS/continuidad/relevos/2026-12-01-orquestador.md"),
        "# Relevo orquestador\nHandoff completed.\n",
    )
    .unwrap();
    fs::write(
        root.join("PROMPTS/sesiones/agentes.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "agentes": [
                { "nombre": "orquestador", "rol": "roles/orquestador.md", "modelo": "claude-opus-5-5", "esfuerzo": "high", "inicio": "siempre", "dueño_de": ["PROMPTS/"] },
                { "nombre": "panel-crm", "rol": "roles/panel-crm.md", "modelo": "claude-sonnet-5-5", "inicio": "bajo demanda", "dueño_de": ["servicios/crm/"], "copias": 2 }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("PROMPTS/sesiones/roles/orquestador.md"),
        "# Orquestador\nUsa relevo-orquestador.sh para pasar el relevo.\n",
    )
    .unwrap();
    fs::write(
        root.join("scripts/cerrojo-navegador.sh"),
        "#!/bin/sh\necho 'CRM browser lock runner'\n",
    )
    .unwrap();
    fs::write(
        root.join(".claude/skills/deploy.md"),
        "Lee PROMPTS/iniciar.txt y PROMPTS/planes/SEGUIMIENTO.md antes de desplegar.\n",
    )
    .unwrap();

    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "Legacy webserver snapshot"]);

    // 1. Initialize schema 2 kit (v1.5.0) in project-owned + pending mode with external plans dir.
    let init_preview = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "init",
            "--project",
            ".",
            "--push-policy",
            "after-release",
            "--production-policy",
            "delegated:orchestrator",
            "--rules-mode",
            "project-owned",
            "--plans-dir",
            "docs/planes",
            "--activation",
            "pending",
            "--overlaps",
            "--preview",
        ],
    );
    assert!(
        init_preview.status.success(),
        "init preview failed: {}",
        String::from_utf8_lossy(&init_preview.stderr)
    );
    let init_json: Value = serde_json::from_slice(&init_preview.stdout).unwrap();
    let kit_entry = init_json["result"]["deployment"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == ".voktty/kit.json")
        .unwrap();
    let preview_kit: Value = serde_json::from_str(kit_entry["proposed"].as_str().unwrap()).unwrap();
    assert_eq!(preview_kit["values"]["primary_branch"], "master");
    let init_digest = init_json["result"]["planDigest"].as_str().unwrap();

    let init_apply = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "init",
            "--project",
            ".",
            "--push-policy",
            "after-release",
            "--production-policy",
            "delegated:orchestrator",
            "--rules-mode",
            "project-owned",
            "--plans-dir",
            "docs/planes",
            "--activation",
            "pending",
            "--accept-plan",
            init_digest,
        ],
    );
    assert!(
        init_apply.status.success(),
        "init accept failed: {}",
        String::from_utf8_lossy(&init_apply.stderr)
    );

    // Configure multi-slot `browser` resource policy in kit.json (K3/K5).
    let kit_path = root.join(".voktty/kit.json");
    let mut kit_doc: Value = serde_json::from_str(&fs::read_to_string(&kit_path).unwrap()).unwrap();
    assert_eq!(kit_doc["kitVersion"], "1.5.0");
    assert_eq!(kit_doc["schema"], 2);
    assert_eq!(kit_doc["activation"], "pending");
    kit_doc["policies"]["resources"] = serde_json::json!([
        { "name": "browser", "slots": 2, "minFreeMemGb": 4 }
    ]);
    let updated_kit = serde_json::to_string_pretty(&kit_doc).unwrap();
    parse_kit_config(&updated_kit).unwrap();
    fs::write(&kit_path, &updated_kit).unwrap();

    let before_startup_bytes = legacy_agents.len()
        + legacy_init.len()
        + fs::metadata(root.join("PROMPTS/CONTEXTO_ACTUAL.md"))
            .unwrap()
            .len() as usize
        + fs::metadata(root.join("PROMPTS/planes/SEGUIMIENTO.md"))
            .unwrap()
            .len() as usize;

    // 2. Migrate the fixture's legacy memory.
    let migrate_preview = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "migrate",
            "--project",
            ".",
            "--from",
            "PROMPTS",
            "--plans-dir",
            "docs/planes",
            "--preview",
        ],
    );
    assert!(
        migrate_preview.status.success(),
        "migrate preview failed: {}",
        String::from_utf8_lossy(&migrate_preview.stderr)
    );
    let mig_json: Value = serde_json::from_slice(&migrate_preview.stdout).unwrap();
    assert_eq!(mig_json["result"]["stats"]["unclassifiedFiles"], 0);
    let total_source = mig_json["result"]["stats"]["totalSourceFiles"]
        .as_u64()
        .unwrap();
    assert_eq!(
        mig_json["result"]["stats"]["classifiedFiles"]
            .as_u64()
            .unwrap(),
        total_source
    );
    assert!(total_source >= 5);
    let mig_digest = mig_json["result"]["planDigest"].as_str().unwrap();

    let migrate_apply = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "migrate",
            "--project",
            ".",
            "--from",
            "PROMPTS",
            "--plans-dir",
            "docs/planes",
            "--accept-plan",
            mig_digest,
        ],
    );
    assert!(
        migrate_apply.status.success(),
        "migrate apply failed: {}",
        String::from_utf8_lossy(&migrate_apply.stderr)
    );

    // 3. Activate kit (switches kit.json from pending -> active and links AGENTS.md / CLAUDE.md).
    let act_preview = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "activate",
            "--project",
            ".",
            "--preview",
        ],
    );
    assert!(act_preview.status.success());
    let act_json: Value = serde_json::from_slice(&act_preview.stdout).unwrap();
    let act_digest = act_json["result"]["planDigest"].as_str().unwrap();

    let act_apply = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &[
            "--json",
            "memory",
            "activate",
            "--project",
            ".",
            "--accept-plan",
            act_digest,
        ],
    );
    assert!(
        act_apply.status.success(),
        "activate apply failed: {}",
        String::from_utf8_lossy(&act_apply.stderr)
    );

    git(&root, &["add", "."]);
    git(
        &root,
        &[
            "commit",
            "-m",
            "Migrate ForgeNEX webserver memory to kit 1.5.0",
        ],
    );

    // 4. The migrated Git baseline is readable with 335 external plans.
    let check_out = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &["--json", "memory", "check", "--project", "."],
    );
    assert!(
        check_out.status.success(),
        "memory check failed: {}\n{}",
        String::from_utf8_lossy(&check_out.stdout),
        String::from_utf8_lossy(&check_out.stderr)
    );
    let check_json: Value = serde_json::from_slice(&check_out.stdout).unwrap();
    assert_eq!(check_json["result"]["passed"], true);

    // `memory measure` shows zero budget overruns (`exceeded == false`).
    let measure_out = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &["--json", "memory", "measure", "--project", "."],
    );
    let measure_json: Value = serde_json::from_slice(&measure_out.stdout).unwrap();
    assert_eq!(measure_json["ok"], true);
    assert_eq!(measure_json["result"]["exceeded"], false);

    // 5. Compare the size of the documents in the two startup paths.
    let full_files = render_template(&serde_json::Map::from_iter([
        (
            "project_name".to_owned(),
            Value::String("webserver".to_owned()),
        ),
        ("language".to_owned(), Value::String("es".to_owned())),
        (
            "created_at".to_owned(),
            Value::String("2026-12-03".to_owned()),
        ),
    ]))
    .unwrap();
    let full_rules_bytes = full_files
        .iter()
        .find(|f| f.path == ".voktty/RULES.md")
        .unwrap()
        .text
        .len();

    let project_owned_rules = render_project_owned_rules(
        "webserver",
        "master",
        "after-release push rule",
        "delegated to orchestrator",
        &[ResourcePolicy {
            name: "browser".to_owned(),
            slots: 2,
            min_free_mem_gb: Some(4.0),
        }],
    );
    let actual_rules_bytes = fs::read_to_string(root.join(".voktty/RULES.md"))
        .unwrap()
        .len();
    let actual_init_bytes = fs::read_to_string(root.join(".voktty/INIT.md"))
        .unwrap()
        .len();
    let actual_context_bytes = fs::read_to_string(root.join(".voktty/CONTEXT.md"))
        .unwrap()
        .len();
    let actual_tracking_bytes = fs::read_to_string(root.join(".voktty/plans/TRACKING.md"))
        .unwrap()
        .len();

    assert!(
        project_owned_rules.len() < full_rules_bytes,
        "project-owned RULES.md ({}) must be smaller than full RULES.md ({})",
        project_owned_rules.len(),
        full_rules_bytes
    );
    assert!(
        actual_rules_bytes < full_rules_bytes,
        "installed project-owned RULES.md ({actual_rules_bytes}) must stay smaller than full ({full_rules_bytes})"
    );
    let after_startup_bytes = fs::metadata(root.join("AGENTS.md")).unwrap().len() as usize
        + actual_init_bytes
        + actual_rules_bytes
        + actual_context_bytes
        + actual_tracking_bytes;
    println!(
        "K6_METRICS: before_startup_bytes={before_startup_bytes} after_startup_bytes={after_startup_bytes} full_rules_bytes={full_rules_bytes} project_owned_rules_bytes={actual_rules_bytes} init_bytes={actual_init_bytes}"
    );

    // 6. Blind fresh agent launch (`voktty memory run --session codex`) and multi-slot browser coordination.
    let run_out = run_cli(
        &root,
        &data_dir,
        &bin_dir,
        &["memory", "run", "--session", "codex", "--project", "."],
    );
    assert!(
        run_out.status.success(),
        "memory run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let agent_payload: Value = serde_json::from_slice(&run_out.stdout).unwrap();
    let prompt_packet = agent_payload["args"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap();
    assert!(prompt_packet.contains(".voktty/INIT.md"));

    // Acquire 2 browser slots cleanly; 3rd contender is rejected with explicit slot holders.
    let res1 = WorkReservation {
        agent: "panel-crm".to_owned(),
        owner: "panel-crm-1".to_owned(),
        task: "T-119: CRM browser suite".to_owned(),
        paths: vec!["servicios/crm/".to_owned()],
        resources: vec!["browser".to_owned()],
        updated_at: "2030-01-01T12:00:00Z".to_owned(),
    };
    let s1 = acquire_slotted_reservation(&root, "crm-slot", &res1, Some(8.0)).unwrap();
    assert_eq!(s1.assignments[0].slot, 1);

    let res2 = WorkReservation {
        agent: "web".to_owned(),
        owner: "web-1".to_owned(),
        task: "T-104: public pricing browser check".to_owned(),
        paths: vec!["servicios/web/".to_owned()],
        resources: vec!["browser".to_owned()],
        updated_at: "2030-01-01T12:01:00Z".to_owned(),
    };
    let s2 = acquire_slotted_reservation(&root, "web-slot", &res2, Some(8.0)).unwrap();
    assert_eq!(s2.assignments[0].slot, 2);

    let res3 = WorkReservation {
        agent: "nodo".to_owned(),
        owner: "nodo-1".to_owned(),
        task: "T-93: extra browser run".to_owned(),
        paths: vec!["core/".to_owned()],
        resources: vec!["browser".to_owned()],
        updated_at: "2030-01-01T12:02:00Z".to_owned(),
    };
    let conflict = acquire_slotted_reservation(&root, "nodo-slot", &res3, Some(8.0)).unwrap_err();
    match conflict {
        CoordinationError::DetailedConflict(boxed) => match *boxed {
            DetailedReservationConflict::Resource { holders, .. } => {
                assert_eq!(holders, vec!["panel-crm", "web"]);
            }
            other => panic!("unexpected conflict variant: {other:?}"),
        },
        other => panic!("unexpected coordination error: {other:?}"),
    }

    // 7. Verify all 5 blind-agent knowledge answers directly from migrated kit files alone.
    let context_md = fs::read_to_string(root.join(".voktty/CONTEXT.md")).unwrap();
    let tracking_md = fs::read_to_string(root.join(".voktty/plans/TRACKING.md")).unwrap();
    let orch_md = fs::read_to_string(root.join(".voktty/team/roles/orchestrator.md")).unwrap();

    // (a) Production state preserved in CONTEXT.md.
    assert!(context_md.contains("CRM 1.106.2"));
    assert!(context_md.contains("Web 0.1.0-232"));
    assert!(context_md.contains("Fichaje 0.1.0-60"));

    // (b) Ordered queue with preserved IDs in TRACKING.md.
    let t95 = tracking_md.find("[T-95]").unwrap();
    let t96 = tracking_md.find("[T-96]").unwrap();
    let t118 = tracking_md.find("[T-118]").unwrap();
    let t119 = tracking_md.find("[T-119]").unwrap();
    let t18 = tracking_md.find("`T-18`").unwrap();
    assert!(t95 < t96 && t96 < t18 && t18 < t118 && t118 < t119);
    let (active, backlog) = tracking_md.split_once("## Backlog").unwrap();
    assert_eq!(
        active.lines().filter(|line| line.starts_with("- ")).count(),
        20
    );
    assert!(backlog.contains("[T-219]"));

    // (c) Owner pending queue [Q-n] preserved in TRACKING.md.
    assert!(tracking_md.contains("[Q-39]"));
    assert!(tracking_md.contains("[Q-40]"));
    assert!(tracking_md.contains("[Q-16]"));
    assert!(tracking_md.contains("[Q-43]"));

    // (d) Coordinator handoff documented in team/roles/orchestrator.md.
    assert!(orch_md.contains("Coordinator handoff (self-succession)"));
    assert!(orch_md.contains("continuity/handoffs/"));

    // (e) CRM browser battery + multi-slot resource policy preserved across kit.json and CONTEXT.md.
    assert!(context_md.contains("cerrojo-navegador.sh"));
    assert!(kit_doc["policies"]["resources"][0]["name"] == "browser");
    assert!(kit_doc["policies"]["resources"][0]["slots"] == 2);
}
