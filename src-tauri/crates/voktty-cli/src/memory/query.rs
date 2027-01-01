#[path = "assignment.rs"]
mod assignment;
#[path = "events.rs"]
mod events;
#[path = "finish.rs"]
mod finish;
#[path = "handoffs.rs"]
mod handoffs;
#[path = "review.rs"]
mod review;
#[path = "watch.rs"]
pub(super) mod watch;
use super::*;
use sha2::{Digest, Sha256};
use voktty_control_protocol::{HandoffAction, ReservationAction};
use voktty_memory_local::read_query_documents;
use voktty_workspace_kit::query::select_memory;

#[derive(Debug, PartialEq)]
pub(crate) struct Options {
    mode: String,
    file: Option<String>,
    require_complete: bool,
    handoffs: bool,
    agent: Option<String>,
    team_event: Option<(events::Signal, String)>,
    resource_ttl: Option<u32>,
    state: Option<PathBuf>,
    batch: Option<String>,
    review: Option<String>,
    project: PathBuf,
    terms: String,
    section: Option<String>,
    plans: Option<String>,
    archive: bool,
    cursor: Option<String>,
    since: Option<String>,
    handoff: Option<String>,
    exchange: Option<HandoffAction>,
    transfer: Option<ReservationAction>,
    coordination: bool,
    mailbox_sender: Option<String>,
    history: bool,
    limit: usize,
    budget: usize,
}

