use super::*;
use std::io::Read;
use voktty_memory_local::coordination::*;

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
    let request: Value =
        serde_json::from_slice(&bytes).map_err(|_| usage_error("expected JSON assignment"))?;
    if bytes.len() > 16384
        || ["role", "limits", "deliverables", "verification", "budget"]
            .iter()
            .any(|key| !request[key].as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return Err(usage_error("invalid assignment fields"));
    }
    let reservation = parse_work_reservation(&request["reservation"].to_string())
        .map_err(|_| usage_error("invalid reservation"))?;
    let policies: Vec<ResourcePolicy> =
        serde_json::from_value(config["policies"]["resources"].clone())
            .map_err(|_| unavailable())?;
    validate_locks(root)?;
    let name = format!(
        "task-{}.lock",
        hex::encode(Sha256::digest(&reservation.task))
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
    existing.sort_by_key(|r| r.reservation.task.clone());
    if existing
        .iter()
        .any(|r| r.reservation.task == reservation.task || r.reservation.owner == reservation.owner)
    {
        return Err(unavailable());
    }
    let mut candidate = SlottedWorkReservation::from(reservation);
    acquire_resource_slots(&existing, &mut candidate, &policies, None)
        .map_err(|_| unavailable())?;
    if policies.iter().any(|policy| {
        policy.min_free_mem_gb.is_some()
            && candidate
                .resource_slots
                .keys()
                .any(|name| name.eq_ignore_ascii_case(&policy.name))
    }) {
        return Err(usage_error(
            "resource requires a free memory observation unavailable to this command",
        ));
    }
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
    Ok(
        json!({"scope":"worktree","branch":branch,"review":digest,"reserved":review.is_some(),"assignment":request,"lock":name,"slots":candidate.resource_slots,"activeReservations":existing.len(),"resources":policies}),
    )
}

pub(super) fn tasks(root: &Path, agent: &str) -> Result<Vec<Value>, CliError> {
    validate_locks(root)?;
    let mut tasks:Vec<_>=list_slotted_reservations(root).map_err(|_|unavailable())?.into_iter().filter(|r|r.reservation.agent==agent).map(|r|json!({"task":r.reservation.task,"updatedAt":r.reservation.updated_at,"slots":r.resource_slots})).collect();
    tasks.sort_by(|a, b| a["task"].as_str().cmp(&b["task"].as_str()));
    Ok(tasks)
}
