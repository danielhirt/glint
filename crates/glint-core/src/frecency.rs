use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

/// 7-day half-life in seconds.
const HALF_LIFE_SECS: f64 = 7.0 * 86_400.0;
const MAX_STORED_QUERIES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageRecord {
    pub count: u64,
    pub score: f64,
    pub last_used: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FrecencyStore {
    #[serde(default)]
    pub entries: HashMap<String, UsageRecord>,
    /// Per-query selection memory: normalized query -> item_id -> decaying usage record.
    #[serde(default)]
    pub query_picks: HashMap<String, HashMap<String, UsageRecord>>,
}

impl FrecencyStore {
    pub fn load_from(path: &Path) -> Self {
        Self::load_from_with_warning(path).0
    }

    /// Loads `frecency.json`. If the file exists but cannot be parsed, renames it to a
    /// `.corrupt.<timestamp>` backup instead of letting the next save silently wipe it.
    pub fn load_from_with_warning(path: &Path) -> (Self, Option<String>) {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("failed to read {}: {err}", path.display())),
                );
            }
        };

        match serde_json::from_str::<Self>(&raw) {
            Ok(store) => (store, None),
            Err(err) => {
                let backup = backup_corrupt_file(path);
                let msg = match backup {
                    Ok(backup_path) => format!(
                        "corrupt frecency data ({err}); backed up to {}",
                        backup_path.display()
                    ),
                    Err(backup_err) => {
                        format!("corrupt frecency data ({err}); backup failed: {backup_err}")
                    }
                };
                (Self::default(), Some(msg))
            }
        }
    }

    pub fn to_json(&self) -> io::Result<String> {
        serde_json::to_string(self).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let encoded = self.to_json()?;
        write_atomic_json(path, &encoded)
    }

    pub fn record_at(&mut self, id: &str, now_secs: i64) {
        bump_record(&mut self.entries, id, now_secs);
    }

    pub fn record_with_query_at(&mut self, id: &str, raw_query: Option<&str>, now_secs: i64) {
        self.record_at(id, now_secs);

        if let Some(normalized) = raw_query.and_then(normalize_query_key) {
            let picks = self.query_picks.entry(normalized).or_default();
            bump_record(picks, id, now_secs);
            self.prune_query_picks();
        }
    }

    pub fn score_at(&self, id: &str, now_secs: i64) -> f64 {
        match self.entries.get(id) {
            Some(record) => decay(record.score, (now_secs - record.last_used).max(0)),
            None => 0.0,
        }
    }

    /// Resolves the per-query picks table once per search so inner candidate loops avoid
    /// repeating query normalization and outer hash lookups.
    pub fn picks_for_query(&self, raw_query: &str) -> Option<&HashMap<String, UsageRecord>> {
        let normalized = normalize_query_key(raw_query)?;
        self.query_picks.get(&normalized)
    }

    pub fn score_in_picks(picks: &HashMap<String, UsageRecord>, id: &str, now_secs: i64) -> f64 {
        match picks.get(id) {
            Some(record) => decay(record.score, (now_secs - record.last_used).max(0)),
            None => 0.0,
        }
    }

    pub fn query_score_at(&self, raw_query: &str, id: &str, now_secs: i64) -> f64 {
        match self.picks_for_query(raw_query) {
            Some(picks) => Self::score_in_picks(picks, id, now_secs),
            None => 0.0,
        }
    }

    pub fn rename_id(&mut self, old_id: &str, new_id: &str) -> bool {
        if old_id == new_id {
            return false;
        }
        let mut changed = false;
        if let Some(rec) = self.entries.remove(old_id) {
            self.entries.entry(new_id.to_string()).or_insert(rec);
            changed = true;
        }
        for picks in self.query_picks.values_mut() {
            if let Some(rec) = picks.remove(old_id) {
                picks.entry(new_id.to_string()).or_insert(rec);
                changed = true;
            }
        }
        changed
    }

    fn prune_query_picks(&mut self) {
        if self.query_picks.len() <= MAX_STORED_QUERIES {
            return;
        }
        let mut by_recency: Vec<(String, i64)> = self
            .query_picks
            .iter()
            .map(|(q, picks)| {
                let latest = picks.values().map(|r| r.last_used).max().unwrap_or(0);
                (q.clone(), latest)
            })
            .collect();
        by_recency.sort_by_key(|(_, ts)| *ts);
        let remove_count = self.query_picks.len().saturating_sub(MAX_STORED_QUERIES);
        for (query, _) in by_recency.into_iter().take(remove_count) {
            self.query_picks.remove(&query);
        }
    }
}

