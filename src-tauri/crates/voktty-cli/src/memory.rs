use super::{usage_error, CliError, EXIT_REQUEST, EXIT_UNAVAILABLE};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use voktty_memory_local::{
    inspect_local_memory_scope, path_policy, resolve_local_memory_directory, DiscoveryControl,
    MemoryReadAccess, NativeScopeObservation, ReadError, StoreError,
};

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;

mod activate;
mod check;
mod init;
mod launch;
mod measure;
mod migrate;
mod recovery;
mod query;

#[derive(Debug, PartialEq)]
pub(super) enum MemoryCommand {
    Help,
    Watch(query::watch::Options),
    Query(Box<query::Options>),
    Status { project: Option<PathBuf> },
    Activate(activate::ActivateOptions),
    Check(check::CheckOptions),
    Init(init::InitOptions),
    Migrate(migrate::MigrateOptions),
    Run(launch::RunOptions),
    Measure(measure::MeasureOptions),
    Recover(recovery::RecoveryOptions),
}

pub(super) fn parse(args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    let mut args = args.into_iter();
    let command = args.next();
    let command = command
        .as_deref()
        .unwrap_or_else(|| std::ffi::OsStr::new("help"));
    let command = command
        .to_str()
        .ok_or_else(|| usage_error("memory command must be UTF-8"))?;
    match command {
        "help" | "--help" | "-h" => {
            if args.next().is_some() {
                return Err(usage_error("unexpected memory help arguments"));
            }
            Ok(MemoryCommand::Help)
        }
        "status" => {
            let mut project = None;
            while let Some(arg) = args.next() {
                if arg != "--project" || project.is_some() {
                    return Err(usage_error(
                        "memory status accepts only one --project <directory>",
                    ));
                }
                let value = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| usage_error("--project requires a directory"))?;
                if value.to_str().is_some_and(|s| s.starts_with('-')) {
                    return Err(usage_error(
                        "--project requires a directory; use ./ for names beginning with -",
                    ));
                }
                project = Some(PathBuf::from(value));
            }
            Ok(MemoryCommand::Status { project })
        }
        "watch" => query::watch::parse(args.collect()),
        "activate" => activate::parse(args.collect()),
        "assignment" | "ack" | "events" | "review" | "finish" | "query" | "brief" | "delta" => query::parse(command,args.collect()),
        "check" => check::parse(args.collect()),
        "init" => init::parse(args.collect()),
        "migrate" => migrate::parse(args.collect()),
        "run" => launch::parse(args.collect()),
        "measure" => measure::parse(args.collect()),
        "recover" => recovery::parse(args.collect()),
        _ => Err(usage_error(
            "available memory commands: status|init|activate|migrate|recover|run|measure|check|query|brief|delta|assignment|finish|events|ack|review|watch; use memory --help",
        )),
    }
}

struct MarkerAccess {
    root: PathBuf,
}

impl MarkerAccess {
    fn marker(&self, path: &Path) -> bool {
        self.root.ancestors().any(|ancestor| {
            let kit = ancestor.join(".voktty");
            path == kit || path.parent() == Some(kit.as_path())
        })
    }
}

impl MemoryReadAccess for MarkerAccess {
    fn allows_metadata(&self, path: &Path) -> bool {
        self.root.ancestors().any(|ancestor| ancestor == path) || self.marker(path)
    }

    fn allows_workspace_root(&self, path: &Path) -> bool {
        self.root.ancestors().any(|ancestor| ancestor == path)
            && path.to_str().is_some_and(path_policy::readable)
    }

    fn allows_read(&self, path: &Path) -> bool {
        self.root
            .ancestors()
            .any(|ancestor| path == ancestor.join(".voktty/kit.json"))
            && path.to_str().is_some_and(path_policy::readable)
    }

    fn allows_enumeration(&self, path: &Path) -> bool {
        self.root
            .ancestors()
            .any(|ancestor| path == ancestor.join(".voktty"))
    }
}

