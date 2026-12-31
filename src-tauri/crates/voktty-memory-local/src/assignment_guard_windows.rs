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
}
