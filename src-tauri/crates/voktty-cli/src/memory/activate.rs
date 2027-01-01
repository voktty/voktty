use super::init::{InitOptions, InitReadAccess};
use super::{
    map_error, terminal_text, usage_error, CliError, MarkerAccess, MemoryCommand, EXIT_REQUEST,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use voktty_memory_local::{
    path_policy, resolve_local_memory_directory, DiscoveryControl, MemoryReadAccess, ReadError,
};
use voktty_workspace_kit::{
    activate_kit_config, detect_rule_overlaps, migrate_kit_config_v1_to_v2, parse_kit_config,
    plan_deployment, prepare_deployment, render_template_with_options, resource, ActivationMode,
    DeploymentAction, FileKind, KitRenderOptions, PathFact, PushPolicy, RootLinks, RulesMode,
};

#[derive(Debug, Default, PartialEq)]
pub(crate) struct ActivateOptions {
    pub(crate) project: Option<PathBuf>,
    pub(crate) agents: bool,
    pub(crate) claude: bool,
    pub(crate) preview: bool,
    pub(crate) yes: bool,
    pub(crate) accept_plan: Option<String>,
}

pub(super) fn parse(args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    if args == [OsString::from("--help")] {
        return Ok(MemoryCommand::Help);
    }
    let mut options = ActivateOptions {
        agents: true,
        claude: true,
        ..ActivateOptions::default()
    };
    let mut seen = BTreeSet::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let name = arg
            .to_str()
            .ok_or_else(|| usage_error("activate options must be UTF-8"))?;
        if !seen.insert(name.to_owned()) {
            return Err(usage_error("duplicate memory activate option"));
        }
        match name {
            "--project" => {
                let path = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| usage_error("--project requires a directory"))?;
                if path.to_str().is_some_and(|s| s.starts_with('-')) {
                    return Err(usage_error(
                        "--project requires a directory; use ./ for names beginning with -",
                    ));
                }
                options.project = Some(path.into());
            }
            "--link-agents" => options.agents = true,
            "--link-claude" => options.claude = true,
            "--no-agents" => options.agents = false,
            "--no-claude" => options.claude = false,
            "--preview" => options.preview = true,
            "--yes" => options.yes = true,
            "--accept-plan" => {
                let digest = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .filter(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                    })
                    .ok_or_else(|| {
                        usage_error(
                            "--accept-plan requires a lowercase SHA-256 digest from --preview",
                        )
                    })?;
                options.accept_plan = Some(digest);
            }
            _ => {
                return Err(usage_error(
                    "unknown memory activate option; use memory --help",
                ))
            }
        }
    }
    if options.preview && (options.yes || options.accept_plan.is_some()) {
        return Err(usage_error(
            "use --preview separately from --yes or --accept-plan",
        ));
    }
    Ok(MemoryCommand::Activate(options))
}

#[derive(Clone)]
struct PlannedChange {
    path: String,
    action: &'static str,
    expected: Option<String>,
    proposed: String,
}

fn sha256_hex(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn resolve_root(project: Option<&Path>) -> Result<PathBuf, CliError> {
    let requested = project.unwrap_or_else(|| Path::new("."));
    let requested = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| map_error(ReadError::Unavailable))?
            .join(requested)
    };
    let control = DiscoveryControl::default();
    resolve_local_memory_directory(&requested, &control.read_control().map_err(map_error)?)
        .map_err(map_error)
}

fn read_bounded_optional(
    root: &Path,
    access: &dyn MemoryReadAccess,
    rel: &str,
) -> Result<Option<String>, CliError> {
    let full = root.join(rel);
    if !access.allows_read(&full) || !full.to_str().is_some_and(path_policy::readable) {
        return Err(map_error(ReadError::Denied));
    }
    let meta = match fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(map_error(ReadError::Io)),
    };
    if !meta.file_type().is_file() || meta.len() > 256 * 1024 {
        return Err(CliError::new(
            "memory_file_conflict",
            format!("{rel} is not a bounded regular file"),
            EXIT_REQUEST,
        ));
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(&full).map_err(|_| map_error(ReadError::Io))?;
    file.take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| map_error(ReadError::Io))?;
    if bytes.len() > 256 * 1024 || bytes.contains(&0) {
        return Err(CliError::new(
            "memory_file_conflict",
            format!("{rel} exceeds size or contains binary data"),
            EXIT_REQUEST,
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        CliError::new(
            "memory_file_conflict",
            format!("{rel} is not valid UTF-8"),
            EXIT_REQUEST,
        )
    })?;
    Ok(Some(text))
}

