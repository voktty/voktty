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

fn approval(
    root: &Path,
    parent: &Path,
    agent: &str,
    options: &Options,
    control: &DiscoveryControl,
) -> Result<Value, CliError> {
    let reply = team_request(
        voktty_control_protocol::METHOD_AGENT_WAIT,
        json!({"project":root,"agent":agent,"until":"waiting_approval","memoryObservation":true}),
    )?;
    let invalid = || usage_error("expected a live team approval observation");
    let reader = reply["reader"]
        .as_str()
        .filter(|s| agent_name(s))
        .ok_or_else(invalid)?;
    if reply["ok"] != true || reply["agent"] != agent {
        return Err(invalid());
    }
    let revision = match (reply["matched"].as_bool(), reply.get("approvalRevision")) {
        (Some(false), None) => None,
        (Some(true), Some(Value::String(value)))
            if reply["condition"] == "waiting_approval"
                && reply["status"] == "waiting_approval"
                && uuid::Uuid::parse_str(value)
                    .is_ok_and(|id| id.to_string() == *value && !id.is_nil()) =>
        {
            Some(value)
        }
        _ => return Err(invalid()),
    };
    let phase = control.read_control().map_err(map_error)?;
    let scope = hash(json!([
        "approval-v1",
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
        page["scope"] = json!("team-approval");
        return Ok(page);
    }
    let store = LocalMemoryStore::create_private(parent, &phase).map_err(map_error)?;
    let mut ids = BTreeMap::new();
    let store_error = |e| map_error(ReadError::Store(e));
    if let Some(value) = revision {
        let id = hash(json!([scope, value]));
        if options.batch.is_none() {
            store
                .record_event_history(&scope, &BTreeMap::from([(id.clone(), "approval".into())]))
                .map_err(store_error)?;
        }
        ids.insert(scope.clone(), id);
    }
    let (batch, items) = store
        .approval_page(&scope, &ids, options.batch.as_deref())
        .map_err(store_error)?;
    let items: Vec<_> = items
        .iter()
        .map(|id| json!({"kind":"approval","source":agent,"id":id}))
        .collect();
    Ok(
        json!({"scope":"team-approval","batch":batch,"items":items,"acknowledged":options.batch.is_some()}),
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
    if let Some(agent) = &options.approval_of {
        return approval(root, &parent, agent, options, control);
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
