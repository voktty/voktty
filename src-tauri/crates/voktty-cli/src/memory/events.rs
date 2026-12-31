use super::*;
use std::collections::BTreeMap;
use voktty_memory_local::LocalMemoryStore;

fn hash(value: Value) -> String {
    hex::encode(Sha256::digest(value.to_string()))
}

pub(super) fn agent_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Signal {
    Approval,
    Verdict,
    Messages,
    Resolved,
    Compaction,
}

fn team_page(
    signal: Signal,
    root: &Path,
    parent: &Path,
    agent: &str,
    options: &Options,
    control: &DiscoveryControl,
) -> Result<Value, CliError> {
    let (kind, condition, field) = match signal {
        Signal::Approval => ("approval", "waiting_approval", "approvalRevision"),
        Signal::Verdict => ("verdict", "verdict", "verdictRevision"),
        Signal::Messages => ("messages", "pending_message", "messageRevision"),
        Signal::Resolved => ("resolved", "wait_resolved", "runtimeRevision"),
        Signal::Compaction => ("compaction", "compacting", "runtimeRevision"),
    };
    let reply = team_request(
        voktty_control_protocol::METHOD_AGENT_WAIT,
        json!({"project":root,"agent":agent,"until":condition,"memoryObservation":true}),
    )?;
    let invalid = || usage_error("expected a live team observation");
    let reader = reply["reader"]
        .as_str()
        .filter(|s| agent_name(s))
        .ok_or_else(invalid)?;
    if reply["ok"] != true || reply["agent"] != agent {
        return Err(invalid());
    }
    let revision = match (reply["matched"].as_bool(), reply.get(field)) {
        (Some(false), None) if reply.get("condition").is_none() => None,
        (Some(true), Some(Value::String(value)))
            if reply["condition"] == condition
                && (signal != Signal::Approval || reply["status"] == "waiting_approval")
                && uuid::Uuid::parse_str(value)
                    .is_ok_and(|id| id.to_string() == *value && !id.is_nil()) =>
        {
            Some(value)
        }
        _ => return Err(invalid()),
    };
    let phase = control.read_control().map_err(map_error)?;
    let scope = hash(json!([
        format!("{kind}-v1"),
        root,
        options.plans,
        reader,
        agent,
        options.terms
    ]));
    if options.history {
        let mut page = LocalMemoryStore::read_scoped_history(
            parent,
            &scope,
            options.cursor.as_deref(),
            options.limit,
            &phase,
        )
        .map_err(map_error)?;
        page["scope"] = json!(format!("team-{kind}"));
        return Ok(page);
    }
    let store = LocalMemoryStore::create_private(parent, &phase).map_err(map_error)?;
    let mut ids = BTreeMap::new();
    let store_error = |e| map_error(ReadError::Store(e));
    if let Some(value) = revision {
        let id = hash(json!([scope, value]));
        if options.batch.is_none() {
            store
                .record_event_history(&scope, &BTreeMap::from([(id.clone(), kind.into())]))
                .map_err(store_error)?;
        }
        ids.insert(scope.clone(), id);
    }
    let (batch, items) = store
        .team_event_page(&scope, &ids, options.batch.as_deref())
        .map_err(store_error)?;
    let items: Vec<_> = items
        .iter()
        .map(|id| json!({"kind":kind,"source":agent,"id":id}))
        .collect();
    Ok(
        json!({"scope":format!("team-{kind}"),"batch":batch,"items":items,"acknowledged":options.batch.is_some()}),
    )
}

pub(super) fn page(
    root: &Path,
    docs: &BTreeMap<String, String>,
    options: &Options,
    control: &DiscoveryControl,
) -> Result<Value, CliError> {
    let parent = options
        .state
        .as_deref()
        .ok_or_else(|| usage_error("missing --state-dir"))?;
    let parent = std::fs::canonicalize(parent)
        .map_err(|_| usage_error("expected existing private directory"))?;
    if parent.starts_with(root)
        || parent
            .ancestors()
            .any(|p| p.join(".git").try_exists().unwrap_or(true))
        || !parent.to_str().is_some_and(path_policy::writable)
    {
        return Err(usage_error("state must be outside worktrees"));
    }
    if let Some((signal, agent)) = &options.team_event {
        return team_page(*signal, root, &parent, agent, options, control);
    }
    let phase = control.read_control().map_err(map_error)?;
    if options.history {
        return LocalMemoryStore::read_project_history(
            &parent,
            root,
            options.plans.as_deref(),
            options.cursor.as_deref(),
            options.limit,
            &phase,
        )
        .map_err(map_error);
    }
    let scope = LocalMemoryStore::event_scope(root, options.plans.as_deref())
        .map_err(|e| map_error(ReadError::Store(e)))?;
    let store = LocalMemoryStore::create_private(&parent, &phase).map_err(map_error)?;
    let key = hash(json!([root, options.terms, options.plans]));
    let mut ids = BTreeMap::new();
    let mut events = BTreeMap::new();
    let mut history = BTreeMap::new();
    let mut add = |kind: &str, path: &str, text: &str| {
        // Keep v1 delivery fingerprints stable for outstanding consumer receipts.
        let source = hash(json!([key, kind, path]));
        let revision = hex::encode(Sha256::digest(text));
        let delivery = hash(json!([source, revision]));
        let id = hash(json!([scope, kind, path, revision]));
        ids.insert(source, delivery.clone());
        history.insert(id.clone(), kind.to_owned());
        events.insert(delivery, json!({"kind":kind,"source":path,"id":id}));
    };
    for (path, text) in docs {
        let kind = if path.starts_with(".voktty/continuity/handoffs/") {
            "handoff"
        } else if path.ends_with("/TRACKING.md") {
            "tracking"
        } else if path.ends_with("/CHANGELOG.md") {
            "log"
        } else {
            continue;
        };
        add(kind, path, text);
    }
    if let Some(branch) = check::git_text(root, &["symbolic-ref", "--short", "HEAD"]) {
        add("branch", "HEAD", &branch);
    }
    if options.batch.is_none() {
        store
            .record_event_history(&scope, &history)
            .map_err(|e| map_error(ReadError::Store(e)))?;
    }
    let (batch, items) = store
        .event_page(&key, &ids, options.batch.as_deref(), options.limit)
        .map_err(|e| map_error(ReadError::Store(e)))?;
    let items: Vec<_> = items.iter().filter_map(|id| events.get(id)).collect();
    Ok(
        json!({"batch":batch,"items":items,"scope":"worktree","acknowledged":options.batch.is_some()}),
    )
}
