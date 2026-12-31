use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use std::path::{Path, PathBuf};
use voktty_control_protocol::{AssignmentReceipt, AssignmentRequest};
use voktty_memory_local::{path_policy, DiscoveryControl, MemoryReadAccess, MemoryWriteAccess};
use voktty_workspace_kit::assignment::AssignmentIdentity;

#[path = "transfer.rs"]
mod transfer;
pub(super) use transfer::Transfer;

const TTL: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub(super) struct Review {
    receipt: String,
    consumed: bool,
    digest: String,
    started: Instant,
}

struct Access<'a> {
    registry: &'a WorkspaceRegistry,
    root: &'a Path,
    locks: PathBuf,
}

impl MemoryReadAccess for Access<'_> {
    fn allows_workspace_root(&self, path: &Path) -> bool {
        path == self.root
            && self.registry.is_authorized(path)
            && path.to_str().is_some_and(path_policy::readable)
    }
    fn allows_metadata(&self, path: &Path) -> bool {
        self.allows_workspace_root(self.root)
            && path.to_str().is_some_and(path_policy::readable)
            && (path == self.root
                || path == self.root.join(".voktty")
                || path == self.root.join(".voktty/kit.json")
                || path == self.locks
                || path.parent() == Some(&self.locks))
    }
    fn allows_read(&self, path: &Path) -> bool {
        self.allows_metadata(path)
            && (path == self.root.join(".voktty/kit.json")
                || (path.parent() == Some(&self.locks)
                    && path.extension().is_some_and(|ext| ext == "lock")))
    }
    fn allows_enumeration(&self, path: &Path) -> bool {
        path == self.locks && self.allows_metadata(path)
    }
}
impl MemoryWriteAccess for Access<'_> {
    fn allows_replace(&self, path: &Path) -> bool {
        self.allows_create(path)
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("task-") && n.ends_with(".lock"))
    }
    fn allows_create(&self, path: &Path) -> bool {
        self.allows_metadata(path)
            && path.to_str().is_some_and(path_policy::writable)
            && (path == self.locks
                || self.allows_remove_staging(path)
                || (path.parent() == Some(&self.locks)
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("task-") && n.ends_with(".lock"))))
    }
    fn allows_remove_staging(&self, path: &Path) -> bool {
        path.parent() == Some(&self.locks)
            && self.allows_metadata(path)
            && path.to_str().is_some_and(path_policy::writable)
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "claims.lock" || n.starts_with(".voktty-stage-"))
    }
}

fn execute(
    state: &ControlState,
    registry: &WorkspaceRegistry,
    caller: &CallerContext,
    request: AssignmentRequest,
) -> Option<AssignmentReceipt> {
    let session = caller.session_id.as_deref()?;
    let token = caller.agent_token.as_deref()?;
    let root = Path::new(&request.project);
    if request.input.len() > 16384
        || request.project.len() > 32768
        || !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let (registration, review) = {
        let mut entries = state.0.agent_tokens.lock().ok()?;
        let registration = entries.sessions.get(session)?.clone();
        if state.0.shutting_down.load(Ordering::Acquire)
            || !constant_time_eq(registration.token.as_bytes(), token.as_bytes())
            || registration.project.as_ref() != Some(&request.project)
        {
            return None;
        }
        let review = if let Some(receipt) = &request.review {
            let previous = entries.reviews.get_mut(session)?;
            if previous.consumed
                || previous.receipt != *receipt
                || previous.started.elapsed() >= TTL
            {
                return None;
            }
            previous.consumed = true;
            Some(previous.clone())
        } else {
            entries.reviews.remove(session);
            None
        };
        (registration, review)
    };
    let access = Access {
        registry,
        root,
        locks: root.join(".voktty/locks"),
    };
    let identity = AssignmentIdentity::Registered {
        agent: registration.agent_name.as_deref()?,
        owner: session,
    };
    let control = DiscoveryControl::new(Duration::from_secs(4));
    let (digest, publish) = control
        .prepare_assignment(
            root,
            &access,
            request.input.as_bytes(),
            identity,
            review.as_ref().map(|r| r.digest.as_str()),
        )
        .ok()?;
    let mut entries = state.0.agent_tokens.lock().ok()?;
    if state.0.shutting_down.load(Ordering::Acquire)
        || !Arc::ptr_eq(entries.sessions.get(session)?, &registration)
        || review.as_ref().is_some_and(|r| {
            r.started.elapsed() >= TTL
                || !entries
                    .reviews
                    .get(session)
                    .is_some_and(|active| active.receipt == r.receipt)
        })
    {
        return None;
    }
    let (slots, proof) = publish().ok()?;
    let reserved = review.is_some();
    let receipt = if let Some(review) = review {
        entries.transfers.remove(session);
        entries.holdings.insert(session.to_owned(), proof);
        review.receipt
    } else {
        let receipt = generate_token().ok()?;
        entries.reviews.insert(
            session.to_owned(),
            Review {
                consumed: false,
                receipt: receipt.clone(),
                digest,
                started: Instant::now(),
            },
        );
        receipt
    };
    Some(AssignmentReceipt {
        slots,
        review: receipt,
        reserved,
    })
}