fn map_error(error: ReadError) -> CliError {
    let code = match error {
        ReadError::Denied => "memory_denied",
        ReadError::Unsupported => "memory_unsupported",
        ReadError::Timeout => "memory_timeout",
        ReadError::Busy | ReadError::Store(StoreError::Busy) => "memory_busy",
        ReadError::Limit => "memory_limit",
        ReadError::StaleRoot
        | ReadError::StaleInstallation
        | ReadError::Store(StoreError::Conflict) => "memory_changed",
        ReadError::Store(StoreError::InvalidStore) => "memory_invalid_state",
        _ => "memory_unavailable",
    };
    CliError::new(
        code,
        format!("{error}; no memory was enabled or delivered"),
        EXIT_UNAVAILABLE,
    )
}

fn terminal_text(value: &str) -> String {
    let mut text = String::new();
    for c in value.chars() {
        if (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            text.extend(c.escape_default());
        } else {
            text.push(c);
        }
    }
    text
}

fn resolved_root(observation: &NativeScopeObservation) -> Option<&Path> {
    observation.scope.root_key.as_ref().and_then(|key| {
        observation
            .directories
            .iter()
            .find(|directory| &directory.directory_key == key)
            .map(|directory| directory.path.as_path())
    })
}

fn status(project: &Path) -> Result<Value, CliError> {
    let control = DiscoveryControl::new(Duration::from_secs(5));
    let root = resolve_local_memory_directory(project, &control.read_control().map_err(map_error)?)
        .map_err(map_error)?;
    let access = MarkerAccess { root: root.clone() };
    let observation = inspect_local_memory_scope(&root, &access, &control).map_err(map_error)?;
    control.read_control().map_err(map_error)?;
    Ok(status_report(
        &root,
        &observation,
        json!({"state":"not_checked", "mode":null}),
        "not_checked",
    ))
}

fn status_report(
    root: &Path,
    observation: &NativeScopeObservation,
    policy: Value,
    trust: &str,
) -> Value {
    let state = &observation.scope.state;
    json!({
        "schema":1,
        "transport":"local",
        "directory":root,
        "root":if state == "ready" { resolved_root(observation) } else { None },
        "scope":{
            "state":state,
            "ancestryComplete":observation.scope.ancestry_complete,
            "descendantsChecked":false,
            "ancestorKits":observation.directories.iter().filter(|d| d.state == "valid").map(|d| &d.path).collect::<Vec<_>>(),
            "blockedCount":observation.blocked_paths.len(),
        },
        "policy":policy,
        "trust":trust,
        "capabilities":{"discovery":true, "initialization":true, "persistentPolicy":false, "measurement":true, "check":true, "contextDelivery":cfg!(target_os = "linux"), "capture":false,
            "recovery":{"preview":true,"completeInitialization":cfg!(any(target_os = "linux", target_os = "android", windows))},
            "initialPromptLaunch":{"platform":"linux","codexVersions":["0.165.0"],"claudeVersions":["2.1.312"],"resume":false,"compaction":false}},
    })
}

