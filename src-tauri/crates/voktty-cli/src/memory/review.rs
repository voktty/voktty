use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn report(docs: &BTreeMap<String, String>, config: &Value, limit: usize) -> Value {
    let mut fingerprints = BTreeMap::new();
    let mut keep = BTreeSet::new();
    let mut findings = Vec::new();
    let mut digest = Sha256::new();
    digest.update(config.to_string());
    let days = config["archive"]["afterDays"].as_u64().unwrap_or(30);
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .saturating_sub(u128::from(days) * 86400000);
    let mut scans = 0;
    let mut incomplete = false;
    for (path, text) in docs.iter().rev() {
        let hash = hex::encode(Sha256::digest(text));
        digest.update(Sha256::digest(path));
        digest.update(&hash);
        if !text.trim().is_empty() {
            if let Some(other) = fingerprints.insert(hash, path) {
                findings.push(json!({"path":path,"duplicateOf":other,"action":"inspect"}));
            }
        }
        let Some(name) = path.strip_prefix(".voktty/continuity/handoffs/") else {
            continue;
        };
        let Some(date) = voktty_workspace_kit::handoff_created_at_ms(name) else {
            continue;
        };
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("- {key}: ")))
        };
        let (Some(task), Some(agent)) = (field("task"), field("agent")) else {
            continue;
        };
        if !text.starts_with("# Handoff v1 ")
            || keep.insert((task, agent))
            || u128::from(date) >= cutoff
            || field("state") != Some("delivered")
            || field("integration") != Some("verified locally")
            || field("risks") != Some("none")
            || field("skipped") != Some("none")
        {
            continue;
        }
        if scans >= 16 {
            incomplete = true;
            continue;
        }
        scans += 1;
        if !docs.values().any(|body| {
            body.contains(name)
                || body.lines().any(|line| {
                    line.contains(task)
                        && ["blocked", "waiting", "pending"]
                            .iter()
                            .any(|word| line.to_lowercase().contains(word))
                })
        }) {
            findings.push(json!({"path":path,"action":"review archive","destination":format!(".voktty/archive/{}/{name}",&name[..7])}));
        }
    }
    let count = findings.len();
    findings.truncate(limit);
    json!({"preview":true,"incomplete":incomplete,"digest":hex::encode(digest.finalize()),"findings":findings,"total":count,"omitted":count.saturating_sub(limit),"files":docs.len()})
}
