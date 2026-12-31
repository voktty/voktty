use super::*;
use std::os::unix::fs::FileExt;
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

    pub fn replace(
        &self,
        path: &Path,
        name: &str,
        expected: &str,
        payload: &str,
        access: &(impl MemoryReadAccess + crate::MemoryWriteAccess),
        phase: &ReadControl,
    ) -> Result<(), ReadError> {
        let stage = format!(".voktty-stage-{}", uuid::Uuid::new_v4());
        let staging = path.join(&stage);
        let target = path.join(name);
        if !self.current()
            || !access.allows_read(&target)
            || !access.allows_create(&staging)
            || !access.allows_remove_staging(&staging)
            || !access.allows_replace(&target)
            || Directory::open_root(path, phase)?.identity() != self.locks.identity()
        {
            return Err(ReadError::Denied);
        }
        let open_target = || open_at(&self.locks.file, OsStr::new(name), false);
        let original = open_target().map_err(|_| ReadError::StaleRoot)?;
        let before = original.metadata().map_err(|_| ReadError::Io)?;
        if !before.is_file() || before.nlink() != 1 {
            return Err(ReadError::StaleRoot);
        }
        let parent = self.locks.file.as_raw_fd();
        let source = CString::new(stage.as_str()).map_err(|_| ReadError::InvalidInput)?;
        let destination = CString::new(name).map_err(|_| ReadError::InvalidInput)?;
        let fd = unsafe {
            libc::openat(
                parent,
                source.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(ReadError::Io);
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let owned = || {
            let actual = open_at(&self.locks.file, OsStr::new(&stage), false)?.metadata()?;
            let held = file.metadata()?;
            Ok::<_, io::Error>(
                actual.dev() == held.dev() && actual.ino() == held.ino() && actual.nlink() == 1,
            )
        };
        let result = (|| {
            (&file)
                .write_all(payload.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|_| ReadError::Io)?;
            let staged = file.metadata().map_err(|_| ReadError::Io)?;
            if !matches!(self.locks.read_text(path,name,access,phase)?,PathFact::File{text} if text==expected)
                || !access.allows_replace(&target)
                || !self.current()
                || Directory::open_root(path, phase)?.identity() != self.locks.identity()
            {
                return Err(ReadError::StaleRoot);
            }
            let mut observed = vec![0; payload.len()];
            file.read_exact_at(&mut observed, 0)
                .map_err(|_| ReadError::StaleRoot)?;
            if staged.len() != payload.len() as u64
                || observed != payload.as_bytes()
                || !open_at(&self.locks.file, OsStr::new(&stage), false)
                    .and_then(|current| current.metadata())
                    .is_ok_and(|current| same_file(&staged, &current))
                || !open_target()
                    .and_then(|current| current.metadata())
                    .is_ok_and(|current| same_file(&before, &current))
            {
                return Err(ReadError::StaleRoot);
            }
            phase.check()?;
            if unsafe { libc::renameat(parent, source.as_ptr(), parent, destination.as_ptr()) } != 0
            {
                return Err(ReadError::Io);
            }
            self.locks.file.sync_all().map_err(|_| ReadError::Io)
        })();
        if result.is_err() && owned().unwrap_or(false) {
            unsafe {
                libc::unlinkat(parent, source.as_ptr(), 0);
            }
        }
        result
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
