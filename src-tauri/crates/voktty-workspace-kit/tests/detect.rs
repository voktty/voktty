use serde_json::Value;
use voktty_workspace_kit::{
    annotate_tracking_for_existing_agents, detect_project_defaults, resource,
    DetectedProjectDefaults, ProjectFactInputs,
};

#[test]
fn runs_shared_detection_conformance_cases() {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../templates/workspace-kit/conformance/detection.json"
    ))
    .unwrap();
    assert_eq!(corpus["schema"], 1);
    for case in corpus["cases"].as_array().unwrap() {
        let facts: ProjectFactInputs = serde_json::from_value(case["facts"].clone()).unwrap();
        let expected: DetectedProjectDefaults =
            serde_json::from_value(case["expected"].clone()).unwrap();
        let actual = detect_project_defaults(&facts);
        assert_eq!(actual, expected, "{}", case["name"]);
    }
}

#[test]
fn rejects_placeholder_or_multiline_branch_and_annotates_tracking_cleanly() {
    let facts = ProjectFactInputs {
        git_head: Some("ref: refs/heads/main\nextra\n".into()),
        package_json: Some("{\"scripts\":{\"{bad}\":\"ok\"}}".into()),
        ..ProjectFactInputs::default()
    };
    assert_eq!(
        detect_project_defaults(&facts),
        DetectedProjectDefaults::default()
    );

    let tracking = resource("dot-voktty/plans/TRACKING.md").unwrap();
    let updated = annotate_tracking_for_existing_agents(tracking, "AGENTS.md");
    assert!(updated.contains("- [T-1] Fill in `PROJECT.md` and `CONTEXT.md` (`../capture/initial.md`); copy the project summary and verification commands from `AGENTS.md`."));
    assert_eq!(
        annotate_tracking_for_existing_agents(tracking, "{bad}"),
        tracking
    );
}
