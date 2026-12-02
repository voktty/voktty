use crate::document::js_trim;
use crate::template::placeholder_regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_HEAD_BYTES: usize = 1024;
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_COMMANDS_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFactInputs {
    pub git_head: Option<String>,
    pub package_json: Option<String>,
    pub cargo_toml: Option<String>,
    pub pyproject_toml: Option<String>,
    pub go_mod: Option<String>,
    #[serde(default)]
    pub agents_md_exists: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedProjectDefaults {
    pub primary_branch: Option<String>,
    pub verify_commands: Option<String>,
    pub agents_md_path: Option<String>,
}

pub fn detect_project_defaults(facts: &ProjectFactInputs) -> DetectedProjectDefaults {
    DetectedProjectDefaults {
        primary_branch: facts.git_head.as_deref().and_then(detect_primary_branch),
        verify_commands: detect_verify_commands(facts),
        agents_md_path: facts.agents_md_exists.then(|| "AGENTS.md".to_owned()),
    }
}

pub fn annotate_tracking_for_existing_agents(tracking: &str, agents_path: &str) -> String {
    let trimmed_path = js_trim(agents_path);
    if trimmed_path.is_empty()
        || trimmed_path.contains('\0')
        || trimmed_path.chars().any(|ch| ch.is_control())
        || placeholder_regex().is_match(trimmed_path)
    {
        return tracking.to_owned();
    }
    const SEED_TASK: &str =
        "- [T-1] Fill in `PROJECT.md` and `CONTEXT.md` (`../capture/initial.md`).";
    if !tracking.contains(SEED_TASK) {
        return tracking.to_owned();
    }
    let replacement = format!(
        "- [T-1] Fill in `PROJECT.md` and `CONTEXT.md` (`../capture/initial.md`); copy the project summary and verification commands from `{trimmed_path}`."
    );
    tracking.replacen(SEED_TASK, &replacement, 1)
}

fn detect_primary_branch(raw: &str) -> Option<String> {
    if raw.len() > MAX_HEAD_BYTES || raw.contains('\0') {
        return None;
    }
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut non_empty_lines = cleaned.lines().map(js_trim).filter(|line| !line.is_empty());
    let line = non_empty_lines.next()?;
    if non_empty_lines.next().is_some() {
        return None;
    }
    let target = js_trim(line.strip_prefix("ref:")?);
    let branch = js_trim(target.strip_prefix("refs/heads/")?);
    if branch.is_empty()
        || branch.len() > 256
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.starts_with('.')
        || branch.ends_with('.')
        || branch.contains("..")
        || branch
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        || placeholder_regex().is_match(branch)
    {
        return None;
    }
    Some(branch.to_owned())
}

fn detect_verify_commands(facts: &ProjectFactInputs) -> Option<String> {
    let mut seen = BTreeSet::new();
    let mut commands = Vec::new();
    let mut push = |command: String| {
        if !command.is_empty()
            && !command.contains('\0')
            && !command.chars().any(|ch| ch.is_control())
            && !placeholder_regex().is_match(&command)
            && seen.insert(command.clone())
        {
            commands.push(command);
        }
    };

    if let Some(package_json) = facts.package_json.as_deref() {
        for command in detect_package_json_commands(package_json) {
            push(command);
        }
    }
    if let Some(cargo_toml) = facts.cargo_toml.as_deref() {
        for command in detect_cargo_commands(cargo_toml) {
            push(command);
        }
    }
    if let Some(pyproject_toml) = facts.pyproject_toml.as_deref() {
        for command in detect_pyproject_commands(pyproject_toml) {
            push(command);
        }
    }
    if let Some(go_mod) = facts.go_mod.as_deref() {
        for command in detect_go_commands(go_mod) {
            push(command);
        }
    }

    if commands.is_empty() {
        return None;
    }
    let joined = commands.join("\n");
    if joined.len() > MAX_COMMANDS_BYTES || placeholder_regex().is_match(&joined) {
        return None;
    }
    Some(joined)
}

fn detect_package_json_commands(raw: &str) -> Vec<String> {
    if raw.len() > MAX_MANIFEST_BYTES || raw.contains('\0') {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(object) = parsed.as_object() else {
        return Vec::new();
    };
    let Some(scripts) = object.get("scripts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let runner = object
        .get("packageManager")
        .and_then(Value::as_str)
        .and_then(|value| value.split('@').next())
        .map(|name| js_trim(name).to_ascii_lowercase());

    let mut commands = Vec::new();
    for script in [
        "check-types",
        "typecheck",
        "type-check",
        "check",
        "lint",
        "test",
    ] {
        let Some(body) = scripts.get(script).and_then(Value::as_str) else {
            continue;
        };
        if js_trim(body).is_empty() {
            continue;
        }
        let command = match runner.as_deref() {
            Some("pnpm") => format!("pnpm {script}"),
            Some("yarn") => format!("yarn {script}"),
            Some("bun") => format!("bun run {script}"),
            _ if script == "test" => "npm test".to_owned(),
            _ => format!("npm run {script}"),
        };
        commands.push(command);
    }
    commands
}

fn has_toml_section(raw: &str, headers: &[&str]) -> bool {
    raw.lines().any(|line| {
        let trimmed = js_trim(line);
        !trimmed.starts_with('#')
            && headers.iter().any(|header| {
                trimmed == *header
                    || trimmed.starts_with(&format!("{header}."))
                    || trimmed.starts_with(&format!("{header}]"))
            })
    })
}

fn has_quoted_dep(raw: &str, name: &str) -> bool {
    for quote in ['"', '\''] {
        let needle = format!("{quote}{name}");
        let mut rest = raw;
        while let Some(index) = rest.find(&needle) {
            let after = &rest[index + needle.len()..];
            if let Some(next) = after.chars().next() {
                if next == quote || matches!(next, '<' | '>' | '=' | '!' | '~' | ';' | '[' | ' ') {
                    return true;
                }
            }
            rest = &rest[index + needle.len()..];
        }
    }
    false
}

fn detect_cargo_commands(raw: &str) -> Vec<String> {
    if raw.len() > MAX_MANIFEST_BYTES || raw.contains('\0') {
        return Vec::new();
    }
    let has_cargo = raw.lines().any(|line| {
        let trimmed = js_trim(line);
        trimmed == "[package]" || trimmed == "[workspace]"
    });
    if has_cargo {
        vec!["cargo check".to_owned(), "cargo test".to_owned()]
    } else {
        Vec::new()
    }
}

fn detect_pyproject_commands(raw: &str) -> Vec<String> {
    if raw.len() > MAX_MANIFEST_BYTES || raw.contains('\0') {
        return Vec::new();
    }
    let body: String = raw
        .lines()
        .filter(|line| !js_trim(line).starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let mut commands = Vec::new();
    if has_toml_section(&body, &["[tool.ruff"]) || has_quoted_dep(&body, "ruff") {
        commands.push("ruff check .".to_owned());
    }
    if has_toml_section(&body, &["[tool.mypy"]) || has_quoted_dep(&body, "mypy") {
        commands.push("mypy .".to_owned());
    }
    if has_toml_section(&body, &["[tool.pytest"]) || has_quoted_dep(&body, "pytest") {
        commands.push("pytest".to_owned());
    }
    commands
}

fn detect_go_commands(raw: &str) -> Vec<String> {
    if raw.len() > MAX_MANIFEST_BYTES || raw.contains('\0') {
        return Vec::new();
    }
    let has_module = raw.lines().any(|line| {
        let trimmed = js_trim(line);
        !trimmed.is_empty()
            && !trimmed.starts_with("//")
            && trimmed
                .strip_prefix("module ")
                .is_some_and(|rest| !js_trim(rest).is_empty())
    });
    if has_module {
        vec!["go test ./...".to_owned()]
    } else {
        Vec::new()
    }
}
