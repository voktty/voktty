use super::*;
use std::io::Read;
use voktty_memory_local::coordination::*;
use voktty_workspace_kit::assignment::{Assignment, AssignmentIdentity, PreparedAssignment};

fn unavailable() -> CliError {
    usage_error("local reservations unavailable or conflicting")
}

fn validate_locks(root: &Path) -> Result<(), CliError> {
    for path in [root.join(".voktty"), root.join(".voktty/locks")] {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_dir() && !meta.is_symlink() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.ends_with("locks") => {
                return Ok(())
            }
            _ => return Err(unavailable()),
        }
    }
    for (i, entry) in root
        .join(".voktty/locks")
        .read_dir()
        .map_err(|_| unavailable())?
        .enumerate()
    {
        let path = entry.map_err(|_| unavailable())?.path();
        let meta = path.symlink_metadata().map_err(|_| unavailable())?;
        if i >= 256
            || !meta.is_file()
            || meta.is_symlink()
            || meta.len() > 65536
            || !path.to_str().is_some_and(path_policy::readable)
        {
            return Err(unavailable());
        }
    }
    Ok(())
}

fn registered_assignment(
    root: &Path,
    bytes: &[u8],
    review: Option<&str>,
) -> Result<Value, CliError> {
    use voktty_control_protocol::{
        AssignmentReceipt, AssignmentRequest, ControlRequest, METHOD_MEMORY_ASSIGNMENT,
        PROTOCOL_VERSION,
    };
    let caller = crate::current_caller_context();
    if caller.session_id.is_none()
        || caller.agent_token.is_none()
        || std::env::var_os("VOKTTY_CONTROL_ADDR").is_none()
        || std::env::var_os("VOKTTY_CONTROL_TOKEN").is_none()
    {
        return Err(usage_error("assignment requires a live local team session"));
    }
    let endpoint = crate::load_endpoint()?;
    let params = AssignmentRequest {
        project: root.to_str().ok_or_else(unavailable)?.into(),
        input: std::str::from_utf8(bytes)
            .map_err(|_| unavailable())?
            .into(),
        review: review.map(str::to_owned),
    };
    let request = ControlRequest {
        protocol: PROTOCOL_VERSION,
        id: crate::request_id(),
        token: endpoint.token,
        method: METHOD_MEMORY_ASSIGNMENT.into(),
        params: json!(params),
        caller,
    };
    let response = crate::send_request(&endpoint.address, &request)?;
    if !response.ok {
        return Err(usage_error("assignment unavailable or team review expired"));
    }
    let receipt: AssignmentReceipt =
        serde_json::from_value(response.result.unwrap_or_default()).map_err(|_| unavailable())?;
    if receipt.review.len() != 64
        || !receipt.review.bytes().all(|b| b.is_ascii_hexdigit())
        || receipt.reserved != review.is_some()
        || review.is_some_and(|id| id != receipt.review)
    {
        return Err(unavailable());
    }
    let assignment: Value = serde_json::from_slice(bytes).map_err(|_| unavailable())?;
    Ok(
        json!({"scope":"worktree","ownerSource":"registered","assignment":assignment,
        "review":receipt.review,"reserved":receipt.reserved,"slots":receipt.slots}),
    )
}

pub(super) fn assignment(
    root: &Path,
    access: &QueryAccess,
    control: &DiscoveryControl,
    config: &Value,
    review: Option<&str>,
) -> Result<Value, CliError> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| usage_error("cannot read assignment"))?;
    let assignment =
        Assignment::parse(&bytes, config, AssignmentIdentity::Declared).map_err(usage_error)?;
    if std::env::var_os("VOKTTY_AGENT_TOKEN").is_some() {
        return registered_assignment(root, &bytes, review);
    }
    validate_locks(root)?;
    let name = format!(
        "task-{}.lock",
        hex::encode(Sha256::digest(assignment.task()))
    );
    let target = root.join(".voktty/locks").join(&name);
    if !target.to_str().is_some_and(path_policy::writable) {
        return Err(unavailable());
    }
    let _guard = if review.is_some() {
        Some(
            AutoClaimsGuard::acquire(root, &uuid::Uuid::new_v4().to_string(), None)
                .map_err(|_| unavailable())?,
        )
    } else {
        None
    };
    validate_locks(root)?;
    let mut existing = list_slotted_reservations(root).map_err(|_| unavailable())?;
    let PreparedAssignment {
        request,
        candidate,
        policies,
    } = assignment.prepare(&mut existing).map_err(usage_error)?;
    let branch = check::git_text(root, &["symbolic-ref", "--short", "HEAD"]);
    let digest = hex::encode(Sha256::digest(
        json!([root, request, existing, candidate, policies, branch]).to_string(),
    ));
    if let Some(hash) = review {
        if digest != hash {
            return Err(usage_error("stale assignment review"));
        }
        let body = serde_json::to_string(&candidate).map_err(|_| unavailable())?;
        voktty_memory_local::publish_memory_record(
            root,
            &name,
            &body,
            &QueryAccess {
                target: Some(target.clone()),
                ..access.clone()
            },
            &finish::Publication(target),
            control,
        )
        .map_err(map_error)?;
    }
    Ok(json!({
        "scope":"worktree", "ownerSource":"declared", "branch":branch,
        "review":digest, "reserved":review.is_some(), "assignment":request,
        "lock":name, "slots":candidate.resource_slots,
        "activeReservations":existing.len(), "resources":policies
    }))
}

