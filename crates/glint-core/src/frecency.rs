use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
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
        if !path.exists() {
            return (Self::default(), None);
        }

        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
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

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = serde_json::to_string_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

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

    pub fn query_score_at(&self, raw_query: &str, id: &str, now_secs: i64) -> f64 {
        let Some(normalized) = normalize_query_key(raw_query) else {
            return 0.0;
        };
        let Some(picks) = self.query_picks.get(&normalized) else {
            return 0.0;
        };
        match picks.get(id) {
            Some(record) => decay(record.score, (now_secs - record.last_used).max(0)),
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

fn backup_corrupt_file(path: &Path) -> io::Result<std::path::PathBuf> {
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
