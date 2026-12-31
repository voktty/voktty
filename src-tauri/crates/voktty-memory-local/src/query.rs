use super::measurement::PinnedDirectory;
use super::*;
use crate::discovery::EntryKind;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "assignment.rs"]
mod assignment;
use voktty_workspace_kit::{MAX_PRESERVATION_BYTES, MAX_PRESERVATION_FILES};

struct QueryReader<'a> {
    access: &'a dyn MemoryReadAccess,
    phase: &'a ReadControl,
    files: BTreeMap<String, String>,
    bytes: usize,
    entries: usize,
    directories: usize,
}

impl QueryReader<'_> {
    fn scan(&mut self, dir: &PinnedDirectory, rel: &str, depth: usize) -> Result<(), ReadError> {
        self.phase.check()?;
        self.directories += 1;
        if depth > 16 || self.directories > 512 {
            return Err(ReadError::Limit);
        }
        let listing =
            dir.directory
                .entries(&dir.path, self.access, self.phase, 20001 - self.entries)?;
        self.entries += listing.entries.len();
        if self.entries > 20000 || !listing.complete {
            return Err(ReadError::Limit);
        }
        for entry in listing.entries {
            self.phase.check()?;
            let name = entry.name.to_str().ok_or(ReadError::Unsupported)?;
            if name.starts_with('.') || matches!(name, "README.md" | "_TEMPLATE.md") {
                continue;
            }
            let path = format!("{rel}/{name}");
            if rel == ".voktty"
                && !matches!(
                    name,
                    "CONTEXT.md"
                        | "PROJECT.md"
                        | "plans"
                        | "domains"
                        | "architecture"
                        | "continuity"
                        | "archive"
                )
            {
                continue;
            }
            if rel == ".voktty/continuity" && !matches!(name, "handoffs" | "CHANGELOG.md") {
                continue;
            }
            if path == ".voktty/archive" && !self.access.allows_enumeration(&dir.path.join(name)) {
                continue;
            }
            if path.len() > 4096
                || name.len() > 256
                || name
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '%' | '?' | '#'))
            {
                return Err(ReadError::Unsupported);
            }
            if entry.kind == EntryKind::Link {
                return Err(ReadError::Denied);
            }
            if entry.kind == EntryKind::Directory {
                let child = dir
                    .child(name, self.access, self.phase)?
                    .ok_or(ReadError::StaleRoot)?;
                self.scan(&child, &path, depth + 1)?;
            } else if name.ends_with(".md") {
                if self.files.len() >= MAX_PRESERVATION_FILES {
                    return Err(ReadError::Limit);
                }
                let PathFact::File { text } =
                    dir.directory
                        .read_text(&dir.path, name, self.access, self.phase)?
                else {
                    return Err(ReadError::Unavailable);
                };
                self.bytes += text.len();
                if self.bytes > MAX_PRESERVATION_BYTES {
                    return Err(ReadError::Limit);
                }
                self.files.insert(path, text);
            }
        }
        dir.verify(self.access, self.phase)
    }
}

