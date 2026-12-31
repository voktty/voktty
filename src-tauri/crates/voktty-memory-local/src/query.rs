use super::measurement::PinnedDirectory;
use super::*;
use crate::discovery::EntryKind;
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
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return Err(ReadError::Denied);
    }
    let phase = control.read_control()?;
    let memory = PinnedDirectory::new(
        root.to_owned(),
        platform::Directory::open_root(root, &phase)?,
    )?;
    let path = format!(".voktty/{directory}/{name}");
    memory
        .directory
        .create_text(root, &path, body, access, writes, &phase)?;
    memory.verify(access, &phase)
}
