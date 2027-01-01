use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use std::path::{Component, Path};

const VALIDITY: Duration = Duration::from_secs(120);

#[cfg(test)]
#[path = "delegation_limits.rs"]
mod limits;

#[cfg(test)]
#[path = "admission_simulation.rs"]
mod admission_simulation;

pub(in crate::modules::control) fn start(
    request: ControlRequest,
    state: &ControlState,
    workspace: &WorkspaceRegistry,
) -> ControlResponse {
    let Ok(params) =
        serde_json::from_value::<voktty_control_protocol::AgentStartParams>(request.params)
    else {
        return ControlResponse::failure(request.id, "invalid_params", "Invalid team start");
    };
    let project = params.project.as_deref().unwrap_or_default();
    let path = Path::new(project);
    let denied = || {
        ControlResponse::failure(
            request.id.clone(),
            "forbidden",
            "Team start requires a unique registered caller and an explicit authorized project",
        )
    };
    if !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
        || !workspace.is_authorized(path)
    {
        return denied();
    }
    let Ok(registry) = state.0.agent_tokens.lock() else {
        return denied();
    };
    if state.0.shutting_down.load(Ordering::Acquire)
        || registry.unique_agent(&request.caller, project).is_none()
    {
        return denied();
    }
    // Review receipts carry no execution authority. No adapter enforces all limits yet.
    ControlResponse::failure(
        request.id,
        "forbidden",
        "Desktop cannot enforce delegation limits. Review the split manually in Team Board.",
    )
}

pub(super) struct Split {
    digest: String,
    id: String,
    issued: Instant,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    session_id: String,
    agent_token: String,
    project: String,
    digest: String,
    action: Action,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Accept,
    Inspect(String),
    Revoke(String),
}

impl Registry {
    fn review_split(&mut self, input: Request, now: Instant) -> Option<String> {
        let session = input.session_id;
        let owner = self.sessions.get(&session)?;
        owner.agent_name.as_ref()?;
        if owner.project.as_ref() != Some(&input.project)
            || !constant_time_eq(owner.token.as_bytes(), input.agent_token.as_bytes())
            || input.digest.len() != 64
            || !input.digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        self.splits.retain(|_, split| {
            now.checked_duration_since(split.issued)
                .is_some_and(|age| age < VALIDITY)
        });
        if !matches!(input.action, Action::Revoke(_))
            && self.sessions.values().any(|other| {
                !Arc::ptr_eq(owner, other)
                    && owner.project == other.project
                    && owner.agent_name == other.agent_name
            })
        {
            return None;
        }
        match input.action {
            Action::Accept => {
                let id = generate_token().ok()?;
                self.splits.insert(
                    session,
                    Split {
                        digest: input.digest,
                        id: id.clone(),
                        issued: now,
                    },
                );
                Some(id)
            }
            Action::Inspect(ref id) | Action::Revoke(ref id) => {
                let split = self.splits.get(&session)?;
                if split.id != *id || split.digest != input.digest {
                    return None;
                }
                if matches!(input.action, Action::Revoke(_)) {
                    self.splits.remove(&session);
                }
                Some(id.clone())
            }
        }
    }
}

