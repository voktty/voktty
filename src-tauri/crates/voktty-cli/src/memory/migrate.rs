use super::{
    map_error, terminal_text, usage_error, CliError, MemoryCommand, EXIT_REQUEST, EXIT_UNAVAILABLE,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use voktty_memory_local::{path_policy, ReadError};
use voktty_workspace_kit::{
    parse_kit_config, plan_legacy_migration, LegacyMigrationPlan, LegacySourceInput,
    MigrationOptions, ProjectFileInput, MAX_MIGRATION_SOURCE_FILES,
};

const MAX_READ_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_REF_FILES: usize = 512;
const MAX_REF_FILE_BYTES: u64 = 128 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) struct MigrateOptions {
    pub(crate) from: PathBuf,
    pub(crate) project: Option<PathBuf>,
    pub(crate) plans_dir: Option<String>,
    pub(crate) preview: bool,
    pub(crate) yes: bool,
    pub(crate) accept_plan: Option<String>,
}

pub(super) fn parse(args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    if args == [OsString::from("--help")] || args == [OsString::from("-h")] {
        return Ok(MemoryCommand::Help);
    }
    let mut from: Option<PathBuf> = None;
    let mut project: Option<PathBuf> = None;
    let mut plans_dir: Option<String> = None;
    let mut preview = false;
    let mut yes = false;
    let mut accept_plan: Option<String> = None;
    let mut seen = BTreeSet::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let name = arg
            .to_str()
            .ok_or_else(|| usage_error("migrate options must be UTF-8"))?;
        if !seen.insert(name.to_owned()) {
            return Err(usage_error("duplicate memory migrate option"));
        }
        match name {
            "--from" => {
                let value = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| usage_error("--from requires a folder path"))?;
                if value.to_str().is_some_and(|s| s.starts_with('-')) {
                    return Err(usage_error("--from requires a folder path"));
                }
                from = Some(PathBuf::from(value));
            }
            "--project" => {
                let value = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| usage_error("--project requires a directory"))?;
                if value.to_str().is_some_and(|s| s.starts_with('-')) {
                    return Err(usage_error("--project requires a directory"));
                }
                project = Some(PathBuf::from(value));
            }
            "--plans-dir" => {
                let value = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| usage_error("--plans-dir requires a relative path"))?;
                plans_dir = Some(value);
            }
            "--preview" => preview = true,
            "--yes" => yes = true,
            "--accept-plan" => {
                let digest = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| {
                        usage_error("--accept-plan requires a 64-char sha256 hex digest")
                    })?;
                accept_plan = Some(digest);
            }
            _ => return Err(usage_error("unknown memory migrate option")),
        }
    }
    if preview && accept_plan.is_some() {
        return Err(usage_error(
            "--preview cannot be combined with --accept-plan",
        ));
    }
    let from = from.ok_or_else(|| usage_error("memory migrate requires --from <folder>"))?;
    Ok(MemoryCommand::Migrate(MigrateOptions {
        from,
        project,
        plans_dir,
        preview,
        yes,
        accept_plan,
    }))
}

