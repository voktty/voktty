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

fn with_work_order(mut result: Value) -> Value {
    let input = &result["assignment"];
    let reservation = &input["reservation"];
    let order = json!({
        "task":reservation["task"], "agent":reservation["agent"], "role":input["role"],
        "limits":input["limits"], "deliverables":input["deliverables"],
        "budget":input["budget"], "verification":input["verification"],
        "paths":reservation["paths"], "resources":reservation["resources"],
        "slots":result["slots"], "reserved":result["reserved"],
        "scope":result["scope"], "ownerSource":result["ownerSource"]
    });
    result["workOrder"] = if order.to_string().len() <= 3 * 1024 {
        order
    } else {
        Value::Null
    };
    result
}

fn registered_assignment(
    root: &Path,
    bytes: &[u8],
    review: Option<&str>,
) -> Result<Value, CliError> {
    use voktty_control_protocol::{AssignmentReceipt, AssignmentRequest, METHOD_MEMORY_ASSIGNMENT};
    let params = AssignmentRequest {
        project: root.to_str().ok_or_else(unavailable)?.into(),
        input: std::str::from_utf8(bytes)
            .map_err(|_| unavailable())?
            .into(),
        review: review.map(str::to_owned),
    };
    let receipt: AssignmentReceipt =
        serde_json::from_value(team_request(METHOD_MEMORY_ASSIGNMENT, json!(params))?)
            .map_err(|_| unavailable())?;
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
        return registered_assignment(root, &bytes, review).map(with_work_order);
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
    Ok(with_work_order(json!({
        "scope":"worktree", "ownerSource":"declared", "branch":branch,
        "review":digest, "reserved":review.is_some(), "assignment":request,
        "lock":name, "slots":candidate.resource_slots,
        "activeReservations":existing.len(), "resources":policies
    })))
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

fn age_seconds(updated: &str, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    let updated = chrono::DateTime::parse_from_rfc3339(updated).ok()?;
    (updated <= now).then(|| now.signed_duration_since(updated).num_seconds())
}

fn oldest_age<'a>(
    times: impl Iterator<Item = &'a str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<i64> {
    let mut oldest = None;
    for time in times {
        oldest = oldest.max(Some(age_seconds(time, now)?));
    }
    oldest
}

pub(super) fn summary(
    records: Option<&[SlottedWorkReservation]>,
    task: &str,
    config: &Value,
    now: chrono::DateTime<chrono::Utc>,
) -> (Value, Value) {
    let unknown = || {
        let evidence = json!({"scope":"worktree","source":".voktty/locks","observed":false});
        (evidence.clone(), evidence)
    };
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
    let mut conflict_times = std::collections::BTreeSet::new();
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
                    conflict_times.insert(current.reservation.updated_at.as_str());
                    conflict_times.insert(other.reservation.updated_at.as_str());
                }
            }
        }
    }
    let policies = config["policies"]["resources"].as_array();
    let mut resources = Vec::new();
    let mut resource_claims = Vec::new();
    for policy in policies.into_iter().flatten().take(8) {
        let name = policy["name"].as_str().unwrap_or_default();
        let capacity = policy["slots"].as_u64().unwrap_or_default();
        let mut occupied = std::collections::BTreeSet::new();
        let mut times = Vec::new();
        for record in records {
            let Some(claim) = record.resource_claim(name) else {
                continue;
            };
            times.push(record.reservation.updated_at.as_str());
            if let Some(slot) = claim.filter(|slot| (1..=capacity).contains(&u64::from(*slot))) {
                occupied.insert(slot);
            }
        }
        resources.push(json!({
            "resource":name,"capacity":policy["slots"],"observedSlots":occupied,"available":null
        }));
        resource_claims.push((times.len(), oldest_age(times.into_iter(), now)));
    }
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
    let evidence = json!({"scope":"worktree","source":".voktty/locks","observed":true,"digest":digest,
        "total":records.len(),"matches":matches.len(),"claims":claims,
        "conflicts":conflicts.iter().take(8).collect::<Vec<_>>(),"conflictCount":conflicts.len(),
        "resources":resources,"resourceCount":policies.map(Vec::len)});
    let mut view = evidence.clone();
    view["policySource"] = json!(".voktty/kit.json");
    view["observedAt"] = json!(now.timestamp_millis());
    view["oldestConflictClaimAgeSeconds"] = json!(oldest_age(conflict_times.into_iter(), now));
    for (index, record) in matches.iter().take(4).enumerate() {
        view["claims"][index]["ageSeconds"] =
            json!(age_seconds(&record.reservation.updated_at, now));
    }
    for (index, (count, age)) in resource_claims.into_iter().enumerate() {
        view["resources"][index]["claimCount"] = json!(count);
        view["resources"][index]["oldestClaimAgeSeconds"] = json!(age);
    }
    (evidence, view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_order_excludes_session_and_review_and_never_truncates_limits() {
        let mut result = json!({
            "ownerSource":"registered", "scope":"worktree", "reserved":false,
            "slots":{"build":1}, "review":"private-review",
            "assignment":{
                "reservation":{"task":"T-42","agent":"dev","owner":"private-session",
                    "paths":["src"],"resources":["build"]},
                "role":"developer","limits":"src only","deliverables":"patch",
                "verification":"unit tests","budget":"1h"
            }
        });
        let preview = with_work_order(result.clone());
        let order = &preview["workOrder"];
        assert_eq!(
            order,
            &json!({
                "task":"T-42","agent":"dev","role":"developer","limits":"src only",
                "deliverables":"patch","verification":"unit tests","budget":"1h",
                "paths":["src"],"resources":["build"],"slots":{"build":1},
                "scope":"worktree","ownerSource":"registered","reserved":false
            })
        );
        result["reserved"] = json!(true);
        assert_eq!(
            with_work_order(result.clone())["workOrder"]["reserved"],
            true
        );
        result["assignment"]["limits"] = json!("漢".repeat(1024));
        let large = with_work_order(result.clone());
        assert_eq!(large["assignment"], result["assignment"]);
        assert_eq!(large.get("workOrder"), Some(&Value::Null));
    }
}