/// Read project facts for an explicit query. External plans require both
/// a matching kit declaration and an explicit caller-supplied directory.
pub fn read_query_documents(
    root: &Path,
    plans: Option<&str>,
    access: &dyn MemoryReadAccess,
    control: &crate::DiscoveryControl,
) -> Result<(BTreeMap<String, String>, serde_json::Value), ReadError> {
    let phase = control.read_control()?;
    let _permit = ReadPermit::acquire(&phase)?;
    if !access.allows_workspace_root(root) {
        return Err(ReadError::Denied);
    }
    let memory = PinnedDirectory::new(
        root.to_path_buf(),
        platform::Directory::open_root(root, &phase)?,
    )?;
    let kit = memory
        .child(".voktty", access, &phase)?
        .ok_or(ReadError::Unavailable)?;
    let config = kit
        .directory
        .read_text(&kit.path, "kit.json", access, &phase)?;
    let PathFact::File { text } = &config else {
        return Err(ReadError::Unavailable);
    };
    let parsed = parse_kit_config(text).map_err(ReadError::Contract)?;
    if parsed["activation"] == "pending" {
        return Err(ReadError::Denied);
    }
    let declared = parsed["plans"]["dir"].as_str().unwrap_or("plans");
    if plans.unwrap_or("plans") != declared {
        return Err(ReadError::InvalidInput);
    }
    let mut reader = QueryReader {
        access,
        phase: &phase,
        files: BTreeMap::new(),
        bytes: 0,
        entries: 0,
        directories: 0,
    };
    reader.scan(&kit, ".voktty", 0)?;
    if declared != "plans" {
        let mut chain = Vec::new();
        for part in declared.split('/') {
            if part.starts_with('.') || chain.len() >= 16 {
                return Err(ReadError::Denied);
            }
            let next = chain
                .last()
                .unwrap_or(&memory)
                .child(part, access, &phase)?
                .ok_or(ReadError::Unavailable)?;
            chain.push(next);
        }
        reader.scan(chain.last().ok_or(ReadError::InvalidInput)?, declared, 0)?;
        for dir in chain {
            dir.verify(access, &phase)?;
        }
    }
    memory.verify(access, &phase)?;
    if !matches!(kit.directory.read_text(&kit.path,"kit.json",access,&phase)?,PathFact::File{text: current} if current==*text)
    {
        return Err(ReadError::StaleRoot);
    }
    Ok((reader.files, parsed))
}

impl crate::DiscoveryControl {
    /// Read a worktree's reservations separately from searchable memory documents.
    pub fn read_reservations(
        &self,
        root: &Path,
        access: &dyn MemoryReadAccess,
    ) -> Result<Vec<crate::coordination::SlottedWorkReservation>, ReadError> {
        self.reservation_snapshot(root, access, None)
    }

    fn reservation_snapshot(
        &self,
        root: &Path,
        access: &dyn MemoryReadAccess,
        held: Option<&str>,
    ) -> Result<Vec<crate::coordination::SlottedWorkReservation>, ReadError> {
        let phase = self.read_control()?;
        let _permit = ReadPermit::acquire(&phase)?;
        if !access.allows_workspace_root(root) {
            return Err(ReadError::Denied);
        }
        let project = PinnedDirectory::new(
            root.to_owned(),
            platform::Directory::open_root(root, &phase)?,
        )?;
        let kit = project
            .child(".voktty", access, &phase)?
            .ok_or(ReadError::Unavailable)?;
        let mut records = Vec::new();
        if let Some(locks) = kit.child("locks", access, &phase)? {
            let listing = locks.directory.entries(&locks.path, access, &phase, 257)?;
            if !listing.complete || listing.entries.len() > 256 {
                return Err(ReadError::Limit);
            }
            let mut bytes = 0;
            for entry in listing.entries {
                phase.check()?;
                let name = entry.name.to_str().ok_or(ReadError::Unsupported)?;
                if name.eq_ignore_ascii_case(crate::coordination::CLAIMS_LOCK_FILE) {
                    if let Some(expected) = held {
                        if name == crate::coordination::CLAIMS_LOCK_FILE
                            && matches!(locks.directory.read_text(&locks.path, name, access, &phase)?,
                                PathFact::File { text } if text == expected)
                        {
                            continue;
                        }
                    }
                    return Err(ReadError::Busy);
                }
                if entry.kind != EntryKind::File || name.starts_with('.') {
                    return Err(ReadError::Unsupported);
                }
                if !name.ends_with(".lock") {
                    continue;
                }
                if name.len() > 128
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                {
                    return Err(ReadError::Unsupported);
                }
                let PathFact::File { text } =
                    locks
                        .directory
                        .read_text(&locks.path, name, access, &phase)?
                else {
                    return Err(ReadError::Unavailable);
                };
                bytes += text.len();
                if bytes > 1024 * 1024 {
                    return Err(ReadError::Limit);
                }
                records.push(
                    crate::coordination::parse_slotted_reservation(&text)
                        .map_err(ReadError::Contract)?,
                );
            }
            locks.verify(access, &phase)?;
        } else if kit
            .directory
            .probe(std::ffi::OsStr::new("locks"))
            .map_err(|_| ReadError::Io)?
            .is_some()
        {
            return Err(ReadError::Unsupported);
        }
        kit.verify(access, &phase)?;
        project.verify(access, &phase)?;
        records.sort_by(|a, b| {
            a.reservation
                .task
                .cmp(&b.reservation.task)
                .then_with(|| a.reservation.agent.cmp(&b.reservation.agent))
        });
        Ok(records)
    }
}