fn today_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_796_200_000);
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn collect_legacy_inputs_with_prefix(
    root: &Path,
    initial_prefix: &str,
    inputs: &mut Vec<LegacySourceInput>,
) -> Result<(), CliError> {
    let meta = fs::symlink_metadata(root).map_err(|_| {
        CliError::new(
            "memory_unavailable",
            "migration source folder is missing or unreadable",
            EXIT_UNAVAILABLE,
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(CliError::new(
            "memory_unsupported",
            "migration source must be a regular directory",
            EXIT_UNAVAILABLE,
        ));
    }
    let mut queue = vec![(root.to_path_buf(), initial_prefix.to_owned())];
    while let Some((dir, rel_prefix)) = queue.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|_| map_error(ReadError::Io))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| map_error(ReadError::Io))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            let rel = if rel_prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{rel_prefix}/{name}")
            };
            let full = entry.path();
            if !full.to_str().is_some_and(path_policy::readable) {
                continue;
            }
            let ftype = entry.file_type().map_err(|_| map_error(ReadError::Io))?;
            if ftype.is_symlink() {
                continue;
            }
            if ftype.is_dir() {
                queue.push((full, rel));
            } else if ftype.is_file() {
                if inputs.len() >= MAX_MIGRATION_SOURCE_FILES {
                    return Err(CliError::new(
                        "memory_limit",
                        format!("migration source exceeds {MAX_MIGRATION_SOURCE_FILES}-file inventory limit"),
                        EXIT_UNAVAILABLE,
                    ));
                }
                let fmeta = entry.metadata().map_err(|_| map_error(ReadError::Io))?;
                let bytes = usize::try_from(fmeta.len()).unwrap_or(usize::MAX);
                let lower = name.to_ascii_lowercase();
                let wants_text = lower.ends_with(".md")
                    || lower.ends_with(".txt")
                    || lower.ends_with(".log")
                    || lower == "agentes.json";
                let mut text = None;
                let mut binary = !wants_text && !lower.ends_with(".json");
                if wants_text {
                    let file = fs::File::open(&full).map_err(|_| map_error(ReadError::Io))?;
                    let mut buf = Vec::new();
                    let _ = file.take(MAX_READ_TEXT_BYTES + 1).read_to_end(&mut buf);
                    if buf.len() <= MAX_READ_TEXT_BYTES as usize {
                        if let Ok(utf8) = String::from_utf8(buf) {
                            if !utf8.contains('\0') {
                                text = Some(utf8);
                            } else {
                                binary = true;
                            }
                        } else {
                            binary = true;
                        }
                    }
                }
                inputs.push(LegacySourceInput {
                    path: rel,
                    bytes,
                    text,
                    binary,
                });
            }
        }
    }
    Ok(())
}

fn collect_legacy_inputs(from_root: &Path) -> Result<Vec<LegacySourceInput>, CliError> {
    let mut inputs = Vec::new();
    collect_legacy_inputs_with_prefix(from_root, "", &mut inputs)?;
    Ok(inputs)
}

fn collect_project_files(project_root: &Path, skip_dir: &Path) -> Vec<ProjectFileInput> {
    let mut results = Vec::new();
    let skip_canon = fs::canonicalize(skip_dir).ok();
    let candidates = [".claude", ".agents", ".voktty/team", "scripts", "hooks"];
    for root_file in ["AGENTS.md", "CLAUDE.md", "README.md"] {
        let p = project_root.join(root_file);
        if p.is_file() && p.to_str().is_some_and(path_policy::readable) {
            if let Ok(text) = read_bounded_utf8(&p, MAX_REF_FILE_BYTES) {
                results.push(ProjectFileInput {
                    path: root_file.into(),
                    text,
                });
            }
        }
    }
    for sub in candidates {
        let base = project_root.join(sub);
        if !base.is_dir() {
            continue;
        }
        let mut stack = vec![(base, sub.to_owned())];
        while let Some((dir, prefix)) = stack.pop() {
            if results.len() >= MAX_REF_FILES {
                return results;
            }
            if let Some(skip) = &skip_canon {
                if fs::canonicalize(&dir).ok().as_ref() == Some(skip) {
                    continue;
                }
            }
            let Ok(iter) = fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<_> = iter.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                if results.len() >= MAX_REF_FILES {
                    return results;
                }
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if matches!(
                    name.as_str(),
                    "node_modules" | ".git" | "target" | "dist" | "__pycache__"
                ) {
                    continue;
                }
                let rel = format!("{prefix}/{name}");
                let full = entry.path();
                if ft.is_dir() {
                    stack.push((full, rel));
                } else if ft.is_file() && full.to_str().is_some_and(path_policy::readable) {
                    if let Ok(text) = read_bounded_utf8(&full, MAX_REF_FILE_BYTES) {
                        results.push(ProjectFileInput { path: rel, text });
                    }
                }
            }
        }
    }
    results
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let file = fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() > max_bytes as usize {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "too large",
        ));
    }
    String::from_utf8(buf).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "utf8"))
}

fn atomic_write_under_root(root: &Path, rel: &str, text: &str) -> Result<(), CliError> {
    let mut target = root.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || matches!(seg, "." | "..") {
            return Err(map_error(ReadError::Unsupported));
        }
        target.push(seg);
    }
    let parent = target.parent().ok_or_else(|| map_error(ReadError::Io))?;
    fs::create_dir_all(parent).map_err(|_| map_error(ReadError::Io))?;
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".voktty-tmp-{}-{nonce}-{seq}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| map_error(ReadError::Io))?;
    if file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .is_err()
    {
        let _ = fs::remove_file(&tmp);
        return Err(map_error(ReadError::Io));
    }
    drop(file);
    if fs::rename(&tmp, &target).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(map_error(ReadError::Io));
    }
    Ok(())
}

