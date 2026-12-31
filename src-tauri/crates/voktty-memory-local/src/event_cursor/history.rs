use super::*;
use serde_json::{json, Value};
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
    digest(id) && matches!(kind, "handoff" | "tracking" | "log" | "branch")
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
    pub fn record_event_history(
        &self,
        scope: &str,
        current: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        if !digest(scope) {
            return Err(StoreError::InvalidInput);
        }
        let _lock = self.lock_named("events.lock")?;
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
        let _lock = self.lock_named("events.lock")?;
        let history = History::load(&self.directory.join(format!("history-v1-{scope}.json")))?;
        let end = match cursor {
            None => history.items.len(),
            Some(value) => {
                let (key, rest) = value.split_once(':').ok_or(StoreError::InvalidInput)?;
                let (sequence, id) = rest.split_once(':').ok_or(StoreError::InvalidInput)?;
                let sequence = sequence
                    .parse::<u64>()
                    .map_err(|_| StoreError::InvalidInput)?;
                if key != scope || !digest(id) {
                    return Err(StoreError::InvalidInput);
                }
                history
                    .items
                    .iter()
                    .position(|item| item.sequence == sequence && item.id == id)
                    .ok_or(StoreError::Conflict)?
            }
        };
        let start = end.saturating_sub(limit);
        let items: Vec<_> = history.items[start..end].iter().rev().collect();
        let next = (start > 0).then(|| {
            format!(
                "{scope}:{}:{}",
                history.items[start].sequence, history.items[start].id
            )
        });
        Ok(
            json!({"schema":1,"scope":"worktree","history":true,"items":items,
            "cursor":next,"discarded":history.discarded,"retained":history.items.len()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
