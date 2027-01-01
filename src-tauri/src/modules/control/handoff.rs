use super::{
    constant_time_eq, generate_token, valid_agent_token, valid_session_id, ControlRequest,
    ControlResponse, ControlState, MAX_AGENT_TOKENS,
};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use voktty_control_protocol::{CallerContext, HandoffAction, HandoffReceipt, HandoffRequest};

#[path = "observation.rs"]
pub(super) mod observation;

#[path = "delegation.rs"]
pub(crate) mod delegation;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "assignment.rs"]
pub(super) mod assignment;

const LIFETIME: Duration = Duration::from_secs(600);

struct Registration {
    token: String,
    project: Option<String>,
    agent_name: Option<String>,
}

struct Offer {
    id: String,
    successor: String,
    digest: String,
    head: String,
    issued: Instant,
    accepted: bool,
}

#[derive(Default)]
pub(super) struct Registry {
    sessions: HashMap<String, Arc<Registration>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    reviews: HashMap<String, assignment::Review>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    holdings: HashMap<String, String>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    transfers: HashMap<String, assignment::Transfer>,
    offers: HashMap<String, Offer>,
    splits: HashMap<String, delegation::Split>,
}

impl Registry {
    fn unique_agent(&self, caller: &CallerContext, project: &str) -> Option<&Arc<Registration>> {
        let entry = self.sessions.get(caller.session_id.as_ref()?)?;
        let token = caller.agent_token.as_ref()?;
        entry.agent_name.as_ref()?;
        if entry.project.as_deref() != Some(project)
            || !constant_time_eq(entry.token.as_bytes(), token.as_bytes())
            || self.sessions.values().any(|other| {
                !Arc::ptr_eq(entry, other)
                    && other.project == entry.project
                    && other.agent_name == entry.agent_name
            })
        {
            return None;
        }
        Some(entry)
    }

    pub(super) fn token(&self, session: &str) -> Option<String> {
        self.sessions.get(session).map(|entry| entry.token.clone())
    }

    pub(super) fn register(
        &mut self,
        session: String,
        token: String,
        project: Option<String>,
    ) -> bool {
        self.register_agent(session, token, project, None)
    }

    pub(super) fn register_agent(
        &mut self,
        session: String,
        token: String,
        project: Option<String>,
        agent_name: Option<String>,
    ) -> bool {
        if !valid_session_id(&session)
            || !valid_agent_token(&token)
            || agent_name.as_ref().is_some_and(|name| {
                project.is_none()
                    || !voktty_workspace_kit::handoff_plan::valid_team_agent_name(name)
            })
            || (self.sessions.len() >= MAX_AGENT_TOKENS && !self.sessions.contains_key(&session))
            || project.as_ref().is_some_and(|path| {
                path.len() > 32768
                    || path.chars().any(char::is_control)
                    || !std::path::Path::new(path).is_absolute()
            })
            || self.sessions.iter().any(|(id, entry)| {
                (project.is_some() || entry.project.is_some())
                    && entry.token == token
                    && (id != &session
                        || entry.project != project
                        || entry.agent_name != agent_name)
            })
        {
            return false;
        }
        self.revoke(&session);
        if agent_name.is_some() {
            self.splits.retain(|id, _| {
                self.sessions
                    .get(id)
                    .is_some_and(|owner| owner.project != project || owner.agent_name != agent_name)
            });
        }
        self.sessions.insert(
            session,
            Arc::new(Registration {
                token,
                project,
                agent_name,
            }),
        );
        true
    }