pub(super) fn parse(mode: &str, args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    let mut args = args.into_iter();
    let mut values = std::collections::BTreeMap::new();
    let mut terms = Vec::new();
    while let Some(arg) = args.next() {
        let key = arg
            .into_string()
            .map_err(|_| usage_error("expected UTF-8 argument"))?;
        if key == "--help" {
            return Ok(MemoryCommand::Help);
        }
        if !key.starts_with('-') {
            terms.push(key);
            continue;
        }
        let value = match key.as_str() {
            "--handoffs" => String::new(),
            "--archive" | "--preview" | "--coordination" | "--history" | "--require-complete" => {
                String::new()
            }
            "--file"
            | "--project"
            | "--plans-dir"
            | "--section"
            | "--budget"
            | "--limit"
            | "--cursor"
            | "--agent"
            | "--approval-of"
            | "--verdict-of"
            | "--messages-from"
            | "--resolved-of"
            | "--compaction-of"
            | "--test-of"
            | "--resource-ttl-seconds"
            | "--state-dir"
            | "--batch"
            | "--accept-review"
            | "--since"
            | "--handoff"
            | "--offer-to"
            | "--offer-from"
            | "--accept-offer"
            | "--inspect-offer"
            | "--offer-reservation-to"
            | "--accept-reservation" => args
                .next()
                .and_then(|v| v.into_string().ok())
                .filter(|v| !v.starts_with('-') && !v.trim().is_empty())
                .ok_or_else(|| usage_error("missing option value"))?,
            _ => return Err(usage_error("unknown memory query option")),
        };
        if values.insert(key, value).is_some() {
            return Err(usage_error("duplicate option"));
        }
    }
    let handoffs = values.remove("--handoffs").is_some();
    if handoffs
        && (mode != "query"
            || terms.len() != 1
            || values.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "--project" | "--plans-dir" | "--cursor" | "--limit" | "--budget"
                )
            }))
    {
        return Err(usage_error(
            "use query --handoffs <task> with scope or paging options",
        ));
    }
    let coordination = values.remove("--coordination").is_some();
    if coordination && !matches!(mode, "brief" | "delta") {
        return Err(usage_error("--coordination requires brief or delta"));
    }
    let file = values.remove("--file");
    let require_complete = values.remove("--require-complete").is_some();
    if require_complete && (mode != "query" || values.contains_key("--cursor")) {
        return Err(usage_error(
            "--require-complete requires query without a cursor",
        ));
    }
    if file.is_some() && mode != "query" {
        return Err(usage_error("--file requires query"));
    }
    if terms.is_empty() {
        if let Some(path) = &file {
            terms.push(path.clone());
        }
    }
    let agent = values.remove("--agent");
    if agent.is_some() && !matches!(mode, "brief" | "delta") {
        return Err(usage_error("--agent requires brief or delta"));
    }
    let state = values.remove("--state-dir").map(PathBuf::from);
    let mailbox_sender = if coordination {
        values.remove("--messages-from")
    } else {
        None
    };
    if mailbox_sender
        .as_deref()
        .is_some_and(|s| !events::agent_name(s))
    {
        return Err(usage_error("invalid message sender"));
    }
    let mut team_event = None;
    for (flag, signal) in [
        ("--approval-of", events::Signal::Approval),
        ("--verdict-of", events::Signal::Verdict),
        ("--messages-from", events::Signal::Messages),
        ("--resolved-of", events::Signal::Resolved),
        ("--compaction-of", events::Signal::Compaction),
        ("--test-of", events::Signal::Test),
    ] {
        if let Some(name) = values.remove(flag) {
            if team_event.replace((signal, name)).is_some() {
                return Err(usage_error("select only one team event stream"));
            }
        }
    }
    if team_event.as_ref().is_some_and(|(signal, name)| {
        !matches!(mode, "events" | "ack") || !signal.valid_target(name)
    }) {
        return Err(usage_error(
            "team streams require events or ack and a valid target",
        ));
    }
    let batch = values.remove("--batch");
    let resource_ttl = values
        .remove("--resource-ttl-seconds")
        .map(|raw| {
            raw.parse::<u32>()
                .ok()
                .filter(|n| *n > 0 && team_event.is_none() && matches!(mode, "events" | "ack"))
                .ok_or_else(|| {
                    usage_error(
                        "resource TTL requires a separate event stream and positive seconds",
                    )
                })
        })
        .transpose()?;
    let history = values.remove("--history").is_some();
    if history && mode != "events" {
        return Err(usage_error("--history requires events"));
    }
    if matches!(mode, "events" | "ack") {
        if state.is_none()
            || (mode == "ack") != batch.is_some()
            || terms.len() != 1
            || values.keys().any(|k| {
                !matches!(k.as_str(), "--limit" | "--project" | "--plans-dir")
                    && !(history && k == "--cursor")
            })
        {
            return Err(usage_error(
                "expected consumer and --state-dir, plus --batch for ack",
            ));
        }
    } else if state.is_some() || batch.is_some() {
        return Err(usage_error("unexpected event options"));
    }
    let terms = terms.join(" ");
    let handoff = values.remove("--handoff");
    let exchange = match (
        values.remove("--offer-to"),
        values.remove("--accept-offer"),
        values.remove("--inspect-offer"),
        values.remove("--offer-from"),
    ) {
        (None, None, None, None) => None,
        (Some(id), None, None, None) => Some(HandoffAction::Offer(id)),
        (None, Some(id), None, None) => Some(HandoffAction::Accept(id)),
        (None, None, Some(id), None) => Some(HandoffAction::Inspect(id)),
        (None, None, None, Some(id)) => Some(HandoffAction::From(id)),
        _ => return Err(usage_error("choose one handoff action")),
    };
    let transfer = match (
        values.remove("--offer-reservation-to"),
        values.remove("--accept-reservation"),
    ) {
        (None, None) => None,
        (Some(id), None) if exchange.is_none() => Some(ReservationAction::Offer(id)),
        (None, Some(id))
            if exchange.is_none()
                && id.len() == 64
                && id.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Some(ReservationAction::Accept(id))
        }
        _ => {
            return Err(usage_error(
                "choose one valid handoff or reservation action",
            ))
        }
    };
    if (exchange.is_some() || transfer.is_some()) && handoff.is_none() {
        return Err(usage_error("handoff actions require --handoff"));
    }
    if handoff.as_ref().is_some_and(|id| {
        mode != "brief"
            || terms.is_empty()
            || id.len() != 64
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
    }) {
        return Err(usage_error("--handoff requires brief, a task and a digest"));
    }
    let since = values.remove("--since");
    let review = values.remove("--accept-review");
    let preview = values.remove("--preview").is_some();
    if mode == "review" {
        if !preview
            || review.is_some()
            || !terms.is_empty()
            || values
                .keys()
                .any(|k| !matches!(k.as_str(), "--project" | "--plans-dir" | "--limit"))
        {
            return Err(usage_error("use review --preview"));
        }
    } else if matches!(mode, "finish" | "assignment") {
        if preview == review.is_some()
            || !terms.is_empty()
            || values
                .keys()
                .any(|k| !matches!(k.as_str(), "--project" | "--plans-dir"))
        {
            return Err(usage_error("use --preview or --accept-review <digest>"));
        }
    } else if preview || review.is_some() {
        return Err(usage_error("review options require finish or assignment"));
    }
    if (!matches!(mode, "review" | "finish" | "assignment")
        && agent.is_none()
        && terms.trim().is_empty())
        || terms.len() > 256
        || terms.chars().any(char::is_control)
        || (mode != "review" && (mode == "delta") != since.is_some())
        || since
            .as_ref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(usage_error(
            "expected search terms, --since <digest> requires delta or review",
        ));
    }
    let number = |key: &str, default: usize| {
        values
            .get(key)
            .map(|s| {
                s.parse::<usize>()
                    .map_err(|_| usage_error("expected positive integer"))
            })
            .unwrap_or(Ok(default))
    };
    let budget = number("--budget", if mode == "query" { 3072 } else { 6144 })?;
    let limit = number("--limit", if mode == "query" { 5 } else { 12 })?;
    if !(1024..=24576).contains(&budget) || !(1..=40).contains(&limit) {
        return Err(usage_error("budget must be 1024..24576 and limit 1..40"));
    }
    Ok(MemoryCommand::Query(Box::new(Options {
        mode: mode.into(),
        file,
        require_complete,
        handoffs,
        agent,
        team_event,
        resource_ttl,
        state,
        batch,
        review,
        terms,
        project: values
            .remove("--project")
            .unwrap_or_else(|| ".".into())
            .into(),
        plans: values.remove("--plans-dir"),
        archive: values.contains_key("--archive"),
        section: values.remove("--section"),
        cursor: values.remove("--cursor"),
        since,
        handoff,
        exchange,
        transfer,
        coordination,
        mailbox_sender,
        history,
        budget,
        limit,
    })))
}

