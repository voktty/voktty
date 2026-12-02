use serde_json::{json, Value};
use voktty_workspace_kit::{
    activate_kit_config, derive_policy_rules, detect_rule_overlaps, migrate_kit_config_v1_to_v2,
    parse_kit_config, render_template_with_options, ActivationMode, KitRenderOptions, PushPolicy,
    ResourcePolicy, RulesMode,
};

#[test]
fn runs_shared_policy_and_overlap_conformance_cases() {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../templates/workspace-kit/conformance/policies.json"
    ))
    .unwrap();
    assert_eq!(corpus["schema"], 1);
    for case in corpus["derivedRules"].as_array().unwrap() {
        let push: PushPolicy = serde_json::from_value(case["pushPolicy"].clone()).unwrap();
        let (push_rule, production_rule) = derive_policy_rules(
            push,
            case["productionPolicy"].as_str().unwrap(),
            case["ownerTitle"].as_str().unwrap(),
            case["primaryBranch"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(push_rule, case["expectedPushRule"], "{}", case["name"]);
        assert_eq!(
            production_rule, case["expectedProductionRule"],
            "{}",
            case["name"]
        );
    }
    for case in corpus["overlaps"].as_array().unwrap() {
        let actual = detect_rule_overlaps(case["agentsMd"].as_str().unwrap());
        let compact: Vec<_> = actual
            .iter()
            .map(|item| json!({ "ruleId": item.rule_id, "agentsLine": item.agents_line }))
            .collect();
        assert_eq!(json!(compact), case["expected"], "{}", case["name"]);
    }
}

#[test]
fn migrates_schema_1_to_2_and_renders_project_owned_rules() {
    let schema1 = json!({
        "$schema": "./kit.schema.json",
        "kit": "voktty-workspace-kit",
        "kitVersion": "1.3.0",
        "schema": 1,
        "project": "Legacy Fixture",
        "language": "es",
        "createdAt": "2026-10-28",
        "init": "INIT.md",
        "roster": "team/agents.json",
        "values": {
            "project_name": "Legacy Fixture",
            "project_summary": "Summary",
            "owner_title": "Carlos",
            "primary_branch": "master",
            "verify_commands": "pytest",
            "language": "es",
            "created_at": "2026-10-28",
            "kit_version": "1.3.0",
            "default_runtime": "codex",
            "default_model": ""
        },
        "capture": {
            "onSessionEnd": true,
            "beforeCompaction": true,
            "compactionThresholdPercent": 80,
            "every": { "turns": 40, "minutes": 0, "commits": 10 },
            "staleAfterCommits": 20
        },
        "limits": {},
        "archive": { "dir": "archive", "afterDays": 30, "ritual": "weekly" },
        "runtimeDirs": ["state", "mailbox", "locks", "sessions"]
    });
    assert!(parse_kit_config(&schema1.to_string()).is_ok());
    let migrated = migrate_kit_config_v1_to_v2(&schema1.to_string(), Some("1.4.0")).unwrap();
    assert_eq!(migrated["schema"], 2);
    assert_eq!(migrated["kitVersion"], "1.4.0");
    assert_eq!(migrated["policies"]["push"], "owner");
    assert_eq!(migrated["policies"]["production"], "owner");
    assert_eq!(migrated["plans"]["dir"], "plans");
    assert_eq!(migrated["rules"]["mode"], "full");
    assert_eq!(migrated["activation"], "active");

    let inputs = json!({
        "project_name": "Webserver",
        "owner_title": "Carlos",
        "primary_branch": "master",
        "language": "es",
        "created_at": "2026-12-02"
    });
    let options = KitRenderOptions {
        push_policy: PushPolicy::AfterRelease,
        production_policy: "delegated:deployer".into(),
        resources: vec![ResourcePolicy {
            name: "browser".into(),
            slots: 2,
            min_free_mem_gb: Some(2.0),
        }],
        plans_dir: "PROMPTS/planes".into(),
        rules_mode: RulesMode::ProjectOwned,
        activation: ActivationMode::Pending,
    };
    let rendered = render_template_with_options(inputs.as_object().unwrap(), &options).unwrap();
    let kit_text = &rendered
        .iter()
        .find(|f| f.path == ".voktty/kit.json")
        .unwrap()
        .text;
    let kit = parse_kit_config(kit_text).unwrap();
    assert_eq!(kit["policies"]["push"], "after-release");
    assert_eq!(kit["policies"]["production"], "delegated:deployer");
    assert_eq!(kit["plans"]["dir"], "PROMPTS/planes");
    assert_eq!(kit["rules"]["mode"], "project-owned");
    assert_eq!(kit["activation"], "pending");

    let rules = &rendered
        .iter()
        .find(|f| f.path == ".voktty/RULES.md")
        .unwrap()
        .text;
    assert!(rules.contains("../AGENTS.md"));
    assert!(rules.contains("`master`"));
    assert!(rules.contains("delegated role `deployer`"));
    assert!(!rules.contains("Surgical edits over rewrites"));

    let activated = activate_kit_config(kit_text).unwrap();
    assert_eq!(activated["activation"], "active");
}

#[test]
fn permissive_kit_policies_never_weaken_native_memory_use_consent_or_trust() {
    let inputs = json!({
        "project_name": "Policy boundary",
        "owner_title": "Owner",
        "primary_branch": "master",
        "language": "en",
        "created_at": "2026-12-02"
    });
    let options = KitRenderOptions {
        push_policy: PushPolicy::Free,
        production_policy: "delegated:deployer".into(),
        resources: vec![],
        plans_dir: "plans".into(),
        rules_mode: RulesMode::ProjectOwned,
        activation: ActivationMode::Active,
    };
    let rendered = render_template_with_options(inputs.as_object().unwrap(), &options).unwrap();
    let kit_text = &rendered
        .iter()
        .find(|f| f.path == ".voktty/kit.json")
        .unwrap()
        .text;
    let kit = parse_kit_config(kit_text).unwrap();
    assert_eq!(kit["policies"]["push"], "free");
    assert_eq!(kit["policies"]["production"], "delegated:deployer");

    let key = "a".repeat(64);
    let digest = "b".repeat(64);
    let unconsented = json!({
        "schema": 1,
        "projectKey": key,
        "sessionId": "s1",
        "kitState": "ready",
        "instructionDigest": digest,
        "localPolicy": null,
        "trust": { "projectKey": key, "instructionDigest": digest },
        "session": null,
        "capabilities": { "context": true, "capture": true }
    });
    let decision = voktty_workspace_kit::evaluate_memory_use(&unconsented.to_string()).unwrap();
    assert!(!decision.context_allowed);
    assert!(!decision.capture_allowed);
    assert_eq!(decision.reason, "KIT_MEMORY_CONSENT_REQUIRED");
}