#[tauri::command]
pub(crate) fn control_review_split(
    window: tauri::Window,
    state: tauri::State<'_, ControlState>,
    workspace: tauri::State<'_, WorkspaceRegistry>,
    input: Request,
) -> Option<String> {
    let path = Path::new(&input.project);
    if window.label() != "main"
        || !valid_session_id(&input.session_id)
        || !valid_agent_token(&input.agent_token)
        || input.project.len() > 32768
        || !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
        || !workspace.is_authorized(path)
    {
        return None;
    }
    let state = state.inner();
    let mut registry = state.0.agent_tokens.lock().ok()?;
    if state.0.shutting_down.load(Ordering::Acquire) {
        return None;
    }
    registry.review_split(input, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn request(action: Action) -> Request {
        Request {
            session_id: "lead".into(),
            agent_token: "a".repeat(32),
            project: if cfg!(windows) { "C:/kit" } else { "/kit" }.into(),
            digest: "b".repeat(64),
            action,
        }
    }

    fn register(registry: &mut Registry, session: &str, digit: &str) {
        assert!(registry.register_agent(
            session.into(),
            digit.repeat(32),
            Some(request(Action::Accept).project),
            Some("lead".into()),
        ));
    }

    #[test]
    fn expiry_replacement_and_revocation_retire_only_the_matching_review() {
        let mut registry = Registry::default();
        let now = Instant::now();
        register(&mut registry, "lead", "a");
        let first = registry.review_split(request(Action::Accept), now).unwrap();
        let next = registry.review_split(request(Action::Accept), now).unwrap();
        assert!(registry
            .review_split(request(Action::Revoke(first)), now)
            .is_none());
        let inspect = || request(Action::Inspect(next.clone()));
        assert_eq!(registry.review_split(inspect(), now), Some(next.clone()));
        assert!(registry.review_split(inspect(), now + VALIDITY).is_none());
        let id = registry.review_split(request(Action::Accept), now).unwrap();
        assert!(registry
            .review_split(request(Action::Revoke(id)), now)
            .is_some());
        assert!(registry.splits.is_empty());
        registry.review_split(request(Action::Accept), now).unwrap();
        register(&mut registry, "lead", "a");
        assert!(registry.splits.is_empty());
    }

    #[test]
    fn start_never_converts_review_or_caller_claims_into_execution() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = WorkspaceRegistry::default();
        let project = workspace.authorize(dir.path()).unwrap();
        let state = ControlState::default();
        let mut registry = state.0.agent_tokens.lock().unwrap();
        let mut review = request(Action::Accept);
        review.project = project.to_str().unwrap().into();
        assert!(registry.register_agent(
            review.session_id.clone(),
            review.agent_token.clone(),
            Some(review.project.clone()),
            Some("lead".into()),
        ));
        let mut input = ControlRequest {
            protocol: voktty_control_protocol::PROTOCOL_VERSION,
            method: voktty_control_protocol::METHOD_AGENT_START.into(),
            token: String::new(),
            id: "start".into(),
            caller: CallerContext {
                session_id: Some(review.session_id.clone()),
                agent_token: Some(review.agent_token.clone()),
                pane_id: None,
            },
            params: serde_json::json!({"project":project,"agent":"worker","approved":true}),
        };
        let id = registry.review_split(review, Instant::now()).unwrap();
        drop(registry);
        input.params["receipt"] = id.clone().into();
        let rejection = |query, roots: &WorkspaceRegistry| {
            let error = start(query, &state, roots).error.unwrap();
            assert_eq!(error.code, "forbidden");
            error.message
        };
        for mode in ["new", "resume"] {
            input.params["mode"] = mode.into();
            assert!(rejection(input.clone(), &workspace).contains("limits"));
        }
        assert!(rejection(input.clone(), &WorkspaceRegistry::default()).contains("registered"));
        let mut missing = input.clone();
        missing.params["project"] = serde_json::Value::Null;
        assert!(rejection(missing, &workspace).contains("registered"));
        input.caller.agent_token = Some("c".repeat(32));
        assert!(rejection(input, &workspace).contains("registered"));
        assert_eq!(state.0.agent_tokens.lock().unwrap().splits["lead"].id, id);
    }

    #[test]
    fn requires_exact_scope_and_unique_live_identity() {
        let mut registry = Registry::default();
        let now = Instant::now();
        register(&mut registry, "lead", "a");
        let id = registry.review_split(request(Action::Accept), now).unwrap();
        let inspect = || request(Action::Inspect(id.clone()));
        for bad in [
            Request {
                project: "/other".into(),
                ..inspect()
            },
            Request {
                agent_token: "c".repeat(32),
                ..inspect()
            },
            Request {
                digest: "d".repeat(64),
                ..inspect()
            },
            Request {
                digest: "z".repeat(64),
                ..request(Action::Accept)
            },
        ] {
            assert!(registry.review_split(bad, now).is_none());
        }
        register(&mut registry, "copy", "c");
        assert!(registry.review_split(inspect(), now).is_none());
        assert!(registry
            .review_split(request(Action::Accept), now)
            .is_none());
        registry.revoke("copy");
        assert!(registry.review_split(inspect(), now).is_none());
    }
}
