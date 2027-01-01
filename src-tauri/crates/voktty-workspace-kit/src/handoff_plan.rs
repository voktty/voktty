use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

pub const MAX_VERDICT_BYTES: usize = 16 * 1024;

const FIELDS: [&str; 12] = [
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

/// Check the publication format without treating recorded Git evidence as current.
pub fn published_verdict(name: &str, body: &str) -> Option<Value> {
    if !body.ends_with('\n') || body.len() > MAX_VERDICT_BYTES * 3 {
        return None;
    }
    let mut lines = body.lines();
    let title = lines.next()?;
    if !lines.next()?.is_empty() {
        return None;
    }
    let id = lines.next()?.strip_prefix("- id: ")?;
    let mut verdict = json!({});
    for key in FIELDS {
        let value = lines.next()?.strip_prefix(&format!("- {key}: "))?;
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return None;
        }
        verdict[key] = json!(value);
    }
    let branch = lines.next()?.strip_prefix("- branch: ")?;
    let integration = lines.next()?.strip_prefix("- integration: ")?;
    let agent = verdict["agent"].as_str()?;
    let date = verdict["deliveredAt"].as_str()?;
    let task = verdict["task"].as_str()?;
    let milestone = verdict["milestone"].as_str()?;
    if lines.next()? != "- integratedAt: unknown"
        || lines.next().is_some()
        || branch.is_empty()
        || branch.chars().any(char::is_control)
        || !matches!(integration, "verified locally" | "unverified")
        || !matches!(
            verdict["state"].as_str()?,
            "blocked" | "partial" | "delivered"
        )
        || !valid_team_agent_name(agent)
        || date.len() != 15
        || crate::handoff_created_at_ms(name).is_none()
        || name != format!("{date}-{agent}-{id}.md")
        || title != format!("# Handoff v1 · {task} · {milestone}")
        || id != hex::encode(Sha256::digest(verdict.to_string()))
    {
        return None;
    }
    Some(verdict)
}

pub fn valid_team_agent_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandoffAction {
    Preview,
    Publish,
    AlreadyPublished,
}

#[derive(Debug)]
pub struct HandoffPlan {
    pub name: String,
    pub path: String,
    pub text: String,
    pub review: String,
    pub action: HandoffAction,
}

/// Builds a proposal from native observations. The caller owns authorization and publication.
pub fn plan_handoff(
    bytes: &[u8],
    root: &Path,
    config: &Value,
    docs: &BTreeMap<String, String>,
    review: Option<&str>,
    git_text: impl Fn(&[&str]) -> Option<String>,
) -> Result<HandoffPlan, &'static str> {
    if bytes.len() > MAX_VERDICT_BYTES {
        return Err("verdict exceeds 16 KiB");
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "expected JSON verdict on stdin")?;
    if v.as_object().map(|m| m.len()) != Some(FIELDS.len())
        || FIELDS.iter().any(|k| {
            !v[k]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        })
    {
        return Err("expected non-empty single-line verdict fields");
    }
    let field = |k: &str| v[k].as_str().unwrap_or_default();
    let agent = field("agent");
    let date = field("deliveredAt");
    if !valid_team_agent_name(agent)
        || date.len() != 15
        || !matches!(field("state"), "blocked" | "partial" | "delivered")
    {
        return Err("invalid agent, UTC minute or state");
    }
    let id = hex::encode(Sha256::digest(v.to_string()));
    let name = format!("{date}-{agent}-{id}.md");
    if crate::handoff_created_at_ms(&name).is_none() {
        return Err("expected UTC YYYY-MM-DD-HHMM");
    }
    let git = |args: &[&str]| git_text(args).map(|s| s.trim().to_owned());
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
        return Err("invalid base or revision");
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
    let path = format!(".voktty/continuity/handoffs/{name}");
    let mut body = format!(
        "# Handoff v1 · {} · {}\n\n- id: {id}\n",
        field("task"),
        field("milestone")
    );
    for key in FIELDS {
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
    let action = if let Some(old) = docs.get(&path) {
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
            return Err("handoff conflict");
        }
        body = old.clone();
        HandoffAction::AlreadyPublished
    } else if let Some(hash) = review {
        if digest != hash {
            return Err("stale review");
        }
        HandoffAction::Publish
    } else {
        HandoffAction::Preview
    };
    Ok(HandoffPlan {
        name,
        path,
        text: body,
        review: digest,
        action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict() -> Value {
        json!({
            "task":"T-4", "milestone":"H2", "agent":"api_dev-2",
            "deliveredAt":"2026-12-10-1320", "base":"unknown", "revision":"unknown",
            "state":"partial", "tested":"unit", "skipped":"e2e", "risks":"pending",
            "next":"verify", "references":".voktty/plans/task.md"
        })
    }

    #[test]
    fn published_verdict_checks_content_and_the_complete_envelope() {
        let input = verdict();
        let plan = plan_handoff(
            input.to_string().as_bytes(),
            Path::new("repo"),
            &json!({}),
            &BTreeMap::new(),
            None,
            |_| None,
        )
        .unwrap();
        let parse = |text: &str| published_verdict(&plan.name, text);
        assert_eq!(parse(&plan.text), Some(input.clone()));
        assert_eq!(parse(&plan.text.replace('\n', "\r\n")), Some(input));
        for invalid in [
            plan.text.trim_end().to_owned(),
            plan.text.replace("partial", "blocked"),
            plan.text
                .replace("- task: T-4", "- task: T-4\n- task: T-42"),
            plan.text.replace("· H2", "· H3"),
            plan.text.replace("- skipped: e2e", "- skipped: none"),
        ] {
            assert!(parse(&invalid).is_none());
        }
    }

    #[test]
    fn reject_bad_input_before_git() {
        for (key, value) in [
            ("agent", "../worker"),
            ("state", "running"),
            ("deliveredAt", "2026-02-29-1200"),
            ("next", "test\n- state: delivered"),
            ("extra", "ignored"),
            ("tested", &"x".repeat(MAX_VERDICT_BYTES)),
        ] {
            let mut input = verdict();
            input[key] = json!(value);
            assert!(plan_handoff(
                input.to_string().as_bytes(),
                Path::new("repo"),
                &json!({}),
                &BTreeMap::new(),
                None,
                |_| panic!("unexpected Git observation"),
            )
            .is_err());
        }
    }

    #[test]
    fn review_tracks_checkout_and_head_but_retry_keeps_original_evidence() {
        let input = verdict().to_string();
        let plan = |root: &str, head: &str, docs: &BTreeMap<_, _>, review: Option<&str>| {
            plan_handoff(
                input.as_bytes(),
                Path::new(root),
                &json!({}),
                docs,
                review,
                |args| match args {
                    ["rev-parse", "--verify", "HEAD"] => Some(head.into()),
                    ["symbolic-ref", ..] => Some(format!("branch-{head}")),
                    _ => None,
                },
            )
        };
        let mut docs = BTreeMap::new();
        let first = plan("repo", "a", &docs, None).unwrap();
        assert_eq!(first.action, HandoffAction::Preview);
        let review = Some(first.review.as_str());
        assert_eq!(
            plan("repo", "a", &docs, review).unwrap().action,
            HandoffAction::Publish
        );
        assert!(plan("other", "a", &docs, review).is_err());
        assert!(plan("repo", "b", &docs, review).is_err());
        docs.insert(first.path, first.text.clone());
        let retry = plan("repo", "b", &docs, review).unwrap();
        assert_eq!(retry.action, HandoffAction::AlreadyPublished);
        assert_eq!(retry.text, first.text);
    }
}
