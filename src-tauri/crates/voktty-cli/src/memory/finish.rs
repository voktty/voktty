use super::*;
use std::io::Read;

pub(super) struct Publication(pub(super) PathBuf);
impl voktty_memory_local::MemoryWriteAccess for Publication {
    fn allows_create(&self, path: &Path) -> bool {
        path.to_str().is_some_and(path_policy::writable)
            && (path == self.0 || self.allows_remove_staging(path))
    }
    fn allows_remove_staging(&self, path: &Path) -> bool {
        path.parent() == self.0.parent()
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".voktty-stage-"))
    }
}

pub(super) fn finish(
    root: &Path,
    access: &QueryAccess,
    docs: &std::collections::BTreeMap<String, String>,
    config: &Value,
    review: Option<&str>,
    control: &DiscoveryControl,
) -> Result<Value, CliError> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| usage_error("cannot read verdict"))?;
    if bytes.len() > 16384 {
        return Err(usage_error("verdict exceeds 16 KiB"));
    }
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|_| usage_error("expected JSON verdict on stdin"))?;
    let fields = [
        "task",
        "milestone",
        "agent",
        "deliveredAt",
        "base",
        "revision",
        "state",
        "tested",
        "skipped",
        "risks",
        "next",
        "references",
    ];
    if v.as_object().map(|m| m.len()) != Some(fields.len())
        || fields.iter().any(|k| {
            !v[k]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        })
    {
        return Err(usage_error("expected non-empty single-line verdict fields"));
    }
    let field = |k: &str| v[k].as_str().unwrap_or_default();
    let agent = field("agent");
    let date = field("deliveredAt");
    if agent.len() > 48
        || !agent
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || date.len() != 15
        || !matches!(field("state"), "blocked" | "partial" | "delivered")
    {
        return Err(usage_error("invalid agent, UTC minute or state"));
    }
    let git = |args: &[&str]| check::git_text(root, args).map(|s| s.trim().to_owned());
    let branch = git(&["symbolic-ref", "--short", "HEAD"]);
    let head = git(&["rev-parse", "--verify", "HEAD"]);
    let base = field("base");
    let revision = field("revision");
    let valid = |id: &str| {
        matches!(id.len(), 40 | 64)
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && git(&["rev-parse", "--verify", &format!("{id}^{{commit}}")]).as_deref() == Some(id)
    };
    if (base != "unknown" && !valid(base))
        || (revision != "unknown"
            && (!valid(revision)
                || base == "unknown"
                || git(&["merge-base", "--is-ancestor", base, revision]).is_none()))
    {
        return Err(usage_error("invalid base or revision"));
    }
    let primary = format!(
        "refs/heads/{}",
        config["values"]["primary_branch"]
            .as_str()
            .unwrap_or_default()
    );
    let tip = git(&["rev-parse", "--verify", &format!("{primary}^{{commit}}")]);
    let integrated = revision != "unknown"
        && tip
            .as_deref()
            .is_some_and(|sha| git(&["merge-base", "--is-ancestor", revision, sha]).is_some());
    let id = hex::encode(Sha256::digest(v.to_string()));
    let name = format!("{date}-{agent}-{id}.md");
    if voktty_workspace_kit::handoff_created_at_ms(&name).is_none() {
        return Err(usage_error("expected UTC YYYY-MM-DD-HHMM"));
    }
    let path = format!(".voktty/continuity/handoffs/{name}");
    let mut body = format!(
        "# Handoff v1 · {} · {}\n\n- id: {id}\n",
        field("task"),
        field("milestone")
    );
    for key in fields {
        body.push_str(&format!("- {key}: {}\n", field(key)));
    }
    let prefix = body.clone();
    body.push_str(&format!(
        "- branch: {}\n- integration: {}\n- integratedAt: unknown\n",
        branch.as_deref().unwrap_or("unknown"),
        if integrated {
            "verified locally"
        } else {
            "unverified"
        }
    ));
    let digest = hex::encode(Sha256::digest(
        json!([root, config, body, head, tip]).to_string(),
    ));
    let mut published = false;
    if let Some(old) = docs.get(&path) {
        let suffix = old.strip_prefix(&prefix).and_then(|tail| {
            let (branch, rest) = tail.strip_prefix("- branch: ")?.split_once('\n')?;
            (!branch.is_empty() && !branch.chars().any(char::is_control)).then_some(rest)
        });
        if !matches!(
            suffix,
            Some(
                "- integration: verified locally\n- integratedAt: unknown\n"
                    | "- integration: unverified\n- integratedAt: unknown\n"
            )
        ) {
            return Err(usage_error("handoff conflict"));
        }
        published = true;
        body = old.clone();
    } else if let Some(hash) = review {
        if digest != hash {
            return Err(usage_error("stale review"));
        }
        voktty_memory_local::publish_memory_record(
            root,
            &name,
            &body,
            access,
            &Publication(root.join(&path)),
            control,
        )
        .map_err(map_error)?;
        published = true;
    }
    Ok(json!({"path":path,"review":digest,"published":published,"text":body}))
}