#[derive(Clone)]
struct QueryAccess {
    root: PathBuf,
    target: Option<PathBuf>,
    plans: Option<PathBuf>,
    archive: bool,
}
impl QueryAccess {
    fn allowed(&self, path: &Path) -> bool {
        if !path.to_str().is_some_and(path_policy::readable) {
            return false;
        }
        if let Ok(rel) = path.strip_prefix(self.root.join(".voktty")) {
            return rel.as_os_str().is_empty()
                || ["domains", "architecture", "plans", "continuity"]
                    .iter()
                    .any(|d| rel.starts_with(d))
                || (self.archive && rel.starts_with("archive"))
                || ["PROJECT.md", "CONTEXT.md", "kit.json"]
                    .iter()
                    .any(|name| rel == Path::new(name));
        }
        self.plans.as_ref().is_some_and(|dir| path.starts_with(dir))
    }
}
impl MemoryReadAccess for QueryAccess {
    fn allows_workspace_root(&self, path: &Path) -> bool {
        path == self.root && path.to_str().is_some_and(path_policy::readable)
    }
    fn allows_metadata(&self, path: &Path) -> bool {
        self.allowed(path)
            || (self.target.is_some()
                && path.parent() == Some(self.root.join(".voktty/locks").as_path())
                && path.file_name().and_then(|n| n.to_str()).is_some_and(|s| {
                    s.starts_with(".voktty-stage-")
                        || (s.starts_with("task-") && s.ends_with(".lock"))
                }))
            || path == self.root
            || path.parent() == Some(self.root.join(".voktty").as_path())
            || self
                .plans
                .as_ref()
                .is_some_and(|dir| path.starts_with(&self.root) && dir.starts_with(path))
    }
    fn allows_read(&self, path: &Path) -> bool {
        self.target.as_deref() == Some(path)
            || self.allowed(path)
                && (path.extension().is_some_and(|x| x == "md")
                    || path == self.root.join(".voktty/kit.json"))
    }
    fn allows_enumeration(&self, path: &Path) -> bool {
        self.allowed(path)
    }
}

