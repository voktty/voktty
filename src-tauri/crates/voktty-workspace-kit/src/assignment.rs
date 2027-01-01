use crate::{
    acquire_resource_slots, parse_work_reservation, ResourcePolicy, SlottedWorkReservation,
    WorkReservation,
};
use serde_json::Value;

const UNAVAILABLE: &str = "local reservations unavailable or conflicting";

pub enum AssignmentIdentity<'a> {
    Declared,
    Registered { agent: &'a str, owner: &'a str },
}

pub struct Assignment {
    request: Value,
    reservation: WorkReservation,
    policies: Vec<ResourcePolicy>,
}

impl Assignment {
    pub fn parse(
        bytes: &[u8],
        config: &Value,
        identity: AssignmentIdentity<'_>,
    ) -> Result<Self, &'static str> {
        if bytes.len() > 16384 {
            return Err("invalid assignment fields");
        }
        let request: Value =
            serde_json::from_slice(bytes).map_err(|_| "expected JSON assignment")?;
        let fields = ["role", "limits", "deliverables", "verification", "budget"];
        if request.as_object().map(|m| m.len()) != Some(fields.len() + 1)
            || fields
                .iter()
                .any(|key| !request[key].as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err("invalid assignment fields");
        }
        let reservation = parse_work_reservation(&request["reservation"].to_string())
            .map_err(|_| "invalid reservation")?;
        if request["reservation"] != serde_json::to_value(&reservation).map_err(|_| UNAVAILABLE)? {
            return Err("unexpected reservation fields");
        }
        let policies: Vec<ResourcePolicy> =
            serde_json::from_value(config["policies"]["resources"].clone())
                .map_err(|_| UNAVAILABLE)?;

        if let AssignmentIdentity::Registered { agent, owner } = identity {
            if reservation.agent != agent || reservation.owner != owner {
                return Err("assignment identity mismatch");
            }
        }
        Ok(Self {
            request,
            reservation,
            policies,
        })
    }

    pub fn task(&self) -> &str {
        &self.reservation.task
    }

    pub fn prepare(
        self,
        existing: &mut [SlottedWorkReservation],
    ) -> Result<PreparedAssignment, &'static str> {
        let Self {
            request,
            reservation,
            policies,
        } = self;
        existing.sort_by_key(|r| r.reservation.task.clone());
        if existing.iter().any(|r| {
            r.reservation.task == reservation.task || r.reservation.owner == reservation.owner
        }) {
            return Err(UNAVAILABLE);
        }
        let mut candidate = SlottedWorkReservation::from(reservation);
        acquire_resource_slots(existing, &mut candidate, &policies, None)
            .map_err(|_| UNAVAILABLE)?;
        if policies.iter().any(|policy| {
            policy.min_free_mem_gb.is_some()
                && candidate
                    .resource_slots
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(&policy.name))
        }) {
            return Err("resource requires a free memory observation unavailable to this command");
        }

        Ok(PreparedAssignment {
            request,
            candidate,
            policies,
        })
    }
}

pub struct PreparedAssignment {
    pub request: Value,
    pub candidate: SlottedWorkReservation,
    pub policies: Vec<ResourcePolicy>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_assignment_modes_require_every_brief_field() {
        let config = json!({"policies":{"resources":[]}});
        let input = json!({
            "role":"dev", "limits":"src", "deliverables":"patch", "budget":"1h", "verification":"unit",
            "reservation":{"agent":"dev","task":"T-42","owner":"session","paths":["src"],
                "resources":[],"updatedAt":"2026-11-01T13:20:00Z"}
        });
        let check = |request: &Value, valid| {
            let bytes = serde_json::to_vec(request).unwrap();
            for identity in [
                AssignmentIdentity::Declared,
                AssignmentIdentity::Registered {
                    agent: "dev",
                    owner: "session",
                },
            ] {
                assert_eq!(Assignment::parse(&bytes, &config, identity).is_ok(), valid);
            }
        };
        check(&input, true);
        for field in ["role", "limits", "deliverables", "budget", "verification"] {
            let mut request = input.clone();
            request.as_object_mut().unwrap().remove(field);
            check(&request, false);
            for invalid in [Value::Null, json!(42), json!(" \t\n")] {
                request[field] = invalid;
                check(&request, false);
            }
        }
    }

    #[test]
    fn registered_assignment_requires_both_identity_fields() {
        let input = json!({
            "role":"dev", "limits":"src", "deliverables":"patch", "budget":"1h", "verification":"unit",
            "reservation":{"agent":"dev-2","task":"T-42","owner":"session-2","paths":["src"],
                "resources":[],"updatedAt":"2026-11-01T13:20:00Z"}
        }).to_string();
        let config = json!({"policies":{"resources":[]}});
        let parse = |agent, owner| {
            Assignment::parse(
                input.as_bytes(),
                &config,
                AssignmentIdentity::Registered { agent, owner },
            )
        };
        assert!(parse("dev", "session-2").is_err());
        assert!(parse("dev-2", "session-1").is_err());
        let candidate = parse("dev-2", "session-2")
            .unwrap()
            .prepare(&mut [])
            .unwrap()
            .candidate;
        assert!(parse("dev-2", "session-2")
            .unwrap()
            .prepare(&mut [candidate])
            .is_err());
    }
}
