use super::*;
use std::collections::BTreeMap;
use voktty_workspace_kit::{handoff_created_at_ms, handoff_plan::published_verdict};

struct Source<'a> {
    path: &'a str,
    name: &'a str,
    body: &'a str,
    minute: u64,
    id: Option<&'a str>,
}

pub(super) fn page(
    root: &Path,
    config: &Value,
    docs: &BTreeMap<String, String>,
    options: &Options,
    read_bytes: usize,
) -> Result<Value, CliError> {
    let scope = hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let mut revision = Sha256::new();
    revision
        .update(json!(["handoffs-v1", scope, options.terms, options.plans, config]).to_string());
    let mut sources = Vec::new();
    let mut minutes = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for (path, body) in docs.iter().rev() {
        let Some(name) = path.strip_prefix(".voktty/continuity/handoffs/") else {
            continue;
        };
        let Some(minute) = handoff_created_at_ms(name) else {
            continue;
        };
        let Some(title) = body
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("# Handoff v1 · "))
        else {
            continue;
        };
        revision.update(Sha256::digest(path));
        revision.update(Sha256::digest(body));
        let mut declared = false;
        let mut matches = false;
        let mut id = None;
        for line in body
            .lines()
            .skip(1)
            .take_while(|s| s.is_empty() || s.starts_with("- "))
        {
            if let Some(task) = line.strip_prefix("- task: ") {
                declared = true;
                matches |= task_matches(&options.terms, task);
            }
            if let Some(value) = line.strip_prefix("- id: ") {
                if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    *ids.entry(value).or_insert(0usize) += 1;
                    id = Some(value);
                }
            }
        }
        // A cut publication may contain only the title. Task names can contain the separator.
        if !declared {
            matches = title.split_once(" · ").is_some_and(|(task, rest)| {
                !rest.contains(" · ") && task_matches(&options.terms, task)
            });
        }
        if matches {
            *minutes.entry(minute).or_insert(0usize) += 1;
            sources.push(Source {
                path,
                name,
                body,
                minute,
                id,
            });
        }
    }
    let digest = hex::encode(revision.finalize());
    let skip = match options.cursor.as_deref() {
        None => 0,
        Some(cursor) => cursor
            .split_once(':')
            .filter(|(hash, _)| *hash == digest)
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .filter(|&n| n > 0 && n < sources.len())
            .ok_or_else(|| usage_error("stale or invalid handoff cursor"))?,
    };
    let mut conflicts = 0;
    let mut items = Vec::new();
    let mut remaining = options.budget - 480;
    let mut full = false;
    for (index, source) in sources.iter().enumerate() {
        let duplicate = source.id.is_some_and(|id| ids[id] > 1);
        let verdict = published_verdict(source.name, source.body);
        let invalid = verdict.is_none();
        if invalid || duplicate {
            conflicts += 1;
        }
        if index < skip || full || items.len() == options.limit {
            continue;
        }
        let mut item = json!({
            "path":source.path, "minuteMs":source.minute, "id":source.id,
            "tied":minutes[&source.minute] > 1, "duplicateId":duplicate,
            "invalid":invalid, "digest":hex::encode(Sha256::digest(source.body))
        });
        if let Some(v) = verdict.filter(|_| !duplicate) {
            item["state"] = v["state"].clone();
            item["agent"] = v["agent"].clone();
        }
        let bytes = item.to_string().len() + 1;
        if bytes > remaining {
            full = true;
            continue;
        }
        remaining -= bytes;
        items.push(item);
    }
    if items.is_empty() && !sources.is_empty() {
        return Err(usage_error("increase output budget for handoff record"));
    }
    let next = skip + items.len();
    let total = sources.len();
    let page = json!({
        "schema":1,"scope":scope,"digest":digest,"readBytes":read_bytes,
        "matches":total,"conflicts":conflicts,"omitted":total-next,
        "cursor":(next < total).then(||format!("{digest}:{next}")),"items":items
    });
    if page.to_string().len() + 24 > options.budget {
        return Err(usage_error("increase output budget"));
    }
    Ok(page)
}