pub(super) fn run(mut o: Options, as_json: bool) -> Result<ExitCode, CliError> {
    let control = DiscoveryControl::new(Duration::from_secs(12));
    let requested =
        std::path::absolute(&o.project).map_err(|_| map_error(ReadError::Unavailable))?;
    let execution =
        resolve_local_memory_directory(&requested, &control.read_control().map_err(map_error)?)
            .map_err(map_error)?;
    let scope = inspect_local_memory_scope(
        &execution,
        &MarkerAccess {
            root: execution.clone(),
        },
        &control,
    )
    .map_err(map_error)?;
    if scope.scope.state != "ready"
        || !scope.scope.ancestry_complete
        || !scope.blocked_paths.is_empty()
    {
        return Err(map_error(ReadError::Unavailable));
    }
    let root = resolved_root(&scope).ok_or_else(|| map_error(ReadError::Unavailable))?;
    if o.history || o.team_event.is_some() || o.resource_ttl.is_some() {
        let result = events::page(root, &std::collections::BTreeMap::new(), &o, &control)?;
        if as_json {
            println!("{}", json!({"ok":true,"result":result}));
        } else if o.history || !result["batch"].is_null() {
            println!("{result}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let access = QueryAccess {
        root: root.to_owned(),
        target: None,
        plans: o.plans.as_ref().map(|p| root.join(p)),
        archive: o.archive,
    };
    let (mut docs, config) =
        read_query_documents(root, o.plans.as_deref(), &access, &control).map_err(map_error)?;
    let read_bytes = docs.values().map(String::len).sum::<usize>();
    if o.handoffs {
        let page = handoffs::page(root, &config, &docs, &o, read_bytes)?;
        if as_json {
            println!("{}", json!({"ok":true,"result":page}));
        } else {
            println!("{}", terminal_text(&page.to_string()));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(path) = &o.file {
        if !docs.contains_key(path) {
            return Err(usage_error("file unavailable in this memory scope"));
        }
        docs.retain(|p, _| p == path);
    }
    if o.mode == "review" {
        let result = review::report(&docs, &config, o.limit, root);
        if o.since.is_some_and(|expected| result["digest"] != expected) {
            return Err(usage_error("memory review changed, request a new preview"));
        }
        println!(
            "{}",
            if as_json {
                json!({"ok":true,"result":result})
            } else {
                result
            }
        );
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(o.mode.as_str(), "events" | "ack") {
        let result = events::page(root, &docs, &o, &control)?;
        if as_json {
            println!("{}", json!({"ok":true,"result":result}));
        } else if !result["batch"].is_null() {
            println!("{result}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if o.mode == "assignment" {
        let result = assignment::assignment(root, &access, &control, &config, o.review.as_deref())?;
        println!(
            "{}",
            if as_json {
                json!({"ok":true,"result":result})
            } else {
                result
            }
        );
        return Ok(ExitCode::SUCCESS);
    }
    if o.mode == "finish" {
        let result = finish::finish(root, &access, &docs, &config, o.review.as_deref(), &control)?;
        println!(
            "{}",
            if as_json {
                json!({"ok":true,"result":result})
            } else {
                result
            }
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut assignment = Value::Null;
    let reservations = if o.coordination || o.terms.is_empty() {
        assignment::observe(root, &control).ok()
    } else {
        None
    };
    let observed_at = o.coordination.then(std::time::SystemTime::now);
    if o.terms.is_empty() {
        let records = reservations
            .as_deref()
            .ok_or_else(|| usage_error("local reservations unavailable"))?;
        let tasks = assignment::tasks(records, o.agent.as_deref().unwrap_or_default());
        if tasks.len() != 1 {
            let response = json!({"ok":true,"result":{"ambiguous":tasks.len()>1,"matches":tasks.len(),"candidates":tasks.iter().take(o.limit).collect::<Vec<_>>()}});
            if response.to_string().len() > o.budget {
                return Err(usage_error("reduce --limit or increase --budget"));
            }
            println!("{response}");
            return Ok(ExitCode::SUCCESS);
        }
        assignment = tasks[0].clone();
        o.terms = assignment["task"].as_str().unwrap_or_default().into();
    }
    let identity = hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let mut context = Value::Null;
    let mut selection_scope = hex::encode(Sha256::digest(
        json!([identity, o.file, o.plans, o.archive, config]).to_string(),
    ));
    if o.mode != "query" {
        let changes = check::git_text(
            root,
            &[
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
            ],
        );
        context = json!({
            "head":check::git_text(root,&["rev-parse","--verify","HEAD"]).map(|s|s.trim().to_owned()),
            "branch":check::git_text(root,&["symbolic-ref","--short","HEAD"]).map(|s|s.trim().to_owned()),
            "dirty":changes.as_ref().map(|s|!s.is_empty()),
            "authority":"evidence only","assignment":assignment
        });
        let coordination = observed_at.map(|now| {
            let git_observed = ["head", "branch", "dirty"]
                .iter()
                .any(|key| !context[*key].is_null());
            let git_time = git_observed.then(observation_millis);
            let (mut evidence, mut view) =
                assignment::summary(reservations.as_deref(), &o.terms, &config, now.into());
            view["git"] = json!({
                "source":"git", "scope":"worktree", "observedAt":git_time, "ageSeconds":null
            });
            if let Some(sender) = &o.mailbox_sender {
                let (identity, mut mailbox) = events::mailbox(root, sender);
                evidence["mailbox"] = identity;
                mailbox["observedAt"] =
                    json!(mailbox["pending"].is_boolean().then(observation_millis));
                mailbox["ageSeconds"] = Value::Null;
                view["mailbox"] = mailbox;
            }
            context["coordination"] = evidence;
            view
        });
        selection_scope = hex::encode(Sha256::digest(
            json!([identity, context, changes, config]).to_string(),
        ));
        // Elapsed time alone must not invalidate a delta or a pagination cursor.
        if let Some(view) = coordination {
            context["coordination"] = view;
        }
    }
    let mut result = select_memory(
        &docs,
        &selection_scope,
        &o.terms,
        o.section.as_deref(),
        o.cursor.as_deref(),
        if context.is_null() {
            o.budget
        } else {
            o.budget.saturating_sub(256).max(1024)
        },
        o.limit,
    )
    .map_err(usage_error)?;
    result["scope"] = json!(identity);
    result["readBytes"] = json!(read_bytes);
    if o.require_complete {
        require_complete_selection(&result)?;
    }
    if !context.is_null() {
        result["worktree"] = context;
        if o.section.is_some() && o.cursor.is_none() {
            let evidence = select_memory(&docs, &identity, &o.terms, None, None, 2048, 5)
                .map_err(usage_error)?;
            result["related"] = evidence["items"].clone();
            if result.to_string().len() + 24 > o.budget {
                result["related"] = Value::Null;
            }
        }
    }
    let mut block_report = None;
    if o.mode != "query" {
        let selection = latest_handoffs(&docs, &o.terms, o.handoff.is_some())?;
        block_report = observed_at.map(|now| selection.block_report(now));
        let latest = selection.records;
        if latest.len() > 1 {
            if o.handoff.is_some() {
                return Err(usage_error("stale or ambiguous handoff"));
            }
            let mut tie = json!({"ambiguous":true,"candidates":[],"omitted":latest.len()});
            let mut remaining = o
                .budget
                .saturating_sub(result.to_string().len() + tie.to_string().len() + 70);
            let mut paths = Vec::new();
            for (path, _) in latest.iter().rev().take(o.limit) {
                let bytes = json!(path).to_string().len() + 1;
                if bytes > remaining {
                    break;
                }
                remaining -= bytes;
                paths.push(path);
            }
            tie["omitted"] = json!(latest.len() - paths.len());
            tie["candidates"] = json!(paths);
            result["latestHandoff"] = tie;
        } else if let Some(&(path, body)) = latest
            .first()
            .filter(|(path, body)| has_publication_tail(path, body))
        {
            let digest = hex::encode(Sha256::digest(json!([identity, path, body]).to_string()));
            let mut last = json!({"path":path,"digest":digest,"ambiguous":false});
            for key in [
                "state",
                "tested",
                "skipped",
                "risks",
                "next",
                "revision",
                "integration",
            ] {
                let prefix = format!("- {key}: ");
                if let Some(value) = body.lines().find_map(|line| line.strip_prefix(&prefix)) {
                    last[key] = json!(value.chars().take(160).collect::<String>());
                }
            }
            if let Some(expected) = &o.handoff {
                if expected != &digest || !body.starts_with("# Handoff v1 ") {
                    return Err(usage_error("stale or ambiguous handoff"));
                }
                let mut revisions = body
                    .lines()
                    .filter_map(|line| line.strip_prefix("- revision: "));
                let revision = revisions.next().unwrap_or_default();
                let head = result["worktree"]["head"].as_str().unwrap_or_default();
                if revisions.next().is_some()
                    || !matches!(revision.len(), 40 | 64)
                    || head.len() != revision.len()
                    || !revision.bytes().all(|b| b.is_ascii_hexdigit())
                    || check::git_text(root, &["merge-base", "--is-ancestor", revision, head])
                        .is_none()
                {
                    return Err(usage_error(
                        "handoff revision unavailable or incompatible with HEAD",
                    ));
                }
                last["revisionInHead"] = json!(true);
                result["latestHandoff"] = last;
            } else if result.to_string().len() + last.to_string().len() + 70 <= o.budget {
                result["latestHandoff"] = last;
            }
        } else if o.handoff.is_some() {
            return Err(usage_error("handoff unavailable"));
        }
    }
    if let Some(since) = o.since {
        let changed = result["digest"] != since;
        result["changed"] = json!(changed);
        if !changed && o.cursor.is_none() {
            result["items"] = json!([]);
            result["latestHandoff"] = Value::Null;
            result["related"] = Value::Null;
        }
    }
    if let Some(action) = o.transfer {
        if result.to_string().len() + 180 > o.budget {
            return Err(usage_error("increase output budget"));
        }
        let request = voktty_control_protocol::ReservationRequest {
            project: root
                .to_str()
                .ok_or_else(|| usage_error("invalid project"))?
                .into(),
            task: o.terms,
            digest: o.handoff.ok_or_else(|| usage_error("missing digest"))?,
            head: result["worktree"]["head"]
                .as_str()
                .unwrap_or_default()
                .into(),
            action,
        };
        let reply = team_request(
            voktty_control_protocol::METHOD_MEMORY_RESERVATION,
            json!(request),
        )?;
        let offer = reply["offer"].as_str().unwrap_or_default();
        let transferred = matches!(request.action, ReservationAction::Accept(_));
        if offer.len() != 64
            || !offer.bytes().all(|b| b.is_ascii_hexdigit())
            || reply["transferred"] != transferred
            || matches!(request.action,ReservationAction::Accept(id) if id!=offer)
        {
            return Err(usage_error("invalid reservation receipt"));
        }
        result["reservationReceipt"] = json!({"offer":offer,"transferred":transferred});
    } else if let Some(action) = o.exchange {
        if result.to_string().len() + 180 > o.budget {
            return Err(usage_error("increase output budget"));
        }
        let params = voktty_control_protocol::HandoffRequest {
            project: root
                .to_str()
                .ok_or_else(|| usage_error("invalid project"))?
                .into(),
            digest: o.handoff.ok_or_else(|| usage_error("missing digest"))?,
            head: result["worktree"]["head"]
                .as_str()
                .unwrap_or_default()
                .into(),
            action,
        };
        result["handoffReceipt"] = exchange_handoff(params)?;
    }
    let response_bytes = result.to_string().len() + 24;
    if response_bytes > o.budget {
        return Err(usage_error("increase output budget"));
    }
    if let Some(path) = handoff_reference(&result["latestHandoff"], &docs) {
        let field = json!({"reference":path});
        if field.to_string().len() <= o.budget - response_bytes {
            result["latestHandoff"]["reference"] = json!(path);
        }
    }
    if let Some(report) = block_report {
        let field = json!({"blockReport":report});
        if result.to_string().len() + field.to_string().len() + 24 <= o.budget {
            result["worktree"]["coordination"]["blockReport"] = report;
        }
    }
    if as_json {
        println!("{}", json!({"ok":true,"result":result}));
    } else {
        println!(
            "{} matches, {} omitted. Digest {}",
            result["matches"],
            result["omitted"],
            result["digest"].as_str().unwrap_or_default()
        );
        if result["changed"] == false {
            println!("Unchanged");
        }
        if result["ambiguous"] == true {
            println!("Multiple sections match. Select a source before acting.");
        }
        if !result["worktree"].is_null() {
            println!("Worktree {}", result["worktree"]);
        }
        if result["latestHandoff"]["ambiguous"] == true {
            println!(
                "Multiple handoffs share the latest UTC minute. Select a source before acting."
            );
            println!("{}", terminal_text(&result["latestHandoff"].to_string()));
        } else if !result["latestHandoff"].is_null() {
            println!(
                "Latest handoff {}",
                terminal_text(&result["latestHandoff"].to_string())
            );
        }
        if !result["handoffReceipt"].is_null() {
            println!("Handoff receipt {}", result["handoffReceipt"]);
        }
        if !result["reservationReceipt"].is_null() {
            println!("Reservation receipt {}", result["reservationReceipt"]);
        }
        for item in result["items"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(result["related"].as_array().into_iter().flatten())
        {
            println!(
                "{}:{}-{}\n{}",
                terminal_text(item["path"].as_str().unwrap_or_default()),
                item["line"],
                item["endLine"],
                terminal_text(item["text"].as_str().unwrap_or_default())
            );
            if item["truncated"] == true {
                println!("[excerpt]");
            }
        }
        if let Some(cursor) = result["cursor"].as_str() {
            println!("Next: --cursor {cursor}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn observation_millis() -> i64 {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).timestamp_millis()
}

fn require_complete_selection(result: &Value) -> Result<(), CliError> {
    let (code, message) = if result["matches"] == 0 {
        ("memory_no_match", "no matches in the selected memory scope")
    } else if result["ambiguous"] == true {
        (
            "memory_ambiguous",
            "multiple sections match, inspect the sources",
        )
    } else if !result["cursor"].is_null()
        || result["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["truncated"] == true))
    {
        (
            "memory_incomplete",
            "increase the budget or limit, or page without --require-complete",
        )
    } else {
        return Ok(());
    };
    Err(CliError::new(code, message, EXIT_REQUEST))
}

fn has_publication_tail(path: &str, body: &str) -> bool {
    let generated = path
        .strip_suffix(".md")
        .and_then(|name| name.rsplit_once('-'))
        .is_some_and(|(_, id)| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        || body.lines().any(|line| line.starts_with("- id: "));
    !generated
        || body.ends_with("\n- integratedAt: unknown\n")
        || body.ends_with("\n- integratedAt: unknown\r\n")
}

#[derive(Default)]
struct HandoffSelection<'a> {
    records: Vec<(&'a str, &'a str)>,
    conflicting_task: bool,
}

impl HandoffSelection<'_> {
    fn block_report(&self, now: std::time::SystemTime) -> Value {
        let [(path, body)] = self.records.as_slice() else {
            return Value::Null;
        };
        if self.conflicting_task
            || !body.starts_with("# Handoff v1 ")
            || !has_publication_tail(path, body)
        {
            return Value::Null;
        }
        let mut states = body
            .lines()
            .filter_map(|line| line.strip_prefix("- state: "));
        let blocked = match (states.next(), states.next()) {
            (Some("blocked"), None) => true,
            (Some("partial" | "delivered"), None) => false,
            _ => return Value::Null,
        };
        let Some(ms) = path
            .strip_prefix(".voktty/continuity/handoffs/")
            .and_then(voktty_workspace_kit::handoff_created_at_ms)
        else {
            return Value::Null;
        };
        let age = now
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| elapsed.checked_sub(Duration::from_millis(ms)))
            .map(|elapsed| elapsed.as_secs());
        json!({"source":path,"reportedBlocked":blocked,"ageSeconds":age})
    }
}

fn task_matches(task: &str, id: &str) -> bool {
    let numbered = task
        .strip_prefix("T-")
        .or_else(|| task.strip_prefix("t-"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    id == task || (numbered && id.eq_ignore_ascii_case(task))
}

fn latest_handoffs<'a>(
    docs: &'a std::collections::BTreeMap<String, String>,
    task: &str,
    verifying: bool,
) -> Result<HandoffSelection<'a>, CliError> {
    let mut latest = HandoffSelection::default();
    let mut minute = None;
    for (path, body) in docs.iter().rev() {
        let Some(time) = path
            .strip_prefix(".voktty/continuity/handoffs/")
            .and_then(voktty_workspace_kit::handoff_created_at_ms)
        else {
            continue;
        };
        // Valid UTC filenames sort by minute before the agent suffix.
        if minute.is_some_and(|newest| time < newest) {
            break;
        }
        let mut tasks = body
            .lines()
            .filter_map(|line| line.strip_prefix("- task: "));
        let Some(first) = tasks.next() else {
            continue;
        };
        let matches = |id: &str| task_matches(task, id);
        if let Some(second) = tasks.next() {
            // A malformed newer record must not revive an older receipt.
            if matches(first) || matches(second) || tasks.any(matches) {
                if verifying {
                    return Err(usage_error("stale or ambiguous handoff"));
                }
                latest.conflicting_task = true;
            }
            continue;
        }
        if matches(first) {
            if verifying && first != task {
                return Err(usage_error("stale or ambiguous handoff"));
            }
            minute = Some(time);
            latest.records.push((path.as_str(), body.as_str()));
        }
    }
    Ok(latest)
}

fn handoff_reference<'a>(
    latest: &Value,
    docs: &'a std::collections::BTreeMap<String, String>,
) -> Option<&'a str> {
    let source = latest["path"].as_str()?;
    let body = docs.get(source)?;
    if latest["ambiguous"] != false || !body.starts_with("# Handoff v1 ") {
        return None;
    }
    let mut references = body
        .lines()
        .filter_map(|line| line.strip_prefix("- references: "));
    let path = references.next()?;
    (references.next().is_none() && path != source && docs.contains_key(path)).then_some(path)
}

fn team_request(method: &str, params: Value) -> Result<Value, CliError> {
    use voktty_control_protocol::{ControlRequest, PROTOCOL_VERSION};
    let caller = crate::current_caller_context();
    if caller.session_id.is_none()
        || caller.agent_token.is_none()
        || std::env::var_os("VOKTTY_CONTROL_ADDR").is_none()
        || std::env::var_os("VOKTTY_CONTROL_TOKEN").is_none()
    {
        return Err(usage_error("this action requires a local team session"));
    }
    let endpoint = crate::load_endpoint()?;
    let request = ControlRequest {
        protocol: PROTOCOL_VERSION,
        id: crate::request_id(),
        token: endpoint.token,
        method: method.into(),
        params,
        caller,
    };
    let response = crate::send_request(&endpoint.address, &request)?;
    if !response.ok {
        return Err(usage_error(
            "team operation unavailable or session no longer eligible",
        ));
    }
    Ok(response.result.unwrap_or_default())
}

fn exchange_handoff(params: voktty_control_protocol::HandoffRequest) -> Result<Value, CliError> {
    use voktty_control_protocol::{HandoffReceipt, METHOD_MEMORY_HANDOFF};
    let receipt: HandoffReceipt =
        serde_json::from_value(team_request(METHOD_MEMORY_HANDOFF, json!(params))?)
            .map_err(|_| usage_error("invalid handoff response"))?;
    let matches_action = match &params.action {
        HandoffAction::Offer(_) => !receipt.accepted,
        HandoffAction::From(_) => true,
        HandoffAction::Accept(id) => receipt.accepted && id == &receipt.offer,
        HandoffAction::Inspect(id) => id == &receipt.offer,
    };
    if !matches_action
        || receipt.offer.len() != 64
        || !receipt.offer.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(usage_error("invalid handoff identifier"));
    }
    Ok(json!(receipt))
}
