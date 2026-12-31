use super::{
    map_error, terminal_text, usage_error, CliError, MarkerAccess, MemoryCommand, EXIT_REQUEST,
    EXIT_UNAVAILABLE,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use voktty_memory_local::{
    inspect_local_memory_scope, observe_local_memory_preservation, path_policy,
    resolve_local_memory_directory, DiscoveryControl, MemoryReadAccess, ReadError,
};
use voktty_workspace_kit::{
    check_memory_preservation_with_options, handoff_created_at_ms, is_memory_protected_path,
    measure_memory, memory_protected_paths, parse_kit_config, snapshot_memory_protected,
    HandoffFile, HandoffInventory, MemoryCheckIssue, PathFact, PreservationOptions,
    MAX_PRESERVATION_BYTES, MAX_PRESERVATION_FILES,
};

const MAX_CHECK_FILES: usize = MAX_PRESERVATION_FILES;
const MAX_CHECK_BYTES: usize = MAX_PRESERVATION_BYTES;
const MAX_PROTECTED_FILE_BYTES: usize = 256 * 1024;
const MAX_DOC_BLOB_BYTES: usize = 2 * 1024 * 1024;
const MAX_GIT_LIST_ENTRIES: usize = 20_000;
const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

const SKIPPED_RUNTIME_ENTRIES: &[&str] = &[
    "state",
    "mailbox",
    "locks",
    "sessions",
    "tasks",
    "tasks.json",
    "tools.json",
    "servers",
    "shell-integration",
    "proc",
    "extensions",
    "history.json",
    "trusted-roots.json",
];

#[derive(Debug, PartialEq)]
pub(crate) struct CheckOptions {
    project: Option<PathBuf>,
    before: String,
}

pub(super) fn parse(args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    if args == [OsString::from("--help")] || args == [OsString::from("-h")] {
        return Ok(MemoryCommand::Help);
    }
    let mut args = args.into_iter();
    let mut project = None;
    let mut before = None;
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                usage_error("memory check accepts --project <directory> and --before <ref>")
            })?;
        if flag == "--project" && project.is_none() {
            if value.to_str().is_some_and(|value| value.starts_with('-')) {
                return Err(usage_error(
                    "--project requires a directory; use ./ for names beginning with -",
                ));
            }
            project = Some(PathBuf::from(value));
        } else if flag == "--before" && before.is_none() {
            let value = value
                .into_string()
                .map_err(|_| usage_error("--before git ref must be UTF-8"))?;
            if value.starts_with('-') || value.chars().any(char::is_control) {
                return Err(usage_error(
                    "--before requires a valid git ref not starting with -",
                ));
            }
            before = Some(value);
        } else {
            return Err(usage_error("unknown or duplicate memory check option"));
        }
    }
    Ok(MemoryCommand::Check(CheckOptions {
        project,
        before: before.unwrap_or_else(|| "HEAD".into()),
    }))
}

struct CheckAccess {
    marker: MarkerAccess,
    plans_dir: Option<String>,
}

impl CheckAccess {
    fn new(root: PathBuf, plans_dir: Option<String>) -> Self {
        Self {
            marker: MarkerAccess { root },
            plans_dir: plans_dir.filter(|dir| dir != "plans"),
        }
    }

    fn kit_relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        self.marker
            .root
            .ancestors()
            .find_map(|ancestor| path.strip_prefix(ancestor.join(".voktty")).ok())
    }

    fn plans_relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let dir = self.plans_dir.as_deref()?;
        self.marker
            .root
            .ancestors()
            .find_map(|ancestor| path.strip_prefix(ancestor.join(dir)).ok())
    }

    fn root_entry(&self, path: &Path, names: &[&str]) -> bool {
        path.to_str().is_some_and(path_policy::readable)
            && self
                .marker
                .root
                .ancestors()
                .any(|ancestor| names.iter().any(|name| path == ancestor.join(name)))
    }

    fn is_skipped_runtime(relative: &Path) -> bool {
        relative
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .is_some_and(|first| SKIPPED_RUNTIME_ENTRIES.contains(&first))
    }

    fn is_allowed_dir(relative: &Path) -> bool {
        let Some(text) = relative.to_str() else {
            return false;
        };
        let text = text.replace(std::path::MAIN_SEPARATOR, "/");
        if matches!(
            text.as_str(),
            "plans"
                | "domains"
                | "architecture"
                | "rituals"
                | "external"
                | "archive"
                | "capture"
                | "team"
                | "team/roles"
                | "continuity"
                | "continuity/handoffs"
        ) {
            return true;
        }
        if let Some(rest) = text.strip_prefix("archive/") {
            let month = rest.split('/').next().unwrap_or("");
            return month.is_ascii()
                && month.len() == 7
                && month.as_bytes()[4] == b'-'
                && month[..4].bytes().all(|c| c.is_ascii_digit())
                && month[..4] >= *"1970"
                && ("01"..="12").contains(&&month[5..]);
        }
        false
    }

    fn is_allowed_file(relative: &Path) -> bool {
        let Some(text) = relative.to_str() else {
            return false;
        };
        if Self::is_skipped_runtime(relative) {
            return false;
        }
        let text = text.replace(std::path::MAIN_SEPARATOR, "/");
        is_memory_protected_path(&format!(".voktty/{text}"))
            || (text.ends_with(".md")
                && !matches!(
                    text.rsplit_once('/').map(|(parent, _)| parent),
                    Some("capture" | "team" | "team/roles")
                ))
    }
}