    pub(super) fn revoke(&mut self, session: &str) {
        self.sessions.remove(session);
        self.splits.remove(session);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.reviews.remove(session);
            self.holdings.remove(session);
            self.transfers
                .retain(|owner, offer| owner != session && offer.successor != session);
        }
        self.offers
            .retain(|owner, offer| owner != session && offer.successor != session);
    }

    fn apply(
        &mut self,
        caller: &CallerContext,
        request: HandoffRequest,
        now: Instant,
    ) -> Option<HandoffReceipt> {
        let session = caller.session_id.as_ref()?;
        let registration = self.sessions.get(session)?;
        let token = caller.agent_token.as_ref()?;
        if !constant_time_eq(registration.token.as_bytes(), token.as_bytes())
            || registration.project.as_ref() != Some(&request.project)
            || request.digest.len() != 64
            || !matches!(request.head.len(), 40 | 64)
            || !request
                .digest
                .bytes()
                .chain(request.head.bytes())
                .all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        self.offers.retain(|_, offer| {
            now.checked_duration_since(offer.issued)
                .is_some_and(|age| age < LIFETIME)
        });
        let offer = match request.action {
            HandoffAction::Offer(successor) => {
                if successor == *session
                    || self.sessions.get(&successor)?.project != registration.project
                {
                    return None;
                }
                let id = generate_token().ok()?;
                self.offers.insert(
                    session.clone(),
                    Offer {
                        id: id.clone(),
                        successor,
                        digest: request.digest,
                        head: request.head,
                        issued: now,
                        accepted: false,
                    },
                );
                return Some(HandoffReceipt {
                    offer: id,
                    accepted: false,
                });
            }
            HandoffAction::From(sender) => self.offers.get_mut(&sender).filter(|offer| {
                offer.successor == *session
                    && offer.digest == request.digest
                    && offer.head == request.head
            })?,
            HandoffAction::Accept(id) => {
                let offer = self.offers.values_mut().find(|offer| {
                    offer.id == id
                        && offer.successor == *session
                        && offer.digest == request.digest
                        && offer.head == request.head
                })?;
                offer.accepted = true;
                offer
            }
            HandoffAction::Inspect(id) => self.offers.get_mut(session).filter(|offer| {
                offer.id == id && offer.digest == request.digest && offer.head == request.head
            })?,
        };
        Some(HandoffReceipt {
            offer: offer.id.clone(),
            accepted: offer.accepted,
        })
    }
}

