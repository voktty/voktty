use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use serde_json::{json, Value};
use std::path::{Component, Path};
use uuid::Uuid;
use voktty_workspace_kit::handoff_plan::valid_team_agent_name;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TeamHistory {
    session_id: String,
    agent_token: String,
    pub(crate) kind: String,
    target: String,
    consumer: String,
}

impl TeamHistory {
    pub(crate) fn authorize<'a>(
        &self,
        project: &str,
        state: &'a ControlState,
        workspace: &'a WorkspaceRegistry,
    ) -> Option<(String, impl Fn() -> bool + 'a)> {
        if self.consumer.trim().is_empty()
            || self.consumer.len() > 256
            || self.consumer.chars().any(char::is_control)
            || !valid_session_id(&self.session_id)
            || !valid_agent_token(&self.agent_token)
        {
            return None;
        }
        let until = match self.kind.as_str() {
            "approval" => "waiting_approval",
            "verdict" => "verdict",
            "messages" => "pending_message",
            "resolved" => "wait_resolved",
            "compaction" => "compacting",
            "test" => "test_finished",
            _ => return None,
        };
        let query = Observation {
            project: project.into(),
            agent: self.target.clone(),
            until: until.into(),
            memory_observation: true,
        };
        query.revision_field()?;
        let caller = CallerContext {
            session_id: Some(self.session_id.clone()),
            agent_token: Some(self.agent_token.clone()),
            pane_id: None,
        };
        let reader = query.reader(&caller, state, workspace)?;
        let scope = voktty_memory_local::LocalMemoryStore::team_event_scope(
            &self.kind,
            Path::new(project),
            None,
            reader.agent_name.as_deref()?,
            &self.target,
            &self.consumer,
        );
        Some((scope, move || {
            query
                .reader(&caller, state, workspace)
                .is_some_and(|live| Arc::ptr_eq(&reader, &live))
        }))
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    project: String,
    agent: String,
    until: String,
    memory_observation: bool,
}

impl Observation {
    fn revision_field(&self) -> Option<&'static str> {
        if !self.memory_observation {
            return None;
        }
        if self.until == "test_finished" {
            let (source, id) = self.agent.split_once(':')?;
            return (self.agent.len() <= 256
                && matches!(source, "package" | "cargo" | "custom")
                && !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b)))
            .then_some("runtimeRevision");
        }
        if !valid_team_agent_name(&self.agent) {
            return None;
        }
        match self.until.as_str() {
            "waiting_approval" => Some("approvalRevision"),
            "verdict" => Some("verdictRevision"),
            "pending_message" => Some("messageRevision"),
            "wait_resolved" | "compacting" => Some("runtimeRevision"),
            _ => None,
        }
    }

    fn reader(
        &self,
        caller: &CallerContext,
        state: &ControlState,
        workspace: &WorkspaceRegistry,
    ) -> Option<Arc<Registration>> {
        let session = caller.session_id.as_ref()?;
        let token = caller.agent_token.as_ref()?;
        let root = Path::new(&self.project);
        if !root.is_absolute()
            || root.components().any(|c| c == Component::ParentDir)
            || !workspace.is_authorized(root)
        {
            return None;
        }
        let registry = state.0.agent_tokens.lock().ok()?;
        let entry = registry.sessions.get(session)?;
        entry.agent_name.as_ref()?;
        if state.0.shutting_down.load(Ordering::Acquire)
            || entry.project.as_ref() != Some(&self.project)
            || !constant_time_eq(entry.token.as_bytes(), token.as_bytes())
            || registry.sessions.values().any(|other| {
                !Arc::ptr_eq(entry, other)
                    && other.project == entry.project
                    && other.agent_name == entry.agent_name
            })
        {
            return None;
        }
        Some(entry.clone())
    }

    fn receipt(&self, reader: &str, field: &str, reply: Value) -> Option<Value> {
        if reply["ok"] != true || reply["reader"] != reader || reply["agent"] != self.agent {
            return None;
        }
        let matched = reply["matched"].as_bool()?;
        let mut result = json!({"ok":true,"reader":reader,"agent":self.agent,"matched":matched});
        if matched {
            let revision = reply[field].as_str()?;
            let id = Uuid::parse_str(revision).ok()?;
            if reply["condition"] != self.until || id.is_nil() || id.to_string() != revision {
                return None;
            }
            if self.until == "waiting_approval" {
                if reply["status"] != self.until {
                    return None;
                }
                result["status"] = json!(self.until);
            }
            result["condition"] = json!(self.until);
            result[field] = json!(revision);
        } else if reply.get(field).is_some() || reply.get("condition").is_some() {
            return None;
        }
        Some(result)
    }
}

