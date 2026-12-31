use super::*;
use std::collections::BTreeMap;
use voktty_memory_local::LocalMemoryStore;

fn hash(value: Value) -> String {
    hex::encode(Sha256::digest(value.to_string()))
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