fn review_digest(operation: &str, root: &Path, changes: &[PlannedChange]) -> String {
    let entries: Vec<_> = changes
        .iter()
        .map(|change| {
            json!({
                "path": change.path,
                "action": change.action,
                "expectedSha256": change.expected.as_deref().map(sha256_hex),
                "proposedSha256": sha256_hex(&change.proposed),
            })
        })
        .collect();
    let payload = json!({
        "schema": 1,
        "operation": operation,
        "root": root,
        "entries": entries,
    });
    sha256_hex(&payload.to_string())
}

fn confirm_prompt(
    title: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<bool, CliError> {
    write!(
        output,
        "\n{title} Apply exactly this reviewed plan? Type yes to continue [no]: "
    )
    .and_then(|_| output.flush())
    .map_err(|_| map_error(ReadError::Io))?;
    let mut answer = String::new();
    input
        .take(1025)
        .read_line(&mut answer)
        .map_err(|_| map_error(ReadError::Io))?;
    if answer.len() > 1024 {
        return Err(usage_error("confirmation answer exceeds 1024 bytes"));
    }
    Ok(answer.trim() == "yes")
}

fn apply_changes(
    root: &Path,
    access: &dyn MemoryReadAccess,
    changes: &[PlannedChange],
) -> Result<(Vec<String>, Vec<String>), CliError> {
    let mut updated = Vec::new();
    let mut skipped = Vec::new();
    for change in changes {
        if change.action == "skip" {
            skipped.push(change.path.clone());
            continue;
        }
        let target = root.join(&change.path);
        if !target.starts_with(root) || !target.to_str().is_some_and(path_policy::writable) {
            return Err(map_error(ReadError::Denied));
        }
        let current = read_bounded_optional(root, access, &change.path)?;
        if current.as_deref() != change.expected.as_deref() {
            return Err(CliError::new(
                "memory_changed",
                format!(
                    "{} changed after --preview; run --preview again",
                    change.path
                ),
                EXIT_REQUEST,
            ));
        }
        let parent = target.parent().ok_or_else(|| map_error(ReadError::Io))?;
        let stage = parent.join(format!(".voktty-stage-{}", uuid::Uuid::new_v4()));
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&stage)
                .map_err(|_| map_error(ReadError::Io))?;
            file.write_all(change.proposed.as_bytes())
                .map_err(|_| map_error(ReadError::Io))?;
            file.sync_all().map_err(|_| map_error(ReadError::Io))?;
        }
        fs::rename(&stage, &target).map_err(|_| {
            let _ = fs::remove_file(&stage);
            map_error(ReadError::Io)
        })?;
        updated.push(change.path.clone());
    }
    Ok((updated, skipped))
}

