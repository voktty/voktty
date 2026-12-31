use super::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const CAPACITY: usize = 4096;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    sequence: u64,
    id: String,
    kind: String,
    #[serde(rename = "observedAt")]
    observed_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    discarded: u64,
    items: Vec<Observation>,
}

fn valid(id: &str, kind: &str) -> bool {
    digest(id)
        && matches!(
            kind,
            "handoff"
                | "tracking"
                | "log"
                | "branch"
                | "approval"
                | "verdict"
                | "messages"
                | "resolved"
                | "compaction"
                | "test"
                | "resource"
        )
}

impl History {
    fn load(path: &Path) -> Result<Self, StoreError> {
        let file = match regular_file(path, false, false) {
            Ok(file) => file,
            Err(StoreError::Missing) => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| StoreError::Io)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(StoreError::Limit);
        }
        let history: Self = serde_json::from_slice(&bytes).map_err(|_| StoreError::InvalidStore)?;
        let mut ids = BTreeSet::new();
        let mut previous = 0;
        if history.items.len() > CAPACITY {
            return Err(StoreError::InvalidStore);
        }
        for item in &history.items {
            if !valid(&item.id, &item.kind) || item.sequence <= previous || !ids.insert(&item.id) {
                return Err(StoreError::InvalidStore);
            }
            previous = item.sequence;
        }
        Ok(history)
    }

    fn observe(
        &mut self,
        current: &BTreeMap<String, String>,
        now: u64,
    ) -> Result<bool, StoreError> {
        if current.len() > CAPACITY || current.iter().any(|(id, kind)| !valid(id, kind)) {
            return Err(StoreError::InvalidInput);
        }
        let known: BTreeSet<_> = self.items.iter().map(|item| item.id.as_str()).collect();
        let additions: Vec<_> = current
            .iter()
            .filter(|(id, _)| !known.contains(id.as_str()))
            .collect();
        if additions.is_empty() {
            return Ok(false);
        }
        let mut sequence = self.items.last().map_or(0, |item| item.sequence);
        let mut excess = (self.items.len() + additions.len()).saturating_sub(CAPACITY);
        self.discarded = self
            .discarded
            .checked_add(excess as u64)
            .ok_or(StoreError::Limit)?;
        self.items.retain(|item| {
            if excess > 0 && !current.contains_key(&item.id) {
                excess -= 1;
                return false;
            }
            true
        });
        for (id, kind) in additions {
            sequence = sequence.checked_add(1).ok_or(StoreError::Limit)?;
            self.items.push(Observation {
                sequence,
                id: id.clone(),
                kind: kind.clone(),
                observed_at: now,
            });
        }
        Ok(true)
    }
}

impl LocalMemoryStore {
    pub fn team_event_scope(
        kind: &str,
        root: &Path,
        plans: Option<&str>,
        reader: &str,
        target: &str,
        consumer: &str,
    ) -> String {
        hex::encode(Sha256::digest(
            json!([format!("{kind}-v1"), root, plans, reader, target, consumer]).to_string(),
        ))
    }

    /// Use the resolved project root and the same relative plans override as the poller.
    pub fn event_scope(root: &Path, plans: Option<&str>) -> Result<String, StoreError> {
        if !root.is_absolute() || root.to_str().is_none() {
            return Err(StoreError::InvalidInput);
        }
        Ok(hex::encode(Sha256::digest(
            json!([root, plans]).to_string(),
        )))
    }

    /// The caller owns the native private parent and authorizes the resolved project.
    pub fn read_project_history(
        parent: &Path,
        root: &Path,
        plans: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
        control: &ReadControl,
    ) -> Result<Value, ReadError> {
        let scope = Self::event_scope(root, plans).map_err(ReadError::Store)?;
        Self::read_scoped_history(parent, &scope, cursor, limit, control)
    }