fn apply_migration(
    project_root: &Path,
    from_root: &Path,
    plan: &LegacyMigrationPlan,
) -> Result<(), CliError> {
    let kit_json_path = project_root.join(".voktty/kit.json");
    if !kit_json_path.is_file() {
        return Err(CliError::new(
            "memory_unavailable",
            "project .voktty/kit.json not found; run 'voktty memory init' first",
            EXIT_REQUEST,
        ));
    }
    for file in &plan.generated_files {
        atomic_write_under_root(project_root, &file.path, &file.text)?;
    }
    if plan.plans_dir != "plans" {
        let mut cfg_text =
            fs::read_to_string(&kit_json_path).map_err(|_| map_error(ReadError::Io))?;
        let mut cfg = parse_kit_config(&cfg_text).map_err(|e| map_error(ReadError::Contract(e)))?;
        if cfg.get("schema").and_then(Value::as_u64) == Some(2) {
            cfg["plans"]["dir"] = json!(plan.plans_dir);
            cfg_text =
                serde_json::to_string_pretty(&cfg).map_err(|_| map_error(ReadError::Io))? + "\n";
            atomic_write_under_root(project_root, ".voktty/kit.json", &cfg_text)?;
        }
        let target_plans = project_root.join(&plan.plans_dir);
        fs::create_dir_all(&target_plans).map_err(|_| map_error(ReadError::Io))?;
        for entry in &plan.entries {
            if entry.category == "plan" && entry.action == "link-in-place" {
                let src = from_root.join(&entry.source_path);
                let dst = project_root.join(&entry.destination);
                if src.is_file() && fs::canonicalize(&src).ok() != fs::canonicalize(&dst).ok() {
                    if let Ok(text) = read_bounded_utf8(&src, MAX_READ_TEXT_BYTES) {
                        atomic_write_under_root(project_root, &entry.destination, &text)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn show_preview(plan: &LegacyMigrationPlan, as_json: bool) {
    if as_json {
        println!("{}", json!({"ok": true, "result": plan}));
        return;
    }
    println!(
        "Migration preview from: {}\nPlan digest: {}\nPlans dir: {}\nFiles: {} total, {} classified, {} unclassified\nGenerated files: {} (t_assigned={}, d_assigned={}, q_assigned={}, legacy_refs={})",
        terminal_text(&plan.from_label),
        plan.plan_digest,
        terminal_text(&plan.plans_dir),
        plan.stats.total_source_files,
        plan.stats.classified_files,
        plan.stats.unclassified_files,
        plan.stats.generated_file_count,
        plan.stats.assigned_t_ids,
        plan.stats.assigned_d_ids,
        plan.stats.assigned_q_ids,
        plan.stats.legacy_reference_count,
    );
    for entry in plan.entries.iter().take(40) {
        println!(
            "  [{}] {} -> {} ({})",
            entry.category,
            terminal_text(&entry.source_path),
            terminal_text(&entry.destination),
            entry.action
        );
    }
    if plan.entries.len() > 40 {
        println!(
            "  ... and {} more classified entries",
            plan.entries.len() - 40
        );
    }
    if !plan.legacy_references.is_empty() {
        println!("\nLegacy references to update or link:");
        for hit in &plan.legacy_references {
            println!(
                "  {}:{} matched '{}' -> suggest {}",
                terminal_text(&hit.path),
                hit.line,
                terminal_text(&hit.matched),
                hit.suggested_target
            );
        }
    }
}

pub(super) fn run(options: MigrateOptions, as_json: bool) -> Result<ExitCode, CliError> {
    let cwd = std::env::current_dir().map_err(|_| map_error(ReadError::Unavailable))?;
    let project_root = match &options.project {
        Some(p) if p.is_absolute() => p.clone(),
        Some(p) => cwd.join(p),
        None => cwd.clone(),
    };
    let from_root = if options.from.is_absolute() {
        options.from.clone()
    } else {
        project_root.join(&options.from)
    };
    let kit_cfg = fs::read_to_string(project_root.join(".voktty/kit.json"))
        .ok()
        .and_then(|t| parse_kit_config(&t).ok());
    let project_name = kit_cfg
        .as_ref()
        .and_then(|c| c["project"].as_str().map(str::to_owned))
        .unwrap_or_else(|| {
            project_root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project")
                .to_owned()
        });
    let owner_title = kit_cfg
        .as_ref()
        .and_then(|c| c["values"]["owner_title"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "the owner".into());
    let language = kit_cfg
        .as_ref()
        .and_then(|c| c["language"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "en".into());
    let plans_dir = options
        .plans_dir
        .clone()
        .or_else(|| {
            kit_cfg
                .as_ref()
                .and_then(|c| c.get("plans")?.get("dir")?.as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| "plans".into());
    let archive_after_days = kit_cfg
        .as_ref()
        .and_then(|c| c.get("archive")?.get("afterDays")?.as_u64())
        .unwrap_or(30);
    let from_label = from_root
        .strip_prefix(&project_root)
        .ok()
        .and_then(|p| p.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            from_root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("PROMPTS")
        })
        .to_owned();

    let mut inputs = collect_legacy_inputs(&from_root)?;
    if plans_dir != "plans" {
        let mut external_plans = project_root
            .canonicalize()
            .map_err(|_| map_error(ReadError::Io))?;
        for component in plans_dir.split('/') {
            if component.is_empty()
                || matches!(component, "." | "..")
                || component.contains(['\\', ':'])
            {
                return Err(map_error(ReadError::Unsupported));
            }
            external_plans.push(component);
            if !external_plans.to_str().is_some_and(path_policy::readable)
                || fs::symlink_metadata(&external_plans)
                    .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err(map_error(ReadError::Unsupported));
            }
        }
        if external_plans.is_dir() {
            if let (Ok(ext_canon), Ok(from_canon)) = (
                fs::canonicalize(&external_plans),
                fs::canonicalize(&from_root),
            ) {
                if !ext_canon.starts_with(&from_canon) {
                    collect_legacy_inputs_with_prefix(
                        &external_plans,
                        plans_dir.trim_end_matches('/'),
                        &mut inputs,
                    )?;
                }
            }
        }
    }
    let project_files = collect_project_files(&project_root, &from_root);
    let plan = plan_legacy_migration(
        &inputs,
        &project_files,
        &MigrationOptions {
            project_name,
            owner_title,
            language,
            plans_dir,
            archive_after_days,
            today: today_utc(),
            from_label,
        },
    )
    .map_err(|e| map_error(ReadError::Contract(e)))?;

    if options.preview {
        show_preview(&plan, as_json);
        return Ok(ExitCode::SUCCESS);
    }

    let accepted = match &options.accept_plan {
        Some(digest) => {
            if digest != &plan.plan_digest {
                return Err(CliError::new(
                    "memory_plan_mismatch",
                    format!(
                        "migration plan digest changed (expected {}, got {digest}); re-run --preview",
                        plan.plan_digest
                    ),
                    EXIT_REQUEST,
                ));
            }
            true
        }
        None => {
            show_preview(&plan, as_json);
            if as_json {
                return Err(CliError::new(
                    "memory_review_required",
                    "non-interactive migration requires --preview or --accept-plan <sha256>",
                    EXIT_REQUEST,
                ));
            }
            let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
            if options.yes {
                true
            } else if interactive {
                let mut stdout = std::io::stdout();
                write!(
                    stdout,
                    "\nApply this reviewed migration plan? Type yes to continue [no]: "
                )
                .and_then(|_| stdout.flush())
                .map_err(|_| map_error(ReadError::Io))?;
                let mut answer = String::new();
                std::io::stdin()
                    .lock()
                    .take(1025)
                    .read_line(&mut answer)
                    .map_err(|_| map_error(ReadError::Io))?;
                answer.trim() == "yes"
            } else {
                false
            }
        }
    };

    if !accepted {
        return Err(CliError::new(
            "memory_review_required",
            "migration requires --accept-plan <sha256> after reviewing --preview",
            EXIT_REQUEST,
        ));
    }

    apply_migration(&project_root, &from_root, &plan)?;
    if as_json {
        println!(
            "{}",
            json!({
                "ok": true,
                "result": {
                    "schema": 1,
                    "applied": true,
                    "planDigest": plan.plan_digest,
                    "stats": plan.stats,
                    "legacyReferences": plan.legacy_references,
                }
            })
        );
    } else {
        println!(
            "OK: migrated {} files into {} (plan digest {}). Review legacyReferences and run 'voktty memory check'.",
            plan.stats.classified_files,
            terminal_text(&project_root.join(".voktty").to_string_lossy()),
            plan.plan_digest
        );
    }
    Ok(ExitCode::SUCCESS)
}
