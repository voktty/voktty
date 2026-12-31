use super::*;
use crate::coordination::CLAIMS_LOCK_FILE;
use std::time::Duration;

pub(crate) struct Guard {
    // Drop the claim by handle before releasing the pinned directory.
    claim: Staging,
    pub locks: Directory,
}

impl Guard {
    pub fn acquire(
        kit: &Directory,
        path: &Path,
        body: &str,
        phase: &ReadControl,
    ) -> Result<Self, ReadError> {
        phase.check()?;
        if kit.canonical_root(&kit.path)?.join("locks") != path {
            return Err(ReadError::StaleRoot);
        }
        let parent = kit.ancestors.last().ok_or(ReadError::InvalidInput)?;
        let name = OsStr::new("locks");
        match open_kind(Some(parent), name, OpenKind::CreateDirectory) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(write_error(error)),
        }
        let locks = kit.open_child(name, path, phase)?;
        if locks.state.volume != kit.state.volume || locks.canonical_root(path)? != path {
            return Err(ReadError::StaleRoot);
        }
        let directory = locks.ancestors.last().ok_or(ReadError::InvalidInput)?;
        for _ in 0..50 {
            phase.check()?;
            let file = match open_kind(
                Some(directory),
                OsStr::new(CLAIMS_LOCK_FILE),
                OpenKind::CreateClaim,
            ) {
                Ok((file, _)) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => return Err(write_error(error)),
            };
            let mut claim = Staging {
                file,
                published: false,
            };
            claim.file.write_all(body.as_bytes()).map_err(write_error)?;
            claim.file.sync_all().map_err(write_error)?;
            phase.check()?;
            let guard = Self { claim, locks };
            if !guard.current() {
                return Err(ReadError::StaleRoot);
            }
            return Ok(guard);
        }
        Err(ReadError::Busy)
    }

    pub fn current(&self) -> bool {
        let file = &self.claim.file;
        state(file).is_ok_and(|s| {
            s.volume == self.locks.state.volume
                && s.links == 1
                && !s.delete_pending
                && s.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        }) && final_path(file).is_ok_and(|path| path == self.locks.path.join(CLAIMS_LOCK_FILE))
    }

    pub fn replace(
        &self,
        path: &Path,
        name: &str,
        expected: &str,
        payload: &str,
        access: &(impl MemoryReadAccess + MemoryWriteAccess),
        phase: &ReadControl,
    ) -> Result<(), ReadError> {
        use migration::{checked_text, compatible_metadata, preserve_uncertain_stage, security};

        let target = path.join(name);
        let stage = format!(".voktty-stage-{}", uuid::Uuid::new_v4());
        let staging_path = path.join(&stage);
        let validate = || {
            phase.check()?;
            if !self.current()
                || path != self.locks.path
                || !access.allows_metadata(path)
                || !access.allows_metadata(&target)
                || !access.allows_read(&target)
                || !access.allows_replace(&target)
                || !access.allows_metadata(&staging_path)
                || !access.allows_create(&staging_path)
                || !access.allows_remove_staging(&staging_path)
                || Directory::open_root(path, phase)?.identity() != self.locks.identity()
            {
                return Err(ReadError::Denied);
            }
            Ok(())
        };
        validate()?;
        let parent = self.locks.ancestors.last().ok_or(ReadError::InvalidInput)?;
        let name = OsStr::new(name);
        let (original, before) =
            open_kind(Some(parent), name, OpenKind::Reservation).map_err(write_error)?;
        if final_path(&original)? != target
            || checked_text(&original, phase)
                .map_err(|_| ReadError::StaleRoot)?
                .0
                != expected
        {
            return Err(ReadError::StaleRoot);
        }
        let (file, _) = open_kind(
            Some(parent),
            OsStr::new(&stage),
            OpenKind::CreateReservationStage,
        )
        .map_err(write_error)?;
        let mut staging = Staging {
            file,
            published: false,
        };
        staging
            .file
            .write_all(payload.as_bytes())
            .map_err(write_error)?;
        let descriptor =
            compatible_metadata(&original, &staging.file).map_err(|_| ReadError::Unsupported)?;
        staging.file.sync_all().map_err(write_error)?;
        validate()?;
        if final_path(&staging.file)? != staging_path
            || checked_text(&staging.file, phase)
                .map_err(|_| ReadError::Io)?
                .0
                != payload
            || security(&original).map_err(|_| ReadError::Unsupported)? != descriptor
            || security(&staging.file).map_err(|_| ReadError::Unsupported)? != descriptor
            || checked_text(&original, phase)
                .map_err(|_| ReadError::StaleRoot)?
                .0
                != expected
            || open_kind(Some(parent), name, OpenKind::Metadata)
                .map_err(write_error)?
                .1
                != before
        {
            return Err(ReadError::StaleRoot);
        }
        phase.check()?;
        if let Err(error) = rename_relative(&staging.file, parent, name, true) {
            preserve_uncertain_stage(&mut staging, &staging_path);
            return Err(write_error(error));
        }
        staging.published = true;
        staging.file.sync_all().map_err(write_error)
    }
}