fn build_activation_plan(
    root: &Path,
    access: &dyn MemoryReadAccess,
    options: &ActivateOptions,
) -> Result<(Vec<PlannedChange>, Value), CliError> {
    let kit_text = read_bounded_optional(root, access, ".voktty/kit.json")?.ok_or_else(|| {
        CliError::new(
            "memory_missing_kit",
            "no .voktty/kit.json found to activate; run memory init first",
            EXIT_REQUEST,
        )
    })?;
    let activated_kit = activate_kit_config(&kit_text).map_err(|_| {
        CliError::new(
            "memory_invalid_kit",
            ".voktty/kit.json failed validation",
            EXIT_REQUEST,
        )
    })?;
    let kit_proposed = serde_json::to_string_pretty(&activated_kit)
        .map_err(|_| map_error(ReadError::InvalidInput))?;
    let kit_action = if kit_text == kit_proposed {
        "skip"
    } else {
        "migrate"
    };

    let values = activated_kit
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut m = Map::new();
            m.insert("project_name".into(), activated_kit["project"].clone());
            m.insert("language".into(), activated_kit["language"].clone());
            m.insert("created_at".into(), activated_kit["createdAt"].clone());
            m
        });
    let mut render_inputs = values;
    render_inputs.remove("kit_version");
    let rendered = render_template_with_options(&render_inputs, &KitRenderOptions::default())
        .map_err(|e| map_error(ReadError::Contract(e)))?;

    let links = RootLinks {
        agents: options.agents,
        claude: options.claude,
    };
    let mut facts = BTreeMap::new();
    for file in &rendered {
        if file.kind == FileKind::Link {
            let fact = match read_bounded_optional(root, access, &file.path)? {
                Some(text) => PathFact::File { text },
                None => PathFact::Absent,
            };
            facts.insert(file.path.clone(), fact);
        } else {
            facts.insert(file.path.clone(), PathFact::Absent);
        }
    }
    let link_files: Vec<_> = rendered
        .into_iter()
        .filter(|file| file.kind == FileKind::Link)
        .collect();
    let plan = plan_deployment(&link_files, &facts, links)
        .map_err(|e| map_error(ReadError::Contract(e)))?;
    if !plan.can_publish {
        return Err(CliError::new(
            "memory_file_conflict",
            "existing root links cannot be merged cleanly cleanly; inspect AGENTS.md / CLAUDE.md",
            EXIT_REQUEST,
        ));
    }

    let mut changes = vec![PlannedChange {
        path: ".voktty/kit.json".into(),
        action: kit_action,
        expected: Some(kit_text),
        proposed: kit_proposed,
    }];
    for entry in plan.entries {
        changes.push(PlannedChange {
            path: entry.path,
            action: match entry.action {
                DeploymentAction::Create => "create",
                DeploymentAction::Migrate => "migrate",
                DeploymentAction::Skip => "skip",
                DeploymentAction::Conflict => "conflict",
            },
            expected: entry.expected,
            proposed: entry.proposed,
        });
    }
    let overlaps = read_bounded_optional(root, access, "AGENTS.md")?
        .map(|text| detect_rule_overlaps(&text))
        .unwrap_or_default();
    let digest = review_digest("activate-kit", root, &changes);
    let summary = json!({
        "schema": 1,
        "operation": "activate",
        "root": root,
        "planDigest": digest,
        "activation": "active",
        "entries": changes.iter().map(|c| json!({
            "path": c.path,
            "action": c.action,
            "expected": c.expected,
            "proposed": c.proposed,
        })).collect::<Vec<_>>(),
        "ruleOverlaps": overlaps,
    });
    Ok((changes, summary))
}