pub fn publish_memory_record(
    root: &Path,
    name: &str,
    body: &str,
    access: &dyn MemoryReadAccess,
    writes: &dyn crate::MemoryWriteAccess,
    control: &crate::DiscoveryControl,
) -> Result<(), ReadError> {
    let directory = if name
        .strip_prefix("task-")
        .and_then(|n| n.strip_suffix(".lock"))
        .is_some_and(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        crate::coordination::parse_slotted_reservation(body).map_err(ReadError::Contract)?;
        "locks"
    } else if voktty_workspace_kit::handoff_created_at_ms(name).is_some() {
        "continuity/handoffs"
    } else {
        return Err(ReadError::Denied);
    };
    if !access.allows_workspace_root(root)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(ReadError::Denied);
    }
    let phase = control.read_control()?;
    let memory = PinnedDirectory::new(
        root.to_owned(),
        platform::Directory::open_root(root, &phase)?,
    )?;
    let path = format!(".voktty/{directory}/{name}");
    let result = memory
        .directory
        .create_text(root, &path, body, access, writes, &phase);
    if directory == "continuity/handoffs" && matches!(result, Err(ReadError::Unavailable)) {
        // A concurrent finish can win exclusive creation. Reservations must stay exclusive.
        let mut chain = Vec::new();
        for component in [".voktty", "continuity", "handoffs"] {
            let child = chain
                .last()
                .unwrap_or(&memory)
                .child(component, access, &phase)?
                .ok_or(ReadError::Unavailable)?;
            chain.push(child);
        }
        let parent = chain.last().ok_or(ReadError::Unavailable)?;
        let observed = parent
            .directory
            .read_text(&parent.path, name, access, &phase)?;
        if !matches!(observed, PathFact::File { text } if text == body) {
            return Err(ReadError::Unavailable);
        }
        for dir in chain {
            dir.verify(access, &phase)?;
        }
    } else {
        result?;
    }
    memory.verify(access, &phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf, bool);

    impl MemoryReadAccess for Fixture {
        fn allows_metadata(&self, path: &Path) -> bool {
            path.starts_with(&self.0)
        }

        fn allows_read(&self, path: &Path) -> bool {
            self.1 && path.starts_with(&self.0)
        }
    }

    impl crate::MemoryWriteAccess for Fixture {
        fn allows_create(&self, path: &Path) -> bool {
            path.starts_with(&self.0)
        }

        fn allows_remove_staging(&self, path: &Path) -> bool {
            path.starts_with(&self.0)
        }
    }

    #[test]
    fn existing_handoff_requires_exact_authorized_content() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dir = root.join(".voktty/continuity/handoffs");
        std::fs::create_dir_all(&dir).unwrap();
        let control = crate::DiscoveryControl::new(std::time::Duration::from_secs(5));
        let name = "2026-01-01-1200-dev.md";
        let publish = |body: &str, readable| {
            let access = Fixture(root.clone(), readable);
            publish_memory_record(&root, name, body, &access, &access, &control)
        };
        publish("original", true).unwrap();
        publish("original", true).unwrap();
        assert!(publish("different", true).is_err());
        assert!(publish("original", false).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), "original");
    }
}