struct ReservationAccess<'a>(&'a Path);

impl MemoryReadAccess for ReservationAccess<'_> {
    fn allows_workspace_root(&self, path: &Path) -> bool {
        self.0 == path && path.to_str().is_some_and(path_policy::readable)
    }
    fn allows_metadata(&self, path: &Path) -> bool {
        path == self.0
            || path == self.0.join(".voktty")
            || self.allows_enumeration(path)
            || self.allows_read(path)
    }
    fn allows_enumeration(&self, path: &Path) -> bool {
        path == self.0.join(".voktty/locks")
    }
    fn allows_read(&self, path: &Path) -> bool {
        path.parent().is_some_and(|p| self.allows_enumeration(p))
            && path.extension().is_some_and(|ext| ext == "lock")
            && path.to_str().is_some_and(path_policy::readable)
    }
}

pub(super) fn observe(
    root: &Path,
    control: &DiscoveryControl,
) -> Result<Vec<SlottedWorkReservation>, ReadError> {
    control.read_reservations(root, &ReservationAccess(root))
}

pub(super) fn tasks(records: &[SlottedWorkReservation], agent: &str) -> Vec<Value> {
    records.iter().filter(|r| r.reservation.agent == agent)
        .map(|r| json!({"task":r.reservation.task,"updatedAt":r.reservation.updated_at,"slots":r.resource_slots}))
        .collect()
}

pub(super) fn summary(
    records: Option<&[SlottedWorkReservation]>,
    task: &str,
    config: &Value,
) -> Value {
    let unknown = || json!({"scope":"worktree","source":".voktty/locks","observed":false});
    let Some(records) = records else {
        return unknown();
    };
    let mut paths = 0;
    for r in records {
        paths += r.reservation.paths.len();
        if paths > 256
            || r.reservation.paths.iter().any(|p| {
                p.len() > 512
                    || p.starts_with(['/', '\\'])
                    || p.contains(':')
                    || !path_policy::readable(p)
            })
        {
            return unknown();
        }
    }
    let matches: Vec<_> = records
        .iter()
        .filter(|r| r.reservation.task == task)
        .collect();
    let mut conflicts = std::collections::BTreeSet::new();
    for current in &matches {
        for other in records {
            if other.reservation.owner == current.reservation.owner {
                continue;
            }
            for path in &current.reservation.paths {
                if other
                    .reservation
                    .paths
                    .iter()
                    .any(|p| paths_overlap(path, p))
                {
                    conflicts.insert(path);
                }
            }
        }
    }
    let resources = config["policies"]["resources"].as_array().into_iter().flatten().take(8)
        .map(|policy| {
            let name = policy["name"].as_str().unwrap_or_default();
            let occupied: std::collections::BTreeSet<_> = records.iter()
                .flat_map(|r| r.resource_slots.iter())
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, slot)| slot).collect();
            json!({"resource":name,"capacity":policy["slots"],"observedSlots":occupied,"available":null})
        }).collect::<Vec<_>>();
    let claims = matches
        .iter()
        .take(4)
        .map(|r| {
            json!({
                "agent":r.reservation.agent,"updatedAt":r.reservation.updated_at,
                "paths":r.reservation.paths.len(),"slots":r.resource_slots
            })
        })
        .collect::<Vec<_>>();
    let digest = hex::encode(Sha256::digest(
        serde_json::to_vec(records).unwrap_or_default(),
    ));
    json!({"scope":"worktree","source":".voktty/locks","observed":true,"digest":digest,
        "total":records.len(),"matches":matches.len(),"claims":claims,
        "conflicts":conflicts.iter().take(8).collect::<Vec<_>>(),"conflictCount":conflicts.len(),
        "resources":resources,"resourceCount":config["policies"]["resources"].as_array().map(Vec::len)})
}