    pub fn read_scoped_history(
        parent: &Path,
        scope: &str,
        cursor: Option<&str>,
        limit: usize,
        control: &ReadControl,
    ) -> Result<Value, ReadError> {
        crate::bootstrap::validate_parent(parent, control)?;
        if !digest(scope) {
            return Err(ReadError::InvalidInput);
        }
        if !(1..=40).contains(&limit) || cursor.is_some_and(|value| value.len() > 150) {
            return Err(ReadError::InvalidInput);
        }
        let page = match fs::symlink_metadata(parent.join(crate::bootstrap::PRIVATE_DIRECTORY)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                History::default().page(scope, cursor, limit)
            }
            Err(_) => return Err(ReadError::Io),
            Ok(_) => Self::open_private(parent, control)?.event_history(scope, cursor, limit),
        };
        control.check()?;
        page.map_err(ReadError::Store)
    }

    pub fn record_event_history(
        &self,
        scope: &str,
        current: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        if !digest(scope) {
            return Err(StoreError::InvalidInput);
        }
        let _lock = self.event_lock()?;
        let path = self.directory.join(format!("history-v1-{scope}.json"));
        let mut history = History::load(&path)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| StoreError::Io)?
            .as_secs();
        if !history.observe(current, now)? {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&history).map_err(|_| StoreError::InvalidStore)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(StoreError::Limit);
        }
        let mut file = private_staging(&self.directory, ".history-").map_err(|_| StoreError::Io)?;
        file.write_all(&bytes)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| StoreError::Io)?;
        file.persist(path).map_err(|_| StoreError::Io)?;
        Ok(())
    }

    pub fn event_history(
        &self,
        scope: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Value, StoreError> {
        if !digest(scope) || !(1..=40).contains(&limit) {
            return Err(StoreError::InvalidInput);
        }
        // Writers replace the full file atomically. Reading one handle needs no writable lock.
        History::load(&self.directory.join(format!("history-v1-{scope}.json")))?
            .page(scope, cursor, limit)
    }
}

impl History {
    fn page(&self, scope: &str, cursor: Option<&str>, limit: usize) -> Result<Value, StoreError> {
        let end = match cursor {
            None => self.items.len(),
            Some(value) => {
                let (key, rest) = value.split_once(':').ok_or(StoreError::InvalidInput)?;
                let (sequence, id) = rest.split_once(':').ok_or(StoreError::InvalidInput)?;
                let sequence = sequence
                    .parse::<u64>()
                    .map_err(|_| StoreError::InvalidInput)?;
                if key != scope || !digest(id) {
                    return Err(StoreError::InvalidInput);
                }
                self.items
                    .iter()
                    .position(|item| item.sequence == sequence && item.id == id)
                    .ok_or(StoreError::Conflict)?
            }
        };
        let start = end.saturating_sub(limit);
        let items: Vec<_> = self.items[start..end].iter().rev().collect();
        let next = (start > 0).then(|| {
            format!(
                "{scope}:{}:{}",
                self.items[start].sequence, self.items[start].id
            )
        });
        Ok(
            json!({"schema":1,"scope":"worktree","history":true,"items":items,
            "cursor":next,"discarded":self.discarded,"retained":self.items.len()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_private_history_reads_never_create_locks_or_cross_scopes() {
        let parent = tempfile::tempdir().unwrap();
        let parent = parent.path().canonicalize().unwrap();
        let control = ReadControl::default();
        let store = LocalMemoryStore::create_private(&parent, &control).unwrap();
        let root = parent.join("fixture");
        let scope = LocalMemoryStore::event_scope(&root, None).unwrap();
        let read = |root: &Path, plans: Option<&str>, cursor: Option<&str>| {
            LocalMemoryStore::read_project_history(&parent, root, plans, cursor, 1, &control)
        };
        assert_eq!(read(&root, None, None).unwrap()["retained"], 0);
        assert!(!store.directory.join("events.lock").exists());
        let events = BTreeMap::from([
            ("a".repeat(64), "handoff".to_owned()),
            ("b".repeat(64), "branch".to_owned()),
        ]);
        store.record_event_history(&scope, &events).unwrap();
        let _writer = store.lock_named("events.lock").unwrap();
        let page = read(&root, None, None).unwrap();
        let cursor = Some(page["cursor"].as_str().unwrap());
        assert_eq!(
            read(&root, None, cursor).unwrap()["items"][0]["kind"],
            "handoff"
        );
        assert!(read(&parent.join("other"), None, cursor).is_err());
        assert!(read(&root, Some("plans"), cursor).is_err());
        assert!(read(&root, None, Some(&"x".repeat(151))).is_err());
    }

    #[test]
    fn bounded_history_keeps_current_observations_and_orders_clock_rollback() {
        let mut history = History::default();
        let mut current: BTreeMap<_, _> = (0..CAPACITY)
            .map(|n| (format!("{n:064x}"), "handoff".to_string()))
            .collect();
        assert!(history.observe(&current, 50).unwrap());
        assert!(!history.observe(&current, 60).unwrap());
        current.remove(&format!("{:064x}", 1));
        current.insert("f".repeat(64), "branch".into());
        assert!(history.observe(&current, 40).unwrap());
        assert_eq!(history.discarded, 1);
        assert_eq!(history.items.len(), CAPACITY);
        assert_eq!(history.items[0].sequence, 1);
        assert_eq!(history.items[1].sequence, 3);
        let newest = history.items.last().unwrap();
        assert_eq!(newest.sequence, CAPACITY as u64 + 1);
        assert_eq!(newest.observed_at, 40);
        assert!(serde_json::to_vec(&history).unwrap().len() < MAX_BYTES as usize);
    }
}
