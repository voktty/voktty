use super::*;
use voktty_control_protocol::{ReservationAction, ReservationRequest};

pub(in crate::modules::control::handoff) struct Transfer {
    id: String,
    pub(in crate::modules::control::handoff) successor: String,
    task: String,
    digest: String,
    head: String,
    started: Instant,
}

fn execute(
    state: &ControlState,
    registry: &WorkspaceRegistry,
    caller: &CallerContext,
    request: ReservationRequest,
) -> Option<serde_json::Value> {
    let session = caller.session_id.as_deref()?;
    let token = caller.agent_token.as_deref()?;
    if request.task.is_empty()
        || request.task.len() > 512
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
    let started = Instant::now();
    let (owner, successor, source, target, proof) = {
        let entries = state.0.agent_tokens.lock().ok()?;
        let registration = entries.sessions.get(session)?;
        if state.0.shutting_down.load(Ordering::Acquire)
            || !constant_time_eq(registration.token.as_bytes(), token.as_bytes())
            || registration.project.as_ref() != Some(&request.project)
        {
            return None;
        }
        let (owner, successor) = match &request.action {
            ReservationAction::Offer(next) => (session.to_owned(), next.clone()),
            ReservationAction::Accept(id) => {
                let (owner, offer) = entries.transfers.iter().find(|(_, o)| o.id == *id)?;
                if offer.successor != session
                    || offer.task != request.task
                    || offer.digest != request.digest
                    || offer.head != request.head
                    || offer.started.elapsed() >= TTL
                {
                    return None;
                }
                (owner.clone(), session.to_owned())
            }
        };
        let source = entries.sessions.get(&owner)?.clone();
        let target = entries.sessions.get(&successor)?.clone();
        if owner == successor || source.project != target.project {
            return None;
        }
        let proof = entries.holdings.get(&owner)?.clone();
        (owner, successor, source, target, proof)
    };
    let root = Path::new(&request.project);
    let access = Access {
        registry,
        root,
        locks: root.join(".voktty/locks"),
    };
    let control = DiscoveryControl::new(Duration::from_secs(4));
    let publish = control
        .prepare_reservation_transfer(
            root,
            &access,
            &request.task,
            &proof,
            (&successor, target.agent_name.as_deref()?),
        )
        .ok()?;
    let mut entries = state.0.agent_tokens.lock().ok()?;
    if state.0.shutting_down.load(Ordering::Acquire)
        || !Arc::ptr_eq(entries.sessions.get(&owner)?, &source)
        || !Arc::ptr_eq(entries.sessions.get(&successor)?, &target)
        || entries.holdings.get(&owner)? != &proof
    {
        return None;
    }
    match request.action {
        ReservationAction::Offer(_) => {
            let id = generate_token().ok()?;
            entries.transfers.insert(
                owner,
                Transfer {
                    id: id.clone(),
                    successor,
                    task: request.task,
                    digest: request.digest,
                    head: request.head,
                    started,
                },
            );
            Some(serde_json::json!({"offer":id,"transferred":false}))
        }
        ReservationAction::Accept(id) => {
            let offer = entries.transfers.get(&owner)?;
            if offer.id != id || offer.started.elapsed() >= TTL {
                return None;
            }
            let next = publish().ok()?;
            entries.transfers.remove(&owner);
            entries.transfers.remove(&successor);
            entries.holdings.remove(&owner);
            entries.holdings.insert(successor, next);
            Some(serde_json::json!({"offer":id,"transferred":true}))
        }
    }
}

pub(super) fn route(
    request: ControlRequest,
    state: &ControlState,
    registry: &WorkspaceRegistry,
) -> ControlResponse {
    match serde_json::from_value(request.params)
        .ok()
        .and_then(|params| execute(state, registry, &request.caller, params))
    {
        Some(result) => ControlResponse::success(request.id, result),
        None => ControlResponse::failure(
            request.id,
            "forbidden",
            "Reservation or session unavailable",
        ),
    }
}
