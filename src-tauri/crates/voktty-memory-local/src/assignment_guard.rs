use super::*;
use std::time::Duration;

pub(crate) struct Guard {
    pub locks: Directory,
    file: File,
    original: fs::Metadata,
}

impl Guard {
    pub fn acquire(
        kit: &Directory,
        path: &Path,
        body: &str,
        phase: &ReadControl,
    ) -> Result<Self, ReadError> {
        phase.check()?;
        if unsafe { libc::mkdirat(kit.file.as_raw_fd(), c"locks".as_ptr(), 0o755) } != 0
            && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
        {
            return Err(ReadError::Io);
        }
        let locks = kit.open_child(OsStr::new("locks"), path, phase)?;
        if locks.metadata.dev() != kit.metadata.dev() {
            return Err(ReadError::Unsupported);
        }
        for _ in 0..50 {
            phase.check()?;
            if Directory::open_root(path, phase)?.identity() != locks.identity() {
                return Err(ReadError::StaleRoot);
            }
            let fd = unsafe {
                libc::openat(
                    locks.file.as_raw_fd(),
                    c"claims.lock".as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                if io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
                    return Err(ReadError::Io);
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let original = file.metadata().map_err(|_| ReadError::Io)?;
            let mut guard = Self {
                locks,
                file,
                original,
            };
            let written = guard.file.write_all(body.as_bytes());
            guard.original = guard.file.metadata().map_err(|_| ReadError::Io)?;
            written.map_err(|_| ReadError::Io)?;
            return Ok(guard);
        }
        Err(ReadError::Busy)
    }

    pub fn current(&self) -> bool {
        open_at(&self.locks.file, OsStr::new("claims.lock"), false)
            .and_then(|file| file.metadata())
            .is_ok_and(|meta| same_file(&self.original, &meta))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.current() {
            unsafe {
                libc::unlinkat(self.locks.file.as_raw_fd(), c"claims.lock".as_ptr(), 0);
            }
        }
    }
}
