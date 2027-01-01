use super::*;
use std::collections::BTreeMap;

pub(super) fn report(
    docs: &BTreeMap<String, String>,
    config: &Value,
    limit: usize,
    root: &std::path::Path,
) -> Value {
    let mut fingerprints = BTreeMap::new();
    let mut latest = BTreeMap::new();
    let mut findings = Vec::new();
    let mut digest = Sha256::new();
    digest.update(Sha256::digest(root.as_os_str().as_encoded_bytes()));
    digest.update(Sha256::digest(config.to_string()));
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
        if !text.starts_with("# Handoff v1 ") || task.trim().is_empty() || agent.trim().is_empty() {
            continue;
        }
        let id = field("id").unwrap_or_default();
        let complete = id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && voktty_workspace_kit::handoff_plan::valid_team_agent_name(agent)
            && name.get(16..) == Some(format!("{agent}-{id}.md").as_str())
            && field("state") == Some("delivered")
            && field("integration") == Some("verified locally")
            && field("risks") == Some("none")
            && field("skipped") == Some("none")
            && has_publication_tail(path, text);
        let (newest, closed) = latest.entry((task, agent)).or_insert((date, complete));
        if date == *newest {
            *closed &= complete;
            continue;
        }
        if !complete || !*closed || u128::from(date) >= cutoff {
            continue;
        }
        if scans >= 16 {
            incomplete = true;
            continue;
        }
        scans += 1;
        if !docs.iter().any(|(source, body)| {
            body.contains(name)
                || (source != path && body.contains(id))
                || (body.contains(task) && {
                    let lower = body.to_lowercase();
                    let active = [
                        "blocked",
                        "waiting",
                        "pending",
                        "partial",
                        "open",
                        "in progress",
                        "bloquead",
                        "en espera",
                        "pendiente",
                        "parcial",
                        "abiert",
                        "en curso",
                    ];
                    active.iter().any(|word| lower.contains(word))
                })
        }) {
            findings.push(json!({"path":path,"action":"review archive","destination":format!(".voktty/archive/{}/{name}",&name[..7])}));
        }
    }
    let options = voktty_workspace_kit::PreservationOptions {
        plans_dir: config["plans"]["dir"].as_str().unwrap_or("plans").into(),
    };
    match voktty_workspace_kit::unlinked_query_plans(docs, &options) {
        Ok(paths) => findings.extend(
            paths
                .into_iter()
                .map(|path| json!({"path":path,"action":"inspect unlinked plan"})),
        ),
        Err(_) => incomplete = true,
    }
    // Crossing the age threshold can change a proposal without a file edit.
    digest.update(json!([incomplete, &findings]).to_string());
    let count = findings.len();
    findings.truncate(limit);
    json!({"preview":true,"incomplete":incomplete,"digest":hex::encode(digest.finalize()),"findings":findings,"total":count,"omitted":count.saturating_sub(limit),"files":docs.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(new_date: &str, state: &str, note: &str) -> bool {
        candidate_with_cut(new_date, state, note, None)
    }

    fn candidate_with_cut(new_date: &str, state: &str, note: &str, cut: Option<&str>) -> bool {
        let mut docs = BTreeMap::new();
        for (date, digit, status) in [("2001-01-01", "a", "delivered"), (new_date, "b", state)] {
            let id = digit.repeat(64);
            docs.insert(
                format!(".voktty/continuity/handoffs/{date}-1200-dev-{id}.md"),
                format!("# Handoff v1 · T-1\n- task: T-1\n- agent: dev\n- id: {id}\n- state: {status}\n- integration: verified locally\n- skipped: none\n- risks: none\n- integratedAt: unknown\n"),
            );
            if cut == Some(digit) {
                let text = docs.last_entry().unwrap().into_mut();
                text.truncate(text.find("- integratedAt:").unwrap());
            }
        }
        docs.insert("plans/TRACKING.md".into(), note.into());
        report(&docs, &json!({}), 10, std::path::Path::new("fixture"))["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["action"] == "review archive")
    }

    #[test]
    fn archive_requires_a_strictly_newer_closed_handoff_and_no_live_references() {
        assert!(candidate("2001-01-02", "delivered", ""));
        assert!(!candidate("2001-01-01", "delivered", ""));
        assert!(!candidate("2001-01-02", "blocked", ""));
        assert!(!candidate("2001-01-02", "delivered", "T-1 en espera"));
        assert!(!candidate("2001-01-02", "delivered", "T-1 BLOQUEADA"));
        let waiting = "## T-1\nWaiting for review";
        assert!(!candidate("2001-01-02", "delivered", waiting));
        assert!(!candidate("2001-01-02", "delivered", &"a".repeat(64)));
    }

    #[test]
    fn truncated_publications_cannot_support_an_archive_proposal() {
        for digit in ["a", "b"] {
            assert!(!candidate_with_cut(
                "2001-01-02",
                "delivered",
                "",
                Some(digit)
            ));
        }
    }

    #[test]
    fn invalid_successor_cannot_replace_the_last_usable_handoff() {
        let mut docs = BTreeMap::new();
        for (day, digit) in [(1, "a"), (2, "c"), (2, "b")] {
            let id = digit.repeat(64);
            let path = format!(".voktty/continuity/handoffs/2001-01-0{day}-1200-dev-{id}.md");
            let recorded = if digit == "b" { "invalid" } else { &id };
            docs.insert(path, format!("# Handoff v1 · T-1\n- task: T-1\n- agent: dev\n- id: {recorded}\n- state: delivered\n- integration: verified locally\n- skipped: none\n- risks: none\n- integratedAt: unknown\n"));
        }
        for _ in 0..2 {
            let result = report(&docs, &json!({}), 10, std::path::Path::new("fixture"));
            assert_eq!(result["total"], 0);
            docs.pop_last();
        }
    }
}