pub(super) fn run(command: MemoryCommand, as_json: bool) -> Result<ExitCode, CliError> {
    match command {
        MemoryCommand::Query(options) => query::run(*options, as_json),
        MemoryCommand::Help => {
            println!("Assign: voktty memory assignment (--preview | --accept-review <digest>) < assignment.json");
            println!("Watch: voktty memory ack <consumer> --state-dir <private-directory> --batch <id>");
            println!("Poll: voktty memory events <consumer> --state-dir <private-directory> [--limit N]");
            println!("Linux foreground: memory watch [off] | memory watch notice --project <absolute-root> --seconds <1..3600> | memory watch wake --project <absolute-root> --seconds <1..3600> --coordinator local-review --turns <1..32> --cost-micros 0 [--after-seconds <0..3600>]");
            println!("New handoffs only. Local read-only review, no model calls. Stop with Ctrl+C. Each line is a separate receipt.");
            println!("Reservation age alert: add --resource-ttl-seconds <positive seconds> to events, history and ack. Never releases slots.");
            println!("Workbench: add --test-of <task-id> to events, history and ack");
            println!("Team streams: add one of --approval-of, --verdict-of, --messages-from, --resolved-of or --compaction-of followed by an agent name to events, history and ack");
            println!("History: add --history [--cursor <cursor>] to events to read observed revisions without acknowledging them");
            println!("Inspect: voktty memory review --preview [--limit N]");
            println!("Query: add --require-complete without a cursor to reject missing, ambiguous or incomplete results");
            println!("History: voktty memory query --handoffs <task> [--cursor <cursor>] [--budget bytes] [--limit N]");
            println!("Publish: voktty memory finish (--preview | --accept-review <digest>) < verdict.json");
            println!("Read: voktty memory query [terms] [--file <path>] [--section <heading>] [--archive] [--cursor <cursor>] [--limit N] [--budget bytes] [--plans-dir <relative-directory>] [--project <directory>] [--json]");
            println!("Resume: voktty memory brief (<task> | --agent <name>) [--section <milestone>] or memory delta <task> --since <digest>");
            println!("Verify: voktty memory brief <task> --handoff <latestHandoff.digest>");
            println!("Reservations: add --coordination to brief or delta for worktree observations");
            println!("Inbox: add --coordination --messages-from <agent> to brief or delta for pending messages to the live reader (null if unknown)");
            println!("Local team: add --offer-to <session>, --offer-from <session>, --accept-offer <id> or --inspect-offer <id>");
            println!("Check: voktty memory check [--project <directory>] [--before <ref>] [--json]\nChecks current memory files and protected rules against a git commit baseline (default HEAD)\nwithout opening global memory storage or changing files. Exits nonzero on memory loss or\ninvalid --before refs; protected rule changes (AGENTS.md, kit bases) are reported as warnings.\n");
            println!("Recovery: voktty memory recover [--project <directory>]\n                              --preview | --accept-review <sha256> [--json]\nReviews and completes interrupted initialization from the project's record.\nPreserves project content and original rules; refuses live or unknown operations.\nDoes not open global memory storage, change permissions or start an agent.\nNo force or automatic acceptance; review the complete plan before applying it.\n");
            println!("Measure: voktty memory measure [--project <directory>] [--up-next-heading <heading>] [--json]\nReports configured character, Up next and handoff limits without private state or writes.\nThe default heading is Up next; pass the exact translated heading when needed.\nUnknown or exceeded metrics exit 5. This command does not compact or archive files.\n");
            println!("Launch: voktty memory run [--project <directory>] [--session|--no-memory]\n                          codex|claude|agy [-- <agent-args...>]\nWithout memory, Unix launch preserves all agent arguments and terminal IO.\nOn Linux, --session reads project files without global storage and prefixes the initial user prompt\nin Codex 0.165.0 or Claude 2.1.312, preserving verified interactive options and the request.\nNative agent approvals remain in force. Context argv may be visible in local process listings.\nResume, remote/cwd overrides, other versions and unverified modes require the manual\nstartup-message alternative. Run never initializes state or grants captures. Wrapper\n--json is unavailable; agent --json is forwarded only without integration. Windows launch is unavailable.\n");
            println!("Activate: voktty memory activate [--project <directory>] [--link-agents] [--link-claude]\n                                 [--preview | --accept-plan <sha256>] [--json]\nTransitions activation from pending to active in .voktty/kit.json and installs/updates\nreviewed AGENTS.md and CLAUDE.md links without altering existing project rules.\n");
            println!("Migrate: voktty memory migrate --from <folder> [--project <directory>] [--plans-dir <dir>]\n                               [--preview | --accept-plan <sha256>] [--yes] [--json]\nInventories legacy memory (such as PROMPTS/) with explicit destinations and IDs.\nWrites nothing during --preview or on mismatched --accept-plan digest.\n");
            println!("Usage: voktty memory status [--project <directory>] [--json]\n       voktty memory init [--project <directory>] [--set <name=value>]...\n                          [--push-policy owner|after-release|free]\n                          [--production-policy owner|delegated:<role>]\n                          [--rules-mode full|project-owned] [--plans-dir <dir>]\n                          [--activation pending|active] [--overlaps] [--upgrade-schema]\n                          [--preview | --accept-plan <sha256>] [--json]\n\nStatus reads markers without changing project files. Init creates or repairs the\nproject kit and both AGENTS.md/CLAUDE.md links in the current directory.\nUse --project for another directory or --preview to inspect without writing.\nWith --activation pending, AGENTS.md/CLAUDE.md links are left untouched until\nvoktty memory activate runs. --upgrade-schema updates a schema 1 kit to schema 2\nwith updated kit.lock.json without changing existing behavior.\nInit never opens application memory storage or starts an agent.\nExisting rules and private-ignore replacements require a reviewed --accept-plan\nor interactive acceptance. Unknown conflicts are never overwritten.\nCompatibility: --yes and --link-agents/--link-claude remain accepted; --yes never\nbypasses the reviewed digest for replacements.\n--set names: project_name, project_summary, owner_title, primary_branch, verify_commands,\n             language, created_at (YYYY-MM-DD), default_runtime, default_model.\nDefaults: folder name, current UTC date, English and the shared template defaults.\nProject memory may be committed to Git; review content before sharing it.");
            Ok(ExitCode::SUCCESS)
        }
        MemoryCommand::Watch(options) => query::watch::run(options, as_json),
        MemoryCommand::Activate(options) => activate::run(options, as_json),
        MemoryCommand::Check(options) => check::run(options, as_json),
        MemoryCommand::Init(options) => init::run(options, as_json),
        MemoryCommand::Migrate(options) => migrate::run(options, as_json),
        MemoryCommand::Run(options) => launch::run(options, as_json),
        MemoryCommand::Measure(options) => measure::run(options, as_json),
        MemoryCommand::Recover(options) => recovery::run(options, as_json),
        MemoryCommand::Status { project } => {
            let project = project.unwrap_or_else(|| PathBuf::from("."));
            let project = if project.is_absolute() {
                project
            } else {
                std::env::current_dir()
                    .map_err(|_| map_error(ReadError::Unavailable))?
                    .join(project)
            };
            let result = status(&project)?;
            let available = matches!(
                result["scope"]["state"].as_str(),
                Some("ready" | "absent" | "reserved")
            );
            if as_json {
                println!("{}", json!({"ok":true,"result":result}));
            } else {
                println!(
                    "Project memory: {}\nDirectory: {}",
                    result["scope"]["state"].as_str().unwrap_or("incomplete"),
                    result["directory"].as_str().unwrap_or_default()
                );
                if let Some(root) = result["root"].as_str() {
                    println!("Memory root: {root}");
                }
                if !available {
                    if let Some(kits) = result["scope"]["ancestorKits"].as_array() {
                        for root in kits.iter().filter_map(Value::as_str) {
                            println!("Ancestor kit: {root}");
                        }
                    }
                }
                println!(
                    "Policy: {} ({})\nTrust: {}",
                    result["policy"]["mode"].as_str().unwrap_or("not checked"),
                    result["policy"]["state"].as_str().unwrap_or("not_checked"),
                    result["trust"].as_str().unwrap_or("not_checked")
                );
                println!("No context was delivered. Use memory init to prepare project files or memory run --session for a compatible explicit launch.");
            }
            Ok(if available {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(EXIT_REQUEST)
            })
        }
    }
}
