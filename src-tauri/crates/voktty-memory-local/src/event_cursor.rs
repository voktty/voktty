use super::*;
use std::collections::BTreeMap;

mod history;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    seen: BTreeMap<String, String>,
    delivery: BTreeMap<String, String>,
    batch: Option<String>,
    issued: u64,
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl LocalMemoryStore {
    /// One outstanding delivery per worktree and consumer. Only content digests
    /// enter private storage. A changed source cannot inherit a previous receipt.
    pub fn event_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
        limit: usize,
    ) -> Result<(Option<String>, Vec<String>), StoreError> {
        self.update_page(key, current, ack, limit, false)
    }

    pub fn team_event_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
    ) -> Result<(Option<String>, Vec<String>), StoreError> {
        self.update_page(key, current, ack, 1, true)
    }

    fn update_page(
        &self,
        key: &str,
        current: &BTreeMap<String, String>,
        ack: Option<&str>,
        limit: usize,
        exact: bool,
    ) -> Result<(Option<String>, Vec<String>), StoreError> {
        if !digest(key)
            || current.len() > 4096
            || !(1..=40).contains(&limit)
            || current.iter().any(|(s, d)| !digest(s) || !digest(d))
        {
            return Err(StoreError::InvalidInput);
        }
        let _lock = self.lock_named("events.lock")?;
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
        let expired = now < state.issued || now - state.issued > 86400;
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
                return Ok((state.batch, pending.into_values().collect()));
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
        Ok((state.batch, state.delivery.into_values().collect()))
    }
}