impl MemoryReadAccess for CheckAccess {
    fn allows_metadata(&self, path: &Path) -> bool {
        self.marker.allows_metadata(path)
            || self.root_entry(path, &["AGENTS.md", "CLAUDE.md"])
            || (path.to_str().is_some_and(path_policy::readable)
                && (self
                    .kit_relative(path)
                    .is_some_and(|rel| !Self::is_skipped_runtime(rel))
                    || self.plans_dir.as_deref().is_some_and(|dir| {
                        self.marker.root.ancestors().any(|ancestor| {
                            let target = ancestor.join(dir);
                            path == target
                                || target
                                    .ancestors()
                                    .any(|part| part != ancestor && path == part && part.starts_with(ancestor))
                        })
                    })
                    || self.plans_relative(path).is_some()))
    }

    fn allows_workspace_root(&self, path: &Path) -> bool {
        self.marker.allows_workspace_root(path)
    }

    fn allows_read(&self, path: &Path) -> bool {
        self.marker.allows_read(path)
            || self.root_entry(path, &["AGENTS.md", "CLAUDE.md"])
            || (path.to_str().is_some_and(path_policy::readable)
                && (self.kit_relative(path).is_some_and(Self::is_allowed_file)
                    || self.plans_relative(path).is_some_and(|rel| {
                        rel.extension().and_then(|e| e.to_str()) == Some("md")
                    })))
    }

    fn allows_enumeration(&self, path: &Path) -> bool {
        self.marker.allows_enumeration(path)
            || (path.to_str().is_some_and(path_policy::readable)
                && (self.kit_relative(path).is_some_and(Self::is_allowed_dir)
                    || self
                        .plans_dir
                        .as_deref()
                        .is_some_and(|dir| {
                            self.marker
                                .root
                                .ancestors()
                                .any(|ancestor| path == ancestor.join(dir))
                        })
                    || self.plans_relative(path).is_some()))
    }
}

enum GitRunError {
    Unavailable(String),
    Timeout,
    Limit,
}

struct GitOutput {
    success: bool,
    stdout: Vec<u8>,
}

