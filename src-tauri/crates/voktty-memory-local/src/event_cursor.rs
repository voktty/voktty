use super::*;
use std::collections::BTreeMap;

mod history;

const BATCH_SECONDS: u64 = 86_400;

pub struct EventDelivery {
    pub batch: Option<String>,
    /// Inclusive Unix timestamp in seconds, absent when there is no batch.
    pub valid_through: Option<u64>,
    pub items: Vec<String>,
}

fn retry_busy<T>(
    mut attempt: impl FnMut() -> Result<T, StoreError>,
    mut wait: impl FnMut(std::time::Duration),
) -> Result<T, StoreError> {
    for delay in [5, 10, 20] {
        match attempt() {
            Err(StoreError::Busy) => wait(std::time::Duration::from_millis(delay)),
            result => return result,
        }
    }
    attempt()
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    seen: BTreeMap<String, String>,
    delivery: BTreeMap<String, String>,
    batch: Option<String>,
    issued: u64,
}

impl Cursor {
    fn delivery(self) -> EventDelivery {
        EventDelivery {
            valid_through: self
                .batch
                .as_ref()
                .map(|_| self.issued.saturating_add(BATCH_SECONDS)),
            batch: self.batch,
            items: self.delivery.into_values().collect(),
        }
    }
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl LocalMemoryStore {
    fn event_lock(&self) -> Result<File, StoreError> {
        retry_busy(|| self.lock_named("events.lock"), std::thread::sleep)
    }

    /// One outstanding delivery per worktree and consumer. Only content digests
    /// enter private storage. A changed source cannot inherit a previous receipt.
    pub fn event_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
        limit: usize,
    ) -> Result<(Option<String>, Vec<String>), StoreError> {
        let page = self.event_delivery(key, current, ack, limit)?;
        Ok((page.batch, page.items))
    }

    pub fn event_delivery(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
        limit: usize,
    ) -> Result<EventDelivery, StoreError> {
        self.update_page(key, current, ack, limit, false)
    }

    pub fn team_event_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
    ) -> Result<(Option<String>, Vec<String>), StoreError> {
        let page = self.team_event_delivery(key, current, ack)?;
        Ok((page.batch, page.items))
    }

    pub fn team_event_delivery(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
    ) -> Result<EventDelivery, StoreError> {
        self.update_page(key, current, ack, 1, true)
    }

    fn update_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
        limit: usize,
        exact: bool,
    ) -> Result<EventDelivery, StoreError> {
        if !digest(key)
            || current.len() > 4096
            || !(1..=40).contains(&limit)
            || current.iter().any(|(s, d)| !digest(s) || !digest(d))
        {
            return Err(StoreError::InvalidInput);
        }
        let _lock = self.event_lock()?;
        let path = self.directory.join(format!("events-v1-{key}.json"));
        let mut state: Cursor = match regular_file(&path, false, false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(1048577)
                    .read_to_end(&mut bytes)
                    .map_err(|_| StoreError::Io)?;
                if bytes.len() > 1048576 {
                    return Err(StoreError::Limit);
                }
                serde_json::from_slice(&bytes).map_err(|_| StoreError::InvalidStore)?
            }
            Err(StoreError::Missing) => Cursor::default(),
            Err(e) => return Err(e),
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| StoreError::Io)?
            .as_secs();
        let expired = now < state.issued || now - state.issued > BATCH_SECONDS;
        let previous_count = state.seen.len();
        state
            .seen
            .retain(|source, id| current.get(source) == Some(id));
        if let Some(batch) = ack {
            if exact && state.delivery != *current {
                return Err(StoreError::Conflict);
            }
            if expired || state.batch.as_deref() != Some(batch) || state.delivery.is_empty() {
                return Err(StoreError::Conflict);
            }
            for (source, id) in std::mem::take(&mut state.delivery) {
                if current.get(&source) == Some(&id) {
                    state.seen.insert(source, id);
                }
            }
            state.batch = None;
        } else {
            let pending: BTreeMap<_, _> = current
                .iter()
                .filter(|(s, id)| state.seen.get(*s) != Some(*id))
                .take(limit)
                .map(|(s, id)| (s.clone(), id.clone()))
                .collect();
            if !expired && previous_count == state.seen.len() && pending == state.delivery {
                return Ok(state.delivery());
            }
            state.delivery = pending;
            state.batch = (!state.delivery.is_empty()).then(|| Uuid::new_v4().to_string());
            state.issued = now;
        }
        let bytes = serde_json::to_vec(&state).map_err(|_| StoreError::InvalidStore)?;
        let mut file = private_staging(&self.directory, ".events-").map_err(|_| StoreError::Io)?;
        file.write_all(&bytes)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| StoreError::Io)?;
        file.persist(path).map_err(|_| StoreError::Io)?;
        Ok(state.delivery())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_contention_retry_never_replays_conflicts() {
        let mut delays = Vec::new();
        let mut attempts = 0;
        let result = retry_busy(
            || {
                attempts += 1;
                Err::<(), _>(StoreError::Busy)
            },
            |delay| delays.push(delay.as_millis()),
        );
        assert!(matches!(result, Err(StoreError::Busy)));
        assert_eq!(attempts, 4);
        assert_eq!(delays, [5, 10, 20]);
        let mut results = [Err(StoreError::Busy), Ok(42)].into_iter();
        assert_eq!(retry_busy(|| results.next().unwrap(), |_| {}).unwrap(), 42);
        assert!(matches!(
            retry_busy(
                || Err::<(), _>(StoreError::Conflict),
                |_| panic!("unexpected retry")
            ),
            Err(StoreError::Conflict)
        ));
    }

    #[test]
    fn busy_event_store_preserves_the_outstanding_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let store = LocalMemoryStore::create_private(&parent, &ReadControl::default()).unwrap();
        let key = "a".repeat(64);
        let current = BTreeMap::from([(key.clone(), "b".repeat(64))]);
        let first = store.event_delivery(&key, &current, None, 1).unwrap();
        let batch = first.batch.as_deref().unwrap();
        let guard = store.lock_named("events.lock").unwrap();
        assert!(matches!(
            store.event_delivery(&key, &current, Some(batch), 1),
            Err(StoreError::Busy)
        ));
        drop(guard);
        let retry = store.event_delivery(&key, &current, None, 1).unwrap();
        assert_eq!(retry.batch, first.batch);
        assert_eq!(retry.valid_through, first.valid_through);
        let ack = store
            .event_delivery(&key, &current, Some(batch), 1)
            .unwrap();
        assert!(ack.batch.is_none() && ack.valid_through.is_none());
    }

    #[test]
    fn expired_or_future_batches_cannot_acknowledge_a_revision() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let store = LocalMemoryStore::create_private(&parent, &ReadControl::default()).unwrap();
        let key = "a".repeat(64);
        let current = BTreeMap::from([(key.clone(), "b".repeat(64))]);
        let path = store.directory.join(format!("events-v1-{key}.json"));
        for issued in [1, u64::MAX] {
            let first = store.team_event_delivery(&key, &current, None).unwrap();
            let mut cursor: Cursor = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(first.valid_through, Some(cursor.issued + BATCH_SECONDS));
            cursor.issued = issued;
            fs::write(&path, serde_json::to_vec(&cursor).unwrap()).unwrap();
            assert!(matches!(
                store.team_event_delivery(&key, &current, first.batch.as_deref()),
                Err(StoreError::Conflict)
            ));
            let next = store.team_event_delivery(&key, &current, None).unwrap();
            assert_ne!(next.batch, first.batch);
            assert_eq!(next.items, first.items);
        }
    }
}