pub(super) fn route(request: ControlRequest, state: &ControlState) -> ControlResponse {
    let result = serde_json::from_value(request.params)
        .ok()
        .and_then(|params| {
            let mut registry = state.0.agent_tokens.lock().ok()?;
            if state.0.shutting_down.load(Ordering::Acquire) {
                return None;
            }
            registry.apply(&request.caller, params, Instant::now())
        });
    match result {
        Some(receipt) => ControlResponse::success(request.id, serde_json::json!(receipt)),
        None => ControlResponse::failure(request.id, "forbidden", "Unavailable handoff or session"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(name: &str, digit: &str) -> CallerContext {
        CallerContext {
            session_id: Some(name.into()),
            agent_token: Some(digit.repeat(32)),
            pane_id: None,
        }
    }

    fn request(action: HandoffAction) -> HandoffRequest {
        HandoffRequest {
            project: if cfg!(windows) { "C:/kit" } else { "/kit" }.into(),
            digest: "d".repeat(64),
            head: "e".repeat(40),
            action,
        }
    }

    #[test]
    fn scoped_tokens_cannot_change_or_drop_the_registered_agent() {
        let mut registry = Registry::default();
        let project = Some(request(HandoffAction::Offer("next".into())).project);
        let mut register = |project, name: Option<&str>| {
            registry.register_agent(
                "next".into(),
                "b".repeat(32),
                project,
                name.map(str::to_owned),
            )
        };
        assert!(!register(None, Some("dev-2")));
        for invalid in ["", "../dev", "dev\n", &"x".repeat(129)] {
            assert!(!register(project.clone(), Some(invalid)));
        }
        assert!(register(project.clone(), Some("dev_1-2")));
        assert!(!register(project.clone(), Some("dev_1")));
        assert!(!register(project, None));
        assert_eq!(
            registry.sessions["next"].agent_name.as_deref(),
            Some("dev_1-2")
        );
    }

    #[test]
    fn only_the_bound_successor_can_confirm_the_original_observation() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let owner = caller("owner", "a");
        let next = caller("next", "b");
        let offer = request(HandoffAction::Offer("next".into()));
        for (session, token) in [("owner", "a"), ("next", "b"), ("other", "c")] {
            assert!(registry.register(
                session.into(),
                token.repeat(32),
                Some(offer.project.clone())
            ));
        }
        let receipt = registry.apply(&owner, offer.clone(), now).unwrap();
        assert!(!receipt.accepted);
        let accept = request(HandoffAction::Accept(receipt.offer.clone()));
        let lookup = request(HandoffAction::From("owner".into()));
        let found = registry.apply(&next, lookup.clone(), now).unwrap();
        assert_eq!(found.offer, receipt.offer);
        assert!(!found.accepted);
        let inspect = request(HandoffAction::Inspect(receipt.offer.clone()));
        for invalid in [&owner, &caller("next", "a"), &caller("other", "c")] {
            assert!(registry.apply(invalid, lookup.clone(), now).is_none());
            assert!(registry.apply(invalid, accept.clone(), now).is_none());
        }
        let mut stale = accept.clone();
        stale.head = "f".repeat(40);
        assert!(registry.apply(&next, stale, now).is_none());
        let mut changed = accept.clone();
        changed.digest = "0".repeat(64);
        assert!(registry.apply(&next, changed, now).is_none());
        assert!(
            !registry
                .apply(&owner, inspect.clone(), now)
                .unwrap()
                .accepted
        );
        assert!(registry.apply(&next, accept.clone(), now).unwrap().accepted);
        assert!(
            registry
                .apply(&owner, inspect.clone(), now)
                .unwrap()
                .accepted
        );
        assert!(registry.apply(&next, inspect.clone(), now).is_none());
        assert!(registry.apply(&owner, inspect, now + LIFETIME).is_none());
        assert!(registry.apply(&next, accept, now + LIFETIME).is_none());
    }

    #[test]
    fn replacing_either_registration_retires_confirmed_handoffs() {
        use voktty_control_protocol::{METHOD_MEMORY_HANDOFF, PROTOCOL_VERSION};

        for replaced in ["owner", "next"] {
            let state = ControlState::default();
            let offer = request(HandoffAction::Offer("next".into()));
            let register = |name: &str, digit: &str| {
                assert!(state.0.agent_tokens.lock().unwrap().register(
                    name.into(),
                    digit.repeat(32),
                    Some(offer.project.clone()),
                ));
            };
            let send = |caller, params| {
                route(
                    ControlRequest {
                        protocol: PROTOCOL_VERSION,
                        id: "test".into(),
                        token: String::new(),
                        method: METHOD_MEMORY_HANDOFF.into(),
                        params,
                        caller,
                    },
                    &state,
                )
            };
            register("owner", "a");
            register("next", "b");
            let owner = caller("owner", "a");
            let next = caller("next", "b");
            let receipt: HandoffReceipt = serde_json::from_value(
                send(owner.clone(), serde_json::json!(offer))
                    .result
                    .unwrap(),
            )
            .unwrap();
            let accept = serde_json::json!(request(HandoffAction::Accept(receipt.offer.clone())));
            let inspect = serde_json::json!(request(HandoffAction::Inspect(receipt.offer.clone())));
            let lookup = serde_json::json!(request(HandoffAction::From("owner".into())));
            for (who, params) in [(&next, &accept), (&owner, &inspect), (&next, &lookup)] {
                let result = send(who.clone(), params.clone()).result.unwrap();
                assert_eq!(result["accepted"], true);
                assert_eq!(result["offer"], receipt.offer);
            }

            let mut transfer = inspect.clone();
            transfer["action"] = serde_json::json!({"transfer": receipt.offer});
            let denied = |who, params| {
                let response = send(who, params);
                assert!(!response.ok && response.result.is_none());
                assert_eq!(response.error.unwrap().code, "forbidden");
            };
            denied(owner.clone(), transfer.clone());
            let original = if replaced == "owner" { "a" } else { "b" };
            for token in ["c", original] {
                register(replaced, token);
                let owner = caller("owner", if replaced == "owner" { token } else { "a" });
                let next = caller("next", if replaced == "next" { token } else { "b" });
                denied(owner.clone(), inspect.clone());
                denied(owner, transfer.clone());
                denied(next.clone(), lookup.clone());
                denied(next, accept.clone());
            }
        }
    }

    #[test]
    fn replacement_and_revocation_retire_offers_even_when_a_session_id_returns() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let offer = request(HandoffAction::Offer("next".into()));
        let project = Some(offer.project.clone());
        let owner = caller("owner", "a");
        assert!(registry.register("owner".into(), "a".repeat(32), project.clone()));
        assert!(registry.register("next".into(), "b".repeat(32), None));
        assert!(registry.apply(&owner, offer.clone(), now).is_none());
        registry.revoke("next");
        assert!(registry.register(
            "next".into(),
            "b".repeat(32),
            Some(format!("{}/other", offer.project))
        ));
        assert!(registry.apply(&owner, offer.clone(), now).is_none());
        registry.revoke("next");
        assert!(registry.register("next".into(), "b".repeat(32), project.clone()));
        let id = registry.apply(&owner, offer.clone(), now).unwrap().offer;
        assert!(registry.register("next".into(), "c".repeat(32), project.clone()));
        let next = caller("next", "c");
        assert!(registry
            .apply(&next, request(HandoffAction::Accept(id)), now)
            .is_none());
        let id = registry.apply(&owner, offer, now).unwrap().offer;
        registry.revoke("owner");
        assert!(registry.register("owner".into(), "a".repeat(32), project));
        assert!(registry
            .apply(&next, request(HandoffAction::Accept(id)), now)
            .is_none());
    }
}
