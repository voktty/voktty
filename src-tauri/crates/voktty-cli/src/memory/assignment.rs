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
    let fields = ["role", "limits", "deliverables", "verification", "budget"];
    if bytes.len() > 16384
        || request.as_object().map(|m| m.len()) != Some(fields.len() + 1)
        || fields
            .iter()
            .any(|key| !request[key].as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return Err(usage_error("invalid assignment fields"));
    }
    let reservation = parse_work_reservation(&request["reservation"].to_string())
        .map_err(|_| usage_error("invalid reservation"))?;
    if request["reservation"] != serde_json::to_value(&reservation).map_err(|_| unavailable())? {
        return Err(usage_error("unexpected reservation fields"));
    }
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