pub(super) fn run(options: ActivateOptions, as_json: bool) -> Result<ExitCode, CliError> {
    let interactive = !as_json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let root = resolve_root(options.project.as_deref())?;
    let access = InitReadAccess {
        marker: MarkerAccess { root: root.clone() },
    };
    let (changes, review) = build_activation_plan(&root, &access, &options)?;
    if options.preview {
        print_plan_review("Project memory activation", &review, as_json);
        return Ok(ExitCode::SUCCESS);
    }
    let expected_digest = review["planDigest"].as_str().unwrap_or_default();
    if options
        .accept_plan
        .as_deref()
        .is_some_and(|digest| digest != expected_digest)
    {
        return Err(CliError::new(
            "memory_changed",
            "the activation preview digest no longer matches; run --preview again",
            EXIT_REQUEST,
        ));
    }
    let has_mutations = changes.iter().any(|change| change.action != "skip");
    if has_mutations && options.accept_plan.is_none() {
        if !interactive || options.yes {
            return Err(CliError::new(
                "memory_review_required",
                "activation requires --preview followed by --accept-plan <digest>; project files were not changed",
                EXIT_REQUEST,
            ));
        }
        print_plan_review("Project memory activation", &review, false);
        if !confirm_prompt(
            "Activate project memory",
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )? {
            println!("Activation cancelled; project files were not changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let (updated, skipped) = apply_changes(&root, &access, &changes)?;
    let result = json!({
        "schema": 1,
        "root": root,
        "planDigest": expected_digest,
        "activation": "active",
        "updated": updated,
        "skipped": skipped,
    });
    if as_json {
        println!("{}", json!({"ok":true,"result":result}));
    } else {
        println!("Project memory activated at {}.", root.display());
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn run_upgrade_schema(
    root: &Path,
    options: &InitOptions,
    interactive: bool,
    as_json: bool,
) -> Result<ExitCode, CliError> {
    let access = InitReadAccess {
        marker: MarkerAccess {
            root: root.to_path_buf(),
        },
    };
    let kit_text = read_bounded_optional(root, &access, ".voktty/kit.json")?.ok_or_else(|| {
        CliError::new(
            "memory_missing_kit",
            "no existing .voktty/kit.json found to upgrade",
            EXIT_REQUEST,
        )
    })?;
    let manifest: Value =
        serde_json::from_str(resource("manifest.json").expect("embedded manifest"))
            .expect("validated manifest");
    let target_version = manifest["version"].as_str().expect("manifest version");
    let mut upgraded = migrate_kit_config_v1_to_v2(&kit_text, Some(target_version))
        .map_err(|e| map_error(ReadError::Contract(e)))?;

    let mut render_opts = options.render.clone();
    if !options.push_set {
        if let Some(push) = upgraded["policies"]["push"].as_str() {
            render_opts.push_policy = match push {
                "after-release" => PushPolicy::AfterRelease,
                "free" => PushPolicy::Free,
                _ => PushPolicy::Owner,
            };
        }
    }
    if !options.production_set {
        if let Some(prod) = upgraded["policies"]["production"].as_str() {
            render_opts.production_policy = prod.to_owned();
        }
    }
    if !options.plans_dir_set {
        if let Some(dir) = upgraded["plans"]["dir"].as_str() {
            render_opts.plans_dir = dir.to_owned();
        }
    }
    if !options.rules_mode_set {
        if let Some(mode) = upgraded["rules"]["mode"].as_str() {
            render_opts.rules_mode = match mode {
                "project-owned" => RulesMode::ProjectOwned,
                _ => RulesMode::Full,
            };
        }
    }
    if !options.activation_set {
        if let Some(act) = upgraded["activation"].as_str() {
            render_opts.activation = match act {
                "pending" => ActivationMode::Pending,
                _ => ActivationMode::Active,
            };
        }
    }

    let mut render_inputs = upgraded
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    render_inputs.remove("kit_version");
    for (key, value) in &options.values {
        if key != "kit_version" {
            render_inputs.insert(key.clone(), value.clone());
        }
    }
    if !render_inputs.contains_key("project_name") {
        render_inputs.insert("project_name".into(), upgraded["project"].clone());
    }
    if !render_inputs.contains_key("language") {
        render_inputs.insert("language".into(), upgraded["language"].clone());
    }
    if !render_inputs.contains_key("created_at") {
        render_inputs.insert("created_at".into(), upgraded["createdAt"].clone());
    }
    let rendered = render_template_with_options(&render_inputs, &render_opts)
        .map_err(|e| map_error(ReadError::Contract(e)))?;

    upgraded["policies"]["push"] = json!(render_opts.push_policy.as_str());
    upgraded["policies"]["production"] = json!(render_opts.production_policy);
    upgraded["plans"]["dir"] = json!(render_opts.plans_dir);
    upgraded["rules"]["mode"] = json!(render_opts.rules_mode.as_str());
    upgraded["activation"] = json!(render_opts.activation.as_str());
    let upgraded_text =
        serde_json::to_string_pretty(&upgraded).map_err(|_| map_error(ReadError::InvalidInput))?;
    parse_kit_config(&upgraded_text).map_err(|e| map_error(ReadError::Contract(e)))?;

    let schema_file = rendered
        .iter()
        .find(|file| file.path == ".voktty/kit.schema.json")
        .ok_or_else(|| map_error(ReadError::InvalidInput))?;
    let rules_file = rendered
        .iter()
        .find(|file| file.path == ".voktty/RULES.md")
        .ok_or_else(|| map_error(ReadError::InvalidInput))?;

    let mut all_facts = BTreeMap::new();
    for file in &rendered {
        all_facts.insert(file.path.clone(), PathFact::Absent);
    }
    all_facts.insert(".voktty/kit.lock.json".into(), PathFact::Absent);
    let prepared = prepare_deployment(target_version, &rendered, &all_facts, RootLinks::default())
        .map_err(|e| map_error(ReadError::Contract(e)))?;
    let existing_schema = read_bounded_optional(root, &access, ".voktty/kit.schema.json")?;
    let existing_rules = read_bounded_optional(root, &access, ".voktty/RULES.md")?;
    let existing_lock = read_bounded_optional(root, &access, ".voktty/kit.lock.json")?;
    let mut lock = prepared
        .lock
        .ok_or_else(|| map_error(ReadError::InvalidInput))?;
    if let Some(text) = &existing_lock {
        let previous = voktty_workspace_kit::parse_kit_lock(text)
            .map_err(|e| map_error(ReadError::Contract(e)))?;
        // A schema upgrade only publishes these two bases. Keep the installed
        // versions and hashes for guides and roles that stay on disk.
        let published = |path: &str| path == schema_file.path || path == rules_file.path;
        lock.bases.retain(|base| published(&base.path));
        lock.bases.extend(
            previous
                .bases
                .into_iter()
                .filter(|base| !published(&base.path)),
        );
        lock.bases.sort_by(|a, b| a.path.cmp(&b.path));
    }
    let mut lock_json =
        serde_json::to_string_pretty(&lock).map_err(|_| map_error(ReadError::InvalidInput))?;
    lock_json.push('\n');
    voktty_workspace_kit::parse_kit_lock(&lock_json)
        .map_err(|e| map_error(ReadError::Contract(e)))?;

    let entry = |path: &str, expected: Option<String>, proposed: String| {
        let action = if expected.is_none() {
            "create"
        } else if expected.as_deref() == Some(proposed.as_str()) {
            "skip"
        } else {
            "migrate"
        };
        PlannedChange {
            path: path.into(),
            action,
            expected,
            proposed,
        }
    };
    let changes = vec![
        entry(
            ".voktty/kit.schema.json",
            existing_schema,
            schema_file.text.clone(),
        ),
        entry(".voktty/RULES.md", existing_rules, rules_file.text.clone()),
        entry(".voktty/kit.json", Some(kit_text), upgraded_text),
        entry(".voktty/kit.lock.json", existing_lock, lock_json),
    ];
    let overlaps = read_bounded_optional(root, &access, "AGENTS.md")?
        .map(|text| detect_rule_overlaps(&text))
        .unwrap_or_default();
    let digest = review_digest("upgrade-schema", root, &changes);
    let review = json!({
        "schema": 1,
        "operation": "upgrade-schema",
        "root": root,
        "planDigest": digest,
        "targetVersion": target_version,
        "entries": changes.iter().map(|c| json!({
            "path": c.path,
            "action": c.action,
            "expected": c.expected,
            "proposed": c.proposed,
        })).collect::<Vec<_>>(),
        "ruleOverlaps": overlaps,
    });
    if options.preview {
        print_plan_review("Project memory schema upgrade", &review, as_json);
        return Ok(ExitCode::SUCCESS);
    }
    if options
        .accept_plan
        .as_deref()
        .is_some_and(|accepted| accepted != digest)
    {
        return Err(CliError::new(
            "memory_changed",
            "the upgrade preview digest no longer matches; run --preview again",
            EXIT_REQUEST,
        ));
    }
    let has_mutations = changes.iter().any(|change| change.action != "skip");
    if has_mutations && options.accept_plan.is_none() {
        if !interactive || options.yes {
            return Err(CliError::new(
                "memory_review_required",
                "schema upgrade requires --preview followed by --accept-plan <digest>; project files were not changed",
                EXIT_REQUEST,
            ));
        }
        print_plan_review("Project memory schema upgrade", &review, false);
        if !confirm_prompt(
            "Upgrade project memory schema",
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )? {
            println!("Schema upgrade cancelled; project files were not changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let (updated, skipped) = apply_changes(root, &access, &changes)?;
    let result = json!({
        "schema": 1,
        "root": root,
        "planDigest": digest,
        "targetVersion": target_version,
        "updated": updated,
        "skipped": skipped,
    });
    if as_json {
        println!("{}", json!({"ok":true,"result":result}));
    } else {
        println!(
            "Project memory schema upgraded to v{} at {}.",
            target_version,
            root.display()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn print_plan_review(title: &str, value: &Value, as_json: bool) {
    if as_json {
        println!("{}", json!({"ok":true,"result":value}));
        return;
    }
    println!(
        "{title}: {}\nPlan digest: {}",
        value["root"].as_str().unwrap_or_default(),
        value["planDigest"].as_str().unwrap_or_default()
    );
    if let Some(entries) = value["entries"].as_array() {
        for entry in entries {
            println!(
                "\n{} {}",
                entry["action"].as_str().unwrap_or_default(),
                entry["path"].as_str().unwrap_or_default()
            );
            if entry["action"] != "skip" {
                println!(
                    "Before:\n{}\nAfter:\n{}",
                    terminal_text(entry["expected"].as_str().unwrap_or("(missing)")),
                    terminal_text(entry["proposed"].as_str().unwrap_or_default())
                );
            }
        }
    }
    if let Some(overlaps) = value["ruleOverlaps"]
        .as_array()
        .filter(|items| !items.is_empty())
    {
        println!("\nProposed rule overlaps with AGENTS.md (advisory only):");
        for item in overlaps {
            println!(
                "  line {}: [{}] {} - {}",
                item["agentsLine"].as_u64().unwrap_or_default(),
                item["ruleId"].as_str().unwrap_or_default(),
                item["topic"].as_str().unwrap_or_default(),
                terminal_text(item["excerpt"].as_str().unwrap_or_default()),
            );
        }
    }
}
