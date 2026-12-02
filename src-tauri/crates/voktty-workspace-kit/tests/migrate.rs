use serde_json::{json, Value};
use std::collections::BTreeMap;
use voktty_workspace_kit::{
    check_memory_preservation_with_options, memory_protected_paths, plan_legacy_migration,
    snapshot_memory_preservation_with_options, snapshot_memory_protected, LegacySourceInput,
    MigrationOptions, PathFact, PreservationOptions, ProjectFileInput,
};

#[test]
fn shared_legacy_migration_conformance_and_preservation_checks() {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../templates/workspace-kit/conformance/migrate.json"
    ))
    .unwrap();
    assert_eq!(corpus["schema"], 1);
    for case in corpus["cases"].as_array().unwrap() {
        let options: MigrationOptions = serde_json::from_value(case["options"].clone()).unwrap();
        let inputs: Vec<LegacySourceInput> =
            serde_json::from_value(case["inputs"].clone()).unwrap();
        let project_files: Vec<ProjectFileInput> =
            serde_json::from_value(case["projectFiles"].clone()).unwrap();
        let plan = plan_legacy_migration(&inputs, &project_files, &options).unwrap();
        assert_eq!(plan.stats.unclassified_files, 0);
        for entry in &plan.entries {
            assert!(!entry.destination.is_empty());
            assert!(!entry.reason.is_empty());
            assert_eq!(
                entry.category,
                case["expectedCategories"][&entry.source_path]
                    .as_str()
                    .unwrap()
            );
        }
        assert_eq!(
            plan.stats.total_source_files,
            case["expectedStats"]["totalSourceFiles"].as_u64().unwrap() as usize
        );
        assert_eq!(
            plan.stats.classified_files,
            case["expectedStats"]["classifiedFiles"].as_u64().unwrap() as usize
        );
        assert_eq!(
            plan.stats.assigned_t_ids,
            case["expectedStats"]["assignedTIds"].as_u64().unwrap() as usize
        );
        assert_eq!(
            plan.stats.assigned_d_ids,
            case["expectedStats"]["assignedDIds"].as_u64().unwrap() as usize
        );
        assert_eq!(
            plan.stats.assigned_q_ids,
            case["expectedStats"]["assignedQIds"].as_u64().unwrap() as usize
        );
        assert_eq!(
            plan.stats.legacy_reference_count,
            case["expectedStats"]["legacyReferenceCount"]
                .as_u64()
                .unwrap() as usize
        );
        assert!(!plan.plan_digest.is_empty());
    }
}

#[test]
fn migration_handles_396_files_oversized_logs_and_passes_preservation_check() {
    let mut inputs = vec![
        LegacySourceInput {
            path: "iniciar.txt".into(),
            bytes: 300_000,
            binary: false,
            text: Some(format!(
                "# Iniciar\n\n## Decisiones\n- Keep canary window at 24h.\n\n{}",
                "- historical checkpoint line\n".repeat(12_000)
            )),
        },
        LegacySourceInput {
            path: "planes/SEGUIMIENTO.md".into(),
            bytes: 200,
            binary: false,
            text: Some(
                "# Seguimiento\n\n## Up next\n- Open task A\n- [T-9] Open task B\n\n## Dueño\n- Approve DNS\n"
                    .into(),
            ),
        },
        LegacySourceInput {
            path: "planes/INDICE.md".into(),
            bytes: 60,
            binary: false,
            text: Some("# Indice\n".into()),
        },
    ];
    for i in 0..340 {
        inputs.push(LegacySourceInput {
            path: format!("planes/encargos/2026-11-plan-{i:03}.md"),
            bytes: 40,
            binary: false,
            text: Some(format!("# Plan {i}\nState: open\n\n- Work item {i}\n")),
        });
    }
    for i in 0..53 {
        inputs.push(LegacySourceInput {
            path: format!(
                "continuidad/relevos/2026-10-{:02}-worker-{i:02}.md",
                (i % 28) + 1
            ),
            bytes: 30,
            binary: false,
            text: Some(format!("# Handoff {i}\n```\nunclosed")),
        });
    }
    assert_eq!(inputs.len(), 396);

    let options = MigrationOptions {
        project_name: "LargeProject".into(),
        owner_title: "owner".into(),
        language: "es".into(),
        plans_dir: "PROMPTS/planes".into(),
        archive_after_days: 30,
        today: "2026-12-02".into(),
        from_label: "PROMPTS".into(),
    };
    let plan = plan_legacy_migration(&inputs, &[], &options).unwrap();
    assert_eq!(plan.stats.total_source_files, 396);
    assert_eq!(plan.stats.classified_files, 396);
    assert_eq!(plan.stats.unclassified_files, 0);

    let mut docs: BTreeMap<String, PathFact> = BTreeMap::new();
    for file in &plan.generated_files {
        assert!(file.bytes <= 256 * 1024, "{} exceeds 256 KiB", file.path);
        if let Some(rel) = file.path.strip_prefix(".voktty/") {
            docs.insert(rel.into(), PathFact::File { text: file.text.clone() });
        }
    }
    for item in &inputs {
        if let Some(rest) = item.path.strip_prefix("planes/") {
            if !matches!(rest, "SEGUIMIENTO.md" | "INDICE.md") {
                docs.insert(
                    format!("PROMPTS/planes/{rest}"),
                    PathFact::File {
                        text: item.text.clone().unwrap(),
                    },
                );
            }
        }
    }

    let pres_opts = PreservationOptions {
        plans_dir: "PROMPTS/planes".into(),
    };
    let _snapshot = snapshot_memory_preservation_with_options(&docs, true, &pres_opts).unwrap();

    let mut prot_docs: BTreeMap<String, PathFact> = BTreeMap::new();
    for path in memory_protected_paths() {
        prot_docs.insert(path, PathFact::File { text: String::new() });
    }
    let prot = snapshot_memory_protected(&prot_docs, true).unwrap();
    let report = check_memory_preservation_with_options(
        &docs,
        &docs,
        &prot,
        &prot,
        1_796_200_000_000,
        30,
        &pres_opts,
    )
    .unwrap();
    assert_eq!(report.index.linked_plans.len(), 340);
    assert!(
        report.issues.is_empty(),
        "unexpected issues: {:?}",
        json!(report.issues)
    );
}