pub fn write_atomic_json(path: &Path, encoded: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("frecency.json"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, encoded)?;
    fs::rename(tmp_path, path)?;
    Ok(())
}

/// Coalescing background writer for `frecency.json` that keeps disk I/O off the UI thread.
/// Lazily spawns a single worker thread on first enqueue and flushes cleanly on `Drop`.
struct WriterState {
    pending: Option<(PathBuf, String)>,
    queued_gen: u64,
    completed_gen: u64,
    succeeded_since_reset: bool,
    worker_exited: bool,
    shutdown: bool,
}

struct WorkerExitGuard {
    shared: Arc<(Mutex<WriterState>, Condvar, Condvar)>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let (lock, _, wake_flusher) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.worker_exited = true;
        wake_flusher.notify_all();
    }
}

pub(crate) struct AsyncFrecencyWriter {
    shared: Arc<(Mutex<WriterState>, Condvar, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl AsyncFrecencyWriter {
    pub fn new() -> Self {
        Self {
            shared: Arc::new((
                Mutex::new(WriterState {
                    pending: None,
                    queued_gen: 0,
                    completed_gen: 0,
                    succeeded_since_reset: false,
                    worker_exited: false,
                    shutdown: false,
                }),
                Condvar::new(),
                Condvar::new(),
            )),
            handle: None,
        }
    }

    fn ensure_worker(&mut self) {
        if self.handle.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let handle = thread::Builder::new()
            .name("glint-frecency-writer".to_string())
            .spawn(move || {
                let _exit_guard = WorkerExitGuard {
                    shared: Arc::clone(&shared),
                };
                let (lock, wake_worker, wake_flusher) = &*shared;
                loop {
                    let job = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        while guard.pending.is_none() && !guard.shutdown {
                            guard = match wake_worker.wait(guard) {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                        }
                        guard
                            .pending
                            .take()
                            .map(|payload| (payload, guard.queued_gen))
                    };

                    let Some(((path, encoded), gen_id)) = job else {
                        break;
                    };

                    let write_ok = write_atomic_json(&path, &encoded).is_ok();

                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if gen_id > guard.completed_gen {
                        guard.completed_gen = gen_id;
                    }
                    if write_ok {
                        guard.succeeded_since_reset = true;
                    }
                    wake_flusher.notify_all();
                }
            });

        if let Ok(handle) = handle {
            self.handle = Some(handle);
        }
    }

    pub fn enqueue(&mut self, path: PathBuf, encoded: String) {
        self.ensure_worker();
        let (lock, wake_worker, _) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if self.handle.is_none() || guard.worker_exited {
            drop(guard);
            // Fallback to synchronous write if OS thread creation failed or worker exited.
            if write_atomic_json(&path, &encoded).is_ok() {
                let mut guard = match lock.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.succeeded_since_reset = true;
            }
            return;
        }
        guard.queued_gen = guard.queued_gen.saturating_add(1);
        guard.pending = Some((path, encoded));
        wake_worker.notify_one();
    }

    pub fn has_succeeded_write(&self) -> bool {
        let (lock, _, _) = &*self.shared;
        match lock.lock() {
            Ok(g) => g.succeeded_since_reset,
            Err(poisoned) => poisoned.into_inner().succeeded_since_reset,
        }
    }

    pub fn flush(&self) {
        if self.handle.is_none() {
            return;
        }
        let (lock, _, wake_flusher) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let target = guard.queued_gen;
        while guard.completed_gen < target && !guard.worker_exited {
            guard = match wake_flusher.wait(guard) {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

impl Drop for AsyncFrecencyWriter {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            {
                let (lock, wake_worker, _) = &*self.shared;
                let mut guard = match lock.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.shutdown = true;
                wake_worker.notify_one();
            }
            let _ = handle.join();
        }
    }
}

pub fn normalize_query_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix(';').map(str::trim).unwrap_or(trimmed);
    if stripped.is_empty() {
        return None;
    }
    Some(stripped.to_lowercase())
}

fn bump_record(map: &mut HashMap<String, UsageRecord>, id: &str, now_secs: i64) {
    let entry = map.entry(id.to_string()).or_insert(UsageRecord {
        count: 0,
        score: 0.0,
        last_used: now_secs,
    });
    let decayed = decay(entry.score, (now_secs - entry.last_used).max(0));
    entry.count = entry.count.saturating_add(1);
    entry.score = decayed + 1.0;
    entry.last_used = now_secs;
}

fn backup_corrupt_file(path: &Path) -> io::Result<PathBuf> {
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("frecency.json");
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    for attempt in 0..100u32 {
        let candidate_name = if attempt == 0 {
            format!("{base_name}.corrupt.{ts}")
        } else {
            format!("{base_name}.corrupt.{ts}.{attempt}")
        };
        let candidate = path.with_file_name(candidate_name);
        if !candidate.exists() {
            fs::rename(path, &candidate)?;
            return Ok(candidate);
        }
    }

    let fallback = path.with_file_name(format!("{base_name}.corrupt"));
    fs::rename(path, &fallback)?;
    Ok(fallback)
}

fn decay(score: f64, elapsed_secs: i64) -> f64 {
    if score <= 0.0 {
        return 0.0;
    }
    score * 0.5_f64.powf(elapsed_secs as f64 / HALF_LIFE_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn halves_score_every_seven_days() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000;
        store.record_at("app:safari", t0);
        assert!((store.score_at("app:safari", t0) - 1.0).abs() < 1e-6);

        let seven_days = 7 * 86_400;
        assert!((store.score_at("app:safari", t0 + seven_days) - 0.5).abs() < 1e-6);
        assert!((store.score_at("app:safari", t0 + 2 * seven_days) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn recent_uses_outrank_stale_uses() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000;
        for _ in 0..5 {
            store.record_at("old", t0);
        }
        let now = t0 + 35 * 86_400;
        store.record_at("recent", now);
        assert!(store.score_at("recent", now) > store.score_at("old", now));
    }

    #[test]
    fn tracks_per_query_picks_independently() {
        let mut store = FrecencyStore::default();
        let now = 1_700_000_000;
        store.record_with_query_at("app:calendar", Some(" C "), now);
        assert!((store.query_score_at("c", "app:calendar", now) - 1.0).abs() < 1e-6);
        assert_eq!(store.query_score_at("ch", "app:calendar", now), 0.0);
    }

    #[test]
    fn round_trips_json_atomically() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-frecency-test-{nanos}"));
        let path = dir.join("frecency.json");

        let mut store = FrecencyStore::default();
        store.record_with_query_at("app:terminal", Some("term"), 1_700_000_000);
        store.save_to(&path).unwrap();

        let (loaded, warning) = FrecencyStore::load_from_with_warning(&path);
        assert!(warning.is_none());
        assert_eq!(loaded, store);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn async_writer_coalesces_and_flushes_latest_snapshot() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-frecency-async-{nanos}"));
        let path = dir.join("frecency.json");

        let mut store = FrecencyStore::default();
        let mut writer = AsyncFrecencyWriter::new();
        for i in 0..5 {
            store.record_at(&format!("app:item{i}"), 1_700_000_000 + i);
            writer.enqueue(path.clone(), store.to_json().unwrap());
        }
        writer.flush();

        let (loaded, warning) = FrecencyStore::load_from_with_warning(&path);
        assert!(warning.is_none());
        assert_eq!(loaded, store);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_frecency_file_is_backed_up_not_wiped() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-frecency-corrupt-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("frecency.json");
        fs::write(&path, "{ not valid json").unwrap();

        let (mut store, warning) = FrecencyStore::load_from_with_warning(&path);
        assert!(store.entries.is_empty());
        assert!(warning.as_deref().unwrap_or("").contains("backed up to"));
        assert!(!path.exists());

        store.record_at("app:safari", 1_700_000_000);
        store.save_to(&path).unwrap();

        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).unwrap(),
            "{ not valid json"
        );

        let _ = fs::remove_dir_all(dir);
    }
}