fn run_git_bounded(
    root: &Path,
    args: &[&str],
    max_stdout: usize,
) -> Result<GitOutput, GitRunError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|_| GitRunError::Unavailable("git executable is unavailable".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| GitRunError::Unavailable("git stdout pipe is unavailable".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| GitRunError::Unavailable("git stderr pipe is unavailable".into()))?;

    let deadline = Instant::now() + GIT_COMMAND_TIMEOUT;
    let mut timed_out = false;
    let (out_res, err_res) = std::thread::scope(|scope| {
        let out_handle = scope.spawn(move || {
            let mut buf = Vec::new();
            let res = stdout.take((max_stdout + 1) as u64).read_to_end(&mut buf);
            (res, buf)
        });
        let err_handle = scope.spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.take(16 * 1024).read_to_end(&mut buf);
        });
        let mut status = None;
        loop {
            match child.try_wait() {
                Ok(Some(done)) => {
                    status = Some(done);
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let out = out_handle.join();
        let _ = err_handle.join();
        (status, out)
    });

    if timed_out {
        return Err(GitRunError::Timeout);
    }
    let status = out_res.ok_or_else(|| GitRunError::Unavailable("git process failed".into()))?;
    let (read_res, stdout) =
        err_res.map_err(|_| GitRunError::Unavailable("git output reader panicked".into()))?;
    read_res.map_err(|_| GitRunError::Unavailable("failed reading git output".into()))?;
    if stdout.len() > max_stdout {
        return Err(GitRunError::Limit);
    }
    Ok(GitOutput {
        success: status.success(),
        stdout,
    })
}

fn map_git_error(error: GitRunError) -> CliError {
    match error {
        GitRunError::Unavailable(message) => {
            CliError::new("memory_unavailable", message, EXIT_UNAVAILABLE)
        }
        GitRunError::Timeout => CliError::new(
            "memory_timeout",
            "git command exceeded 10s deadline",
            EXIT_UNAVAILABLE,
        ),
        GitRunError::Limit => CliError::new(
            "memory_limit",
            "git baseline exceeded memory check size limit",
            EXIT_UNAVAILABLE,
        ),
    }
}

fn resolve_git_commit(root: &Path, reference: &str) -> Result<String, CliError> {
    let worktree = run_git_bounded(root, &["rev-parse", "--is-inside-work-tree"], 64)
        .map_err(map_git_error)?;
    if !worktree.success {
        return Err(CliError::new(
            "memory_unavailable",
            "project directory is not inside a git repository",
            EXIT_UNAVAILABLE,
        ));
    }
    let target = format!("{reference}^{{commit}}");
    let output = run_git_bounded(
        root,
        &["rev-parse", "--verify", "--end-of-options", &target],
        256,
    )
    .map_err(map_git_error)?;
    if !output.success {
        return Err(usage_error(format!(
            "unknown or invalid --before git reference: {reference}"
        )));
    }
    let sha = std::str::from_utf8(&output.stdout)
        .map(|s| s.trim())
        .ok()
        .filter(|s| {
            matches!(s.len(), 40 | 64)
                && s.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
        .ok_or_else(|| {
            CliError::new(
                "memory_unavailable",
                "unexpected git revision output",
                EXIT_UNAVAILABLE,
            )
        })?;
    Ok(sha.to_owned())
}

fn read_git_blob(root: &Path, sha: &str, path: &str, max_bytes: usize) -> Result<String, CliError> {
    let spec = format!("{sha}:./{path}");
    let output =
        run_git_bounded(root, &["cat-file", "blob", &spec], max_bytes).map_err(map_git_error)?;
    if !output.success {
        return Err(CliError::new(
            "memory_unavailable",
            format!("failed to read git blob for {path}"),
            EXIT_UNAVAILABLE,
        ));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| {
        CliError::new(
            "memory_invalid_state",
            format!("baseline file {path} is not valid UTF-8"),
            EXIT_UNAVAILABLE,
        )
    })?;
    if text.contains('\0') {
        return Err(CliError::new(
            "memory_invalid_state",
            format!("baseline file {path} contains NUL bytes"),
            EXIT_UNAVAILABLE,
        ));
    }
    Ok(text)
}

struct GitBaseline {
    sources: BTreeMap<String, PathFact>,
    protected_sources: BTreeMap<String, PathFact>,
}

fn load_git_baseline(root: &Path, sha: &str, reference: &str) -> Result<GitBaseline, CliError> {
    let mut ls_args: Vec<&str> = vec![
        "ls-tree",
        "-r",
        "-z",
        "--name-only",
        sha,
        "--",
        ".voktty",
        "AGENTS.md",
        "CLAUDE.md",
    ];
    let baseline_plans_dir = run_git_bounded(
        root,
        &["cat-file", "blob", &format!("{sha}:./.voktty/kit.json")],
        MAX_PROTECTED_FILE_BYTES,
    )
    .ok()
    .filter(|out| out.success)
    .and_then(|out| String::from_utf8(out.stdout).ok())
    .and_then(|text| parse_kit_config(&text).ok())
    .and_then(|cfg| {
        cfg.get("plans")
            .and_then(|p| p.get("dir"))
            .and_then(|v| v.as_str())
            .filter(|dir| *dir != "plans")
            .map(str::to_owned)
    });
    if let Some(dir) = baseline_plans_dir.as_deref() {
        ls_args.push(dir);
    }
    let listed = run_git_bounded(root, &ls_args, MAX_CHECK_BYTES).map_err(map_git_error)?;
    if !listed.success {
        return Err(CliError::new(
            "memory_unavailable",
            format!("failed listing baseline tree for {reference}"),
            EXIT_UNAVAILABLE,
        ));
    }

    let mut protected_paths: BTreeSet<String> = BTreeSet::new();
    let mut doc_paths: Vec<(String, String)> = Vec::new();
    let mut entry_count = 0usize;

    for raw in listed.stdout.split(|b| *b == 0) {
        if raw.is_empty() {
            continue;
        }
        entry_count += 1;
        if entry_count > MAX_GIT_LIST_ENTRIES {
            return Err(CliError::new(
                "memory_limit",
                "baseline tree exceeded entry limit",
                EXIT_UNAVAILABLE,
            ));
        }
        let path = std::str::from_utf8(raw).map_err(|_| {
            CliError::new(
                "memory_unsupported",
                "baseline contains non-UTF-8 path",
                EXIT_UNAVAILABLE,
            )
        })?;
        if path.len() > 4096
            || path
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | ':' | '%' | '?' | '#'))
            || path
                .split('/')
                .any(|p| p.is_empty() || matches!(p, "." | ".."))
        {
            return Err(CliError::new(
                "memory_unsupported",
                format!("unsupported baseline path: {path}"),
                EXIT_UNAVAILABLE,
            ));
        }
        if path == "AGENTS.md" || path == "CLAUDE.md" {
            protected_paths.insert(path.to_owned());
            continue;
        }
        let Some(rel) = path.strip_prefix(".voktty/") else {
            if let Some(dir) = baseline_plans_dir.as_deref() {
                let prefix = format!("{dir}/");
                if path.starts_with(&prefix) && path.ends_with(".md") {
                    let filename = path.rsplit('/').next().unwrap_or("");
                    if !matches!(
                        filename,
                        "README.md" | "_TEMPLATE.md" | "INDEX.md" | "TRACKING.md"
                    ) {
                        doc_paths.push((path.to_owned(), path.to_owned()));
                    }
                }
            }
            continue;
        };
        if CheckAccess::is_skipped_runtime(Path::new(rel)) {
            continue;
        }
        if is_memory_protected_path(path) {
            protected_paths.insert(path.to_owned());
        } else if rel.ends_with(".md") {
            let parent = Path::new(rel).parent().and_then(|p| p.to_str());
            if (parent.is_none_or(str::is_empty) && !matches!(rel, "PROJECT.md" | "CONTEXT.md"))
                || (parent == Some("continuity") && rel != "continuity/CHANGELOG.md")
                || matches!(parent, Some("capture" | "team" | "team/roles"))
            {
                return Err(CliError::new(
                    "memory_unsupported",
                    format!("unsupported baseline document path: {path}"),
                    EXIT_UNAVAILABLE,
                ));
            }
            doc_paths.push((path.to_owned(), rel.to_owned()));
        } else {
            return Err(CliError::new(
                "memory_unsupported",
                format!("unsupported baseline file: {path}"),
                EXIT_UNAVAILABLE,
            ));
        }
    }

    if !protected_paths.contains(".voktty/kit.json") {
        return Err(CliError::new(
            "memory_baseline_missing",
            format!("no .voktty/kit.json found in git reference '{reference}'; nothing to compare"),
            EXIT_UNAVAILABLE,
        ));
    }

    let mut protected_sources: BTreeMap<String, PathFact> = memory_protected_paths()
        .into_iter()
        .map(|path| (path, PathFact::Absent))
        .collect();
    if doc_paths.len() + protected_sources.len().max(protected_paths.len()) > MAX_CHECK_FILES {
        return Err(CliError::new(
            "memory_limit",
            format!("baseline file count exceeds {MAX_CHECK_FILES}-file limit"),
            EXIT_UNAVAILABLE,
        ));
    }

    let mut total_bytes = 0usize;
    for path in protected_paths {
        let remaining = MAX_CHECK_BYTES.saturating_sub(total_bytes);
        let limit = MAX_PROTECTED_FILE_BYTES.min(remaining);
        let text = read_git_blob(root, sha, &path, limit)?;
        total_bytes = total_bytes
            .checked_add(text.len())
            .filter(|n| *n <= MAX_CHECK_BYTES)
            .ok_or_else(|| {
                CliError::new(
                    "memory_limit",
                    format!("baseline exceeded {MAX_CHECK_BYTES}-byte limit"),
                    EXIT_UNAVAILABLE,
                )
            })?;
        protected_sources.insert(path, PathFact::File { text });
    }
    if doc_paths.len() + protected_sources.len() > MAX_CHECK_FILES {
        return Err(CliError::new(
            "memory_limit",
            format!("baseline file count exceeds {MAX_CHECK_FILES}-file limit"),
            EXIT_UNAVAILABLE,
        ));
    }

    let mut sources = BTreeMap::new();
    for (repo_path, kit_rel) in doc_paths {
        let remaining = MAX_CHECK_BYTES.saturating_sub(total_bytes);
        let limit = MAX_DOC_BLOB_BYTES.min(remaining);
        let text = read_git_blob(root, sha, &repo_path, limit)?;
        total_bytes = total_bytes
            .checked_add(text.len())
            .filter(|n| *n <= MAX_CHECK_BYTES)
            .ok_or_else(|| {
                CliError::new(
                    "memory_limit",
                    format!("baseline exceeded {MAX_CHECK_BYTES}-byte limit"),
                    EXIT_UNAVAILABLE,
                )
            })?;
        sources.insert(kit_rel, PathFact::File { text });
    }

    Ok(GitBaseline {
        sources,
        protected_sources,
    })
}

fn measure_from_captured(
    config: &str,
    sources: &BTreeMap<String, PathFact>,
    now_ms: u64,
) -> Result<voktty_workspace_kit::MemoryMeasurements, CliError> {
    let mut handoffs = Vec::new();
    for path in sources.keys() {
        let Some(name) = path.strip_prefix("continuity/handoffs/") else {
            continue;
        };
        if name.contains('/') || name.eq_ignore_ascii_case("README.md") || !name.ends_with(".md") {
            continue;
        }
        handoffs.push(HandoffFile {
            name: name.to_owned(),
            created_at_ms: handoff_created_at_ms(name),
        });
    }
    let inventory = HandoffInventory {
        complete: true,
        files: handoffs,
    };
    measure_memory(config, sources, &inventory, now_ms, "Up next")
        .map_err(|e| map_error(ReadError::Contract(e)))
}

fn format_subjects(issue: &MemoryCheckIssue) -> String {
    issue
        .subjects
        .iter()
        .map(|s| terminal_text(s))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn run(options: CheckOptions, as_json: bool) -> Result<ExitCode, CliError> {
    let project = options.project.unwrap_or_else(|| PathBuf::from("."));
    let project = if project.is_absolute() {
        project
    } else {
        std::env::current_dir()
            .map_err(|_| map_error(ReadError::Unavailable))?
            .join(project)
    };
    let control = DiscoveryControl::new(Duration::from_secs(15));
    let execution =
        resolve_local_memory_directory(&project, &control.read_control().map_err(map_error)?)
            .map_err(map_error)?;
    let sha = resolve_git_commit(&execution, &options.before)?;
    let marker_access = MarkerAccess {
        root: execution.clone(),
    };
    let scope =
        inspect_local_memory_scope(&execution, &marker_access, &control).map_err(map_error)?;
    if scope.scope.state != "ready" {
        return Err(map_error(ReadError::Unavailable));
    }
    let memory_root = super::resolved_root(&scope)
        .ok_or_else(|| map_error(ReadError::Unavailable))?
        .to_path_buf();
    let baseline = load_git_baseline(&memory_root, &sha, &options.before)?;
    let previous_protected = snapshot_memory_protected(&baseline.protected_sources, true)
        .map_err(|e| map_error(ReadError::Contract(e)))?;

    let config_plans_dir = std::fs::read_to_string(memory_root.join(".voktty/kit.json"))
        .ok()
        .and_then(|text| parse_kit_config(&text).ok())
        .and_then(|cfg| {
            cfg.get("plans")
                .and_then(|p| p.get("dir"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        });
    let access = CheckAccess::new(execution.clone(), config_plans_dir.clone());
    let read_control = DiscoveryControl::new(Duration::from_secs(15));
    let current =
        observe_local_memory_preservation(&execution, &access, &read_control).map_err(map_error)?;
    let config =
        parse_kit_config(current.config()).map_err(|e| map_error(ReadError::Contract(e)))?;
    let plans_dir = config
        .get("plans")
        .and_then(|p| p.get("dir"))
        .and_then(|v| v.as_str())
        .unwrap_or("plans")
        .to_owned();
    let pres_options = PreservationOptions { plans_dir };
    let after_days = config["archive"]["afterDays"]
        .as_f64()
        .filter(|days| days.is_finite() && days.fract() == 0.0 && (1.0..=36500.0).contains(days))
        .ok_or_else(|| map_error(ReadError::InvalidInput))? as u64;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .filter(|now| *now <= 8640000000000000)
        .ok_or_else(|| map_error(ReadError::InvalidInput))?;

    let report = check_memory_preservation_with_options(
        &baseline.sources,
        current.sources(),
        &previous_protected,
        current.protected(),
        now_ms,
        after_days,
        &pres_options,
    )
    .map_err(|e| map_error(ReadError::Contract(e)))?;
    let measurements = measure_from_captured(current.config(), current.sources(), now_ms)?;

    let (warnings, blocking): (Vec<&MemoryCheckIssue>, Vec<&MemoryCheckIssue>) = report
        .issues
        .iter()
        .partition(|issue| issue.code.starts_with("PROTECTED_"));
    let passed = blocking.is_empty();

    if as_json {
        println!(
            "{}",
            json!({
                "ok": true,
                "result": {
                    "schema": 1,
                    "transport": "local",
                    "root": current.root(),
                    "before": {
                        "ref": options.before,
                        "commit": sha,
                    },
                    "passed": passed,
                    "warnings": warnings,
                    "blockingIssues": blocking,
                    "report": report,
                    "measurements": measurements,
                }
            })
        );
    } else {
        println!(
            "Memory root: {}\nBaseline: {} ({})",
            terminal_text(&current.root().to_string_lossy()),
            terminal_text(&options.before),
            &sha[..sha.len().min(12)]
        );
        for warning in &warnings {
            println!("Warning [{}]: {}", warning.code, format_subjects(warning));
        }
        for issue in &blocking {
            println!("Issue [{}]: {}", issue.code, format_subjects(issue));
        }
        for entry in &measurements.measurements {
            if entry.status == "exceeded" {
                println!(
                    "Size warning: {} {} ({} / {}); run 'voktty memory measure' for details.",
                    entry.path,
                    entry.metric,
                    entry
                        .value
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "unknown".into()),
                    entry.limit
                );
            }
        }
        if passed {
            println!("OK: memory check passed.");
        } else {
            println!("FAILED: {} blocking memory issue(s) found.", blocking.len());
        }
    }

    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_REQUEST)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_authority_blocks_secrets_and_private_runtime_state() {
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let access = CheckAccess::new(root.clone(), None);
        for path in [
            ".env",
            ".ssh/id_rsa",
            "src/main.rs",
            "README.md",
            ".voktty/state/private.json",
            ".voktty/sessions/one.json",
            ".voktty/mailbox/note.json",
            ".voktty/locks/lock.json",
            ".voktty/proc/123",
        ] {
            assert!(!access.allows_read(&root.join(path)), "{path}");
        }
        for dir in [
            ".voktty/state",
            ".voktty/sessions",
            ".voktty/mailbox",
            ".voktty/locks",
        ] {
            assert!(!access.allows_enumeration(&root.join(dir)), "{dir}");
        }
        assert!(!access.allows_enumeration(&root));
        for path in [
            ".voktty/plans/TRACKING.md",
            ".voktty/INIT.md",
            ".voktty/kit.json",
            "AGENTS.md",
            "CLAUDE.md",
        ] {
            assert!(access.allows_read(&root.join(path)), "{path}");
        }
        assert!(access.allows_enumeration(&root.join(".voktty")));
        assert!(access.allows_enumeration(&root.join(".voktty/plans")));
        assert!(access.allows_enumeration(&root.join(".voktty/archive/2026-01")));
    }

    #[test]
    fn parse_rejects_flag_like_before_refs_and_unknown_options() {
        assert_eq!(
            parse(vec!["--before".into(), "-foo".into()])
                .unwrap_err()
                .code,
            "usage"
        );
        assert_eq!(
            parse(vec!["--before".into(), "--help".into()])
                .unwrap_err()
                .code,
            "usage"
        );
        assert_eq!(
            parse(vec![
                "--before".into(),
                "HEAD".into(),
                "--before".into(),
                "main".into()
            ])
            .unwrap_err()
            .code,
            "usage"
        );
        assert_eq!(
            parse(vec!["--unknown".into(), "x".into()])
                .unwrap_err()
                .code,
            "usage"
        );
        assert_eq!(
            parse(vec![]).unwrap(),
            MemoryCommand::Check(CheckOptions {
                project: None,
                before: "HEAD".into(),
            })
        );
    }
}


pub(super) fn git_text(root: &Path, args: &[&str]) -> Option<String> {
    let output = run_git_bounded(root, args, 65536).ok()?;
    output.success.then(|| String::from_utf8(output.stdout).ok()).flatten()
}