pub(in crate::modules::control) fn route(
    request: ControlRequest,
    state: &ControlState,
    registry: &WorkspaceRegistry,
) -> ControlResponse {
    if request.method == voktty_control_protocol::METHOD_MEMORY_RESERVATION {
        return transfer::route(request, state, registry);
    }
    match serde_json::from_value(request.params)
        .ok()
        .and_then(|params| execute(state, registry, &request.caller, params))
    {
        Some(result) => ControlResponse::success(request.id, serde_json::json!(result)),
        None => ControlResponse::failure(
            request.id,
            "forbidden",
            "Assignment unavailable or review expired",
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use voktty_memory_local::coordination::AutoClaimsGuard;

    #[test]
    fn only_the_reviewed_registration_can_publish_after_contention() {
        let dir = tempfile::tempdir().unwrap();
        let registry = WorkspaceRegistry::default();
        let root = registry.authorize(dir.path()).unwrap();
        for file in voktty_workspace_kit::render_template(
            json!({"project_name":"Test project","created_at":"2026-11-01"})
                .as_object()
                .unwrap(),
        )
        .unwrap()
        {
            let path = root.join(file.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file.text).unwrap();
        }
        let config_path = root.join(".voktty/kit.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        config["policies"]["resources"] = json!([{"name":"build","slots":1}]);
        fs::write(config_path, config.to_string()).unwrap();
        let project = root.to_str().unwrap();
        let state = ControlState::default();
        let register = || {
            assert!(state.0.agent_tokens.lock().unwrap().register_agent(
                "session".into(),
                "a".repeat(32),
                Some(project.into()),
                Some("dev".into())
            ))
        };
        register();
        let caller = CallerContext {
            session_id: Some("session".into()),
            agent_token: Some("a".repeat(32)),
            pane_id: None,
        };
        let request = |owner: &str, review| {
            AssignmentRequest {
                project: project.into(),
                review,
                input: json!({
                    "role":"dev","limits":"src","deliverables":"patch","budget":"1h","verification":"unit",
                    "reservation":{"agent":"dev","task":"T-42","owner":owner,"paths":["src"],
                        "resources":["build"],"updatedAt":"2026-11-01T13:20:00Z"}
                }).to_string(),
            }
        };
        let run = |review| execute(&state, &registry, &caller, request("session", review));
        assert!(execute(
            &state,
            &WorkspaceRegistry::default(),
            &caller,
            request("session", None)
        )
        .is_none());
        assert!(execute(&state, &registry, &caller, request("other", None)).is_none());
        let first = run(None).unwrap().review;
        let second = run(None).unwrap().review;
        assert!(run(Some(first)).is_none());
        let guard = AutoClaimsGuard::acquire(&root, "other", None).unwrap();
        std::thread::scope(|s| {
            let pending = s.spawn(|| run(Some(second)));
            let start = Instant::now();
            while !state.0.agent_tokens.lock().unwrap().reviews["session"].consumed {
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::yield_now();
            }
            register();
            guard.release().unwrap();
            assert!(pending.join().unwrap().is_none());
        });
        let locks = root.join(".voktty/locks");
        assert!(!locks.join("claims.lock").exists());
        let expired = run(None).unwrap().review;
        state
            .0
            .agent_tokens
            .lock()
            .unwrap()
            .reviews
            .get_mut("session")
            .unwrap()
            .started -= TTL;
        assert!(run(Some(expired)).is_none());
        let review = run(None).unwrap().review;
        assert!(run(Some(review.clone())).unwrap().reserved);
        assert!(run(Some(review)).is_none());
        let records = voktty_memory_local::list_reservations(&root).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].reservation.owner, "session");
        check_transfer(&state, &registry, &caller, project, &records[0].path);
    }

    fn check_transfer(
        state: &ControlState,
        registry: &WorkspaceRegistry,
        caller: &CallerContext,
        project: &str,
        path: &Path,
    ) {
        use voktty_control_protocol::{
            ReservationAction, ReservationRequest, METHOD_MEMORY_RESERVATION, PROTOCOL_VERSION,
        };
        let next = CallerContext {
            session_id: Some("next".into()),
            agent_token: Some("b".repeat(32)),
            pane_id: None,
        };
        let register = || {
            assert!(state.0.agent_tokens.lock().unwrap().register_agent(
                "next".into(),
                "b".repeat(32),
                Some(project.into()),
                Some("dev-2".into())
            ))
        };
        register();
        let send = |caller: &CallerContext, action| {
            route(
                ControlRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "test".into(),
                    method: METHOD_MEMORY_RESERVATION.into(),
                    token: String::new(),
                    caller: caller.clone(),
                    params: json!(ReservationRequest {
                        project: project.into(),
                        task: "T-42".into(),
                        digest: "d".repeat(64),
                        head: "e".repeat(40),
                        action
                    }),
                },
                state,
                registry,
            )
        };
        let offer = || {
            send(caller, ReservationAction::Offer("next".into()))
                .result
                .unwrap()["offer"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let accept = |id: String| send(&next, ReservationAction::Accept(id));
        let original = fs::read_to_string(path).unwrap();
        let replaced = offer();
        register();
        assert!(!accept(replaced).ok);
        let pending_offer = offer();
        let guard = AutoClaimsGuard::acquire(Path::new(project), "other", None).unwrap();
        let successor = state.0.agent_tokens.lock().unwrap().sessions["next"].clone();
        let baseline = Arc::strong_count(&successor);
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| accept(pending_offer.clone()));
            let start = Instant::now();
            // Only the accepting thread can capture this registration while claims are locked.
            while Arc::strong_count(&successor) == baseline {
                assert!(!pending.is_finished() && start.elapsed() < Duration::from_secs(2));
                std::thread::yield_now();
            }
            register();
            guard.release().unwrap();
            assert!(!pending.join().unwrap().ok);
        });
        assert!(!accept(pending_offer).ok);
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert!(!Path::new(project)
            .join(".voktty/locks/claims.lock")
            .exists());
        let stale = offer();
        fs::write(path, format!("{original}\n")).unwrap();
        assert!(!accept(stale).ok);
        assert_eq!(fs::read_to_string(path).unwrap(), format!("{original}\n"));
        fs::write(path, original).unwrap();
        let id = offer();
        assert!(!send(caller, ReservationAction::Accept(id.clone())).ok);
        assert!(accept(id.clone()).ok);
        assert!(!accept(id).ok);
        let record: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(record["agent"], "dev-2");
        assert_eq!(record["owner"], "next");
        assert_eq!(record["resourceSlots"]["build"], 1);
        assert_eq!(record["paths"], json!(["src"]));
        assert!(!send(caller, ReservationAction::Offer("next".into())).ok);
        let guard = AutoClaimsGuard::acquire(Path::new(project), "other", None).unwrap();
        drop(guard);
    }
}
