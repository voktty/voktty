use super::*;
use crate::{reader_unix::assignment_guard::Guard, MemoryWriteAccess};
use sha2::{Digest, Sha256};
use voktty_workspace_kit::{
    assignment::{Assignment, AssignmentIdentity},
    ClaimsGuard,
};

type AssignmentResult = Result<BTreeMap<String, u32>, ReadError>;

impl crate::DiscoveryControl {
    /// Confirmation retains the claims lock until the caller either publishes
    /// under its live session registry or discards the prepared operation.
    pub fn prepare_assignment<'a>(
        &self,
        root: &'a Path,
        access: &'a (impl MemoryReadAccess + MemoryWriteAccess),
        input: &[u8],
        identity: AssignmentIdentity<'_>,
        review: Option<&str>,
    ) -> Result<(String, impl FnOnce() -> AssignmentResult + 'a), ReadError> {
        if !root.is_absolute() || root.parent().is_none() || !access.allows_workspace_root(root) {
            return Err(ReadError::Denied);
        }
        let phase = self.read_control()?;
        let project = PinnedDirectory::new(
            root.to_owned(),
            platform::Directory::open_root(root, &phase)?,
        )?;
        project.directory.qualify_project_filesystem(&phase)?;
        let kit = project
            .child(".voktty", access, &phase)?
            .ok_or(ReadError::Unavailable)?;
        let config = kit
            .directory
            .read_text(&kit.path, "kit.json", access, &phase)?;
        let PathFact::File { text } = config else {
            return Err(ReadError::Unavailable);
        };
        let parsed = parse_kit_config(&text).map_err(ReadError::Contract)?;
        if parsed["activation"] == "pending" {
            return Err(ReadError::Denied);
        }
        let assignment =
            Assignment::parse(input, &parsed, identity).map_err(|_| ReadError::InvalidInput)?;
        let name = format!(
            "task-{}.lock",
            hex::encode(Sha256::digest(assignment.task()))
        );
        let locks = kit.path.join("locks");
        let claim = locks.join(crate::coordination::CLAIMS_LOCK_FILE);
        let body = serde_json::to_string(&ClaimsGuard {
            owner: uuid::Uuid::new_v4().to_string(),
            acquired_at: crate::coordination::utc_iso_timestamp(std::time::SystemTime::now()),
        })
        .map_err(|_| ReadError::Io)?;
        let guard = if review.is_some() {
            if !access.allows_create(&locks)
                || !access.allows_create(&claim)
                || !access.allows_remove_staging(&claim)
                || !access.allows_read(&claim)
                || !access.allows_create(&locks.join(&name))
            {
                return Err(ReadError::Denied);
            }
            Some(Guard::acquire(&kit.directory, &locks, &body, &phase)?)
        } else {
            None
        };
        let revision = guard
            .as_ref()
            .map(|g| g.locks.revision())
            .transpose()
            .map_err(|_| ReadError::Io)?;
        let mut records =
            self.reservation_snapshot(root, access, guard.as_ref().map(|_| body.as_str()))?;
        let plan = assignment
            .prepare(&mut records)
            .map_err(|_| ReadError::Busy)?;
        let instance = project
            .directory
            .root_instance()
            .ok_or(ReadError::Unsupported)?;
        let kit_instance = kit
            .directory
            .root_instance()
            .ok_or(ReadError::Unsupported)?;
        let head = project.directory.read_git_head(&phase)?;
        let digest = hex::encode(Sha256::digest(
            json!([
                root,
                instance,
                kit_instance,
                text,
                plan.request,
                records,
                plan.candidate,
                head
            ])
            .to_string(),
        ));
        if review.is_some_and(|expected| expected != digest) {
            return Err(ReadError::StaleRoot);
        }
        let payload =
            serde_json::to_string(&plan.candidate).map_err(|_| ReadError::InvalidInput)?;
        Ok((digest, move || {
            project.verify(access, &phase)?;
            if !access.allows_workspace_root(root)
                || platform::Directory::open_root(&kit.path, &phase)?.identity()
                    != kit.directory.identity()
                || project.directory.read_git_head(&phase)? != head
                || !matches!(kit.directory.read_text(&kit.path,"kit.json",access,&phase)?, PathFact::File{text: current} if current == text)
            {
                return Err(ReadError::StaleRoot);
            }
            if let Some(guard) = guard {
                if !guard.current()
                    || Some(guard.locks.revision().map_err(|_| ReadError::Io)?) != revision
                {
                    return Err(ReadError::Busy);
                }
                guard
                    .locks
                    .create_text(&locks, &name, &payload, access, access, &phase)?;
            }
            Ok(plan.candidate.resource_slots)
        }))
    }
}