pub(in crate::modules::control) fn route(
    mut request: ControlRequest,
    state: &ControlState,
    workspace: &WorkspaceRegistry,
    forward: impl FnOnce(ControlRequest) -> ControlResponse,
) -> ControlResponse {
    let id = std::mem::replace(&mut request.id, Uuid::new_v4().to_string());
    let observe = || {
        let query: Observation = serde_json::from_value(request.params.clone()).ok()?;
        let field = query.revision_field()?;
        let caller = request.caller.clone();
        let reader = query.reader(&caller, state, workspace)?;
        let response = forward(request);
        if !response.ok || !Arc::ptr_eq(&reader, &query.reader(&caller, state, workspace)?) {
            return None;
        }
        query.receipt(reader.agent_name.as_deref()?, field, response.result?)
    };
    match observe() {
        Some(result) => ControlResponse::success(id, result),
        None => ControlResponse::failure(id, "forbidden", "Team observation unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voktty_control_protocol::{METHOD_AGENT_WAIT, PROTOCOL_VERSION};

    fn register(state: &ControlState, request: &ControlRequest) {
        assert!(state.0.agent_tokens.lock().unwrap().register_agent(
            request.caller.session_id.clone().unwrap(),
            request.caller.agent_token.clone().unwrap(),
            Some(request.params["project"].as_str().unwrap().into()),
            Some("reader".into()),
        ));
    }

    fn fixture() -> (
        tempfile::TempDir,
        WorkspaceRegistry,
        ControlState,
        ControlRequest,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let workspace = WorkspaceRegistry::default();
        let root = workspace.authorize(dir.path()).unwrap();
        let state = ControlState::default();
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            method: METHOD_AGENT_WAIT.into(),
            token: String::new(),
            id: "original".into(),
            caller: CallerContext {
                session_id: Some("session".into()),
                agent_token: Some("a".repeat(32)),
                pane_id: None,
            },
            params: json!({"project":root,"agent":"worker","until":"verdict","memoryObservation":true}),
        };
        register(&state, &request);
        (dir, workspace, state, request)
    }

    #[test]
    fn private_history_requires_the_original_unique_reader_and_valid_stream() {
        let (_dir, workspace, state, request) = fixture();
        let project = request.params["project"].as_str().unwrap();
        let mut team = TeamHistory {
            session_id: "session".into(),
            agent_token: "a".repeat(32),
            kind: "verdict".into(),
            target: "worker".into(),
            consumer: "reviewer".into(),
        };
        let (scope, current) = team.authorize(project, &state, &workspace).unwrap();
        assert!(current());
        assert_eq!(
            scope,
            voktty_memory_local::LocalMemoryStore::team_event_scope(
                "verdict",
                Path::new(project),
                None,
                "reader",
                "worker",
                "reviewer"
            )
        );
        register(&state, &request);
        assert!(!current());
        team.consumer = "other".into();
        assert_ne!(
            scope,
            team.authorize(project, &state, &workspace).unwrap().0
        );
        team.kind = "test".into();
        assert!(team.authorize(project, &state, &workspace).is_none());
        team.target = "cargo:test".into();
        assert!(team.authorize(project, &state, &workspace).is_some());
        team.consumer = "x".repeat(257);
        assert!(team.authorize(project, &state, &workspace).is_none());
    }

    #[test]
    fn forwards_only_bounded_receipts_for_the_registered_reader() {
        let (_dir, workspace, state, mut request) = fixture();
        for (signal, field) in [
            ("waiting_approval", "approvalRevision"),
            ("verdict", "verdictRevision"),
            ("pending_message", "messageRevision"),
            ("wait_resolved", "runtimeRevision"),
            ("compacting", "runtimeRevision"),
            ("test_finished", "runtimeRevision"),
        ] {
            request.params["until"] = json!(signal);
            if signal == "test_finished" {
                request.params["agent"] = json!("cargo:test");
            }
            let revision = Uuid::new_v4().to_string();
            let result = route(request.clone(), &state, &workspace, |query| {
                assert_ne!(query.id, request.id);
                assert_eq!(query.caller, request.caller);
                assert_eq!(query.params, request.params);
                ControlResponse::success(
                    query.id,
                    json!({
                        "ok":true,"reader":"reader","agent":query.params["agent"],
                        "matched":true,"condition":signal,"status":signal,
                        (field):revision,"text":"private"
                    }),
                )
            });
            assert_eq!(result.id, request.id);
            let receipt = result.result.unwrap();
            assert_eq!(receipt[field], revision);
            assert!(receipt.get("text").is_none());
        }
    }

    #[test]
    fn denies_unauthorized_or_ambiguous_readers_before_dispatch() {
        let (_dir, workspace, state, request) = fixture();
        let denied = |query, roots: &WorkspaceRegistry| {
            assert!(!route(query, &state, roots, |_| panic!("unexpected dispatch")).ok);
        };
        denied(request.clone(), &WorkspaceRegistry::default());
        let mut wrong = request.clone();
        wrong.caller.agent_token = Some("b".repeat(32));
        denied(wrong, &workspace);
        for (key, value) in [
            ("reader", json!("forged")),
            ("memoryObservation", json!(false)),
            ("until", json!("idle")),
            ("agent", json!("../worker")),
            ("project", json!("remote://host/project")),
        ] {
            let mut wrong = request.clone();
            wrong.params[key] = value;
            denied(wrong, &workspace);
        }
        let mut duplicate = request.clone();
        duplicate.caller.session_id = Some("other".into());
        duplicate.caller.agent_token = Some("f".repeat(32));
        register(&state, &duplicate);
        denied(request, &workspace);
    }

    #[test]
    fn rejects_wrong_reader_and_replacement_even_with_identical_credentials() {
        let (_dir, workspace, state, request) = fixture();
        for (reader, replace, accepted) in [
            ("reader", false, true),
            ("other", false, false),
            ("reader", true, false),
        ] {
            let response = route(request.clone(), &state, &workspace, |query| {
                if replace {
                    register(&state, &query);
                }
                ControlResponse::success(
                    query.id,
                    json!({
                        "ok":true,"reader":reader,"agent":"worker","matched":false
                    }),
                )
            });
            assert_eq!(response.ok, accepted);
        }
    }
}
