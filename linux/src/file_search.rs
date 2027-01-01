use glint_core::search::FileEntry;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_CANDIDATES: usize = 180;
const EARLY_SNAPSHOT_THRESHOLD: usize = 24;
const MAX_DEPTH: usize = 6;
const MAX_VISITED: usize = 60_000;

const NOISY_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".build",
    "__pycache__",
    ".cache",
    "Trash",
    ".cargo",
    ".rustup",
    ".npm",
    ".pnpm-store",
    ".venv",
    "venv",
    ".mypy_cache",
    ".pytest_cache",
    ".next",
    ".nuxt",
    "dist",
    "pkg",
];

#[derive(Clone)]
pub struct FileSearcher {
    generation: Arc<AtomicU64>,
}

impl FileSearcher {
    pub fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Starts a cancellable background file search. `on_snapshot` is invoked on the worker
    /// thread at most twice (an early snapshot once matches accumulate, plus a final snapshot)
    /// unless superseded by a newer generation.
    pub fn start_search<F>(
        &self,
        query: String,
        dirs: Vec<PathBuf>,
        home_dir: Option<PathBuf>,
        expected_gen: u64,
        on_snapshot: F,
    ) where
        F: Fn(u64, Vec<FileEntry>, bool) + Send + 'static,
    {
        let generation = Arc::clone(&self.generation);
        std::thread::spawn(move || {
            if generation.load(Ordering::SeqCst) != expected_gen {
                return;
            }

            let trimmed = query.trim();
            if trimmed.is_empty() {
                on_snapshot(expected_gen, Vec::new(), true);
                return;
            }

            if let Some(direct) = resolve_direct_path(trimmed, home_dir.as_deref()) {
                if generation.load(Ordering::SeqCst) == expected_gen {
                    on_snapshot(expected_gen, direct, true);
                }
                return;
            }

            let tokens: Vec<String> = trimmed
                .split_whitespace()
                .map(|t| t.to_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
            if tokens.is_empty() {
                on_snapshot(expected_gen, Vec::new(), true);
                return;
            }

            let allow_hidden = trimmed.starts_with('.');
            let explicit_noisy: HashSet<&str> = NOISY_DIR_NAMES
                .iter()
                .copied()
                .filter(|&name| {
                    dirs.iter()
                        .any(|d| d.components().any(|c| c.as_os_str() == name))
                })
                .collect();

            let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
            let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
            for dir in dirs {
                if dir.is_dir() && seen_dirs.insert(dir.clone()) {
                    queue.push_back((dir, 0));
                }
            }

            let mut collected: Vec<FileEntry> = Vec::with_capacity(64);
            let mut seen_paths: HashSet<PathBuf> = HashSet::new();
            let mut visited = 0usize;
            let mut sent_early = false;

            while let Some((dir, depth)) = queue.pop_front() {
                if generation.load(Ordering::Relaxed) != expected_gen {
                    return;
                }
                if collected.len() >= MAX_CANDIDATES || visited >= MAX_VISITED {
                    break;
                }

                let Ok(read_dir) = fs::read_dir(&dir) else {
                    continue;
                };

                for entry in read_dir.flatten() {
                    visited += 1;
                    if (visited & 0x3f) == 0 && generation.load(Ordering::Relaxed) != expected_gen {
                        return;
                    }
                    if collected.len() >= MAX_CANDIDATES || visited >= MAX_VISITED {
                        break;
                    }

                    let file_name_os = entry.file_name();
                    let Some(file_name) = file_name_os.to_str() else {
                        continue;
                    };

                    if !allow_hidden && file_name.starts_with('.') {
                        continue;
                    }

                    let Ok(file_type) = entry.file_type() else {
                        continue;
                    };
                    let is_dir = file_type.is_dir();
                    let is_symlink = file_type.is_symlink();

                    if is_dir
                        && NOISY_DIR_NAMES.contains(&file_name)
                        && !explicit_noisy.contains(file_name)
                    {
                        continue;
                    }

                    let path = entry.path();
                    let name_lower = file_name.to_lowercase();
                    if tokens.iter().all(|tok| name_lower.contains(tok.as_str()))
                        && seen_paths.insert(path.clone())
                    {
                        collected.push(make_file_entry(&path, is_dir, home_dir.as_deref()));

                        if !sent_early && collected.len() >= EARLY_SNAPSHOT_THRESHOLD {
                            sent_early = true;
                            if generation.load(Ordering::SeqCst) == expected_gen {
                                on_snapshot(expected_gen, collected.clone(), false);
                            } else {
                                return;
                            }
                        }
                    }

                    if is_dir && !is_symlink && depth + 1 < MAX_DEPTH {
                        queue.push_back((path, depth + 1));
                    }
                }
            }

            if generation.load(Ordering::SeqCst) == expected_gen {
                on_snapshot(expected_gen, collected, true);
            }
        });
    }
}

impl Default for FileSearcher {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_direct_path_query(trimmed: &str) -> bool {
    trimmed.starts_with('/') || trimmed.starts_with("~/") || trimmed == "~"
}

pub fn resolve_direct_path(raw_query: &str, home_dir: Option<&Path>) -> Option<Vec<FileEntry>> {
    let trimmed = raw_query.trim();
    if !is_direct_path_query(trimmed) {
        return None;
    }

    let expanded = if trimmed == "~" {
        home_dir?.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir?.join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    let meta = fs::metadata(&expanded).ok()?;
    Some(vec![make_file_entry(&expanded, meta.is_dir(), home_dir)])
}

pub fn compact_parent_path(path: &Path, home_dir: Option<&Path>) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    if parent.as_os_str().is_empty() {
        return String::new();
    }
    if let Some(home) = home_dir {
        if parent == home {
            return "~".to_string();
        }
        if let Ok(rel) = parent.strip_prefix(home) {
            return format!("~/{}", rel.to_string_lossy());
        }
    }
    parent.to_string_lossy().into_owned()
}

fn make_file_entry(path: &Path, is_directory: bool, home_dir: Option<&Path>) -> FileEntry {
    let normalized = path.to_string_lossy().trim_end_matches('/').to_string();
    let normalized = if normalized.is_empty() {
        "/".to_string()
    } else {
        normalized
    };
    let name = Path::new(&normalized)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| normalized.clone());
    let parent = compact_parent_path(Path::new(&normalized), home_dir);

    FileEntry {
        path: normalized,
        name,
        parent,
        is_directory,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("glint-linux-filesearch-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_direct_paths_and_compacts_home_prefix() {
        let root = temp_root("direct");
        let docs = root.join("Documents");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("notes.md");
        fs::write(&note, "hello").unwrap();

        let direct = resolve_direct_path("~/Documents/notes.md", Some(&root)).unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].name, "notes.md");
        assert_eq!(direct[0].parent, "~/Documents");
        assert!(!direct[0].is_directory);

        let home_entry = resolve_direct_path("~", Some(&root)).unwrap();
        assert_eq!(home_entry.len(), 1);
        assert!(home_entry[0].is_directory);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn bfs_search_skips_noisy_and_hidden_dirs_by_default() {
        let root = temp_root("bfs");
        fs::create_dir_all(root.join("Projects/glint")).unwrap();
        fs::create_dir_all(root.join("Projects/glint/node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".hidden_dir")).unwrap();
        fs::write(root.join("Projects/glint/report_alpha.txt"), "ok").unwrap();
        fs::write(
            root.join("Projects/glint/node_modules/pkg/report_alpha.txt"),
            "skip",
        )
        .unwrap();
        fs::write(root.join(".hidden_dir/report_alpha.txt"), "skip").unwrap();
        fs::write(root.join(".report_hidden"), "hidden").unwrap();

        let searcher = FileSearcher::new();
        let search_gen = searcher.cancel();
        let (tx, rx) = mpsc::channel();
        searcher.start_search(
            "report".into(),
            vec![root.clone()],
            Some(root.clone()),
            search_gen,
            move |_, entries, is_final| {
                if is_final {
                    let _ = tx.send(entries);
                }
            },
        );
        let found = rx.recv().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "report_alpha.txt");
        assert_eq!(found[0].parent, "~/Projects/glint");

        // Dot-prefixed query allows hidden files.
        let search_gen2 = searcher.cancel();
        let (tx2, rx2) = mpsc::channel();
        searcher.start_search(
            ".report".into(),
            vec![root.clone()],
            Some(root.clone()),
            search_gen2,
            move |_, entries, is_final| {
                if is_final {
                    let _ = tx2.send(entries);
                }
            },
        );
        let found_hidden = rx2.recv().unwrap();
        assert_eq!(found_hidden.len(), 1);
        assert_eq!(found_hidden[0].name, ".report_hidden");

        let _ = fs::remove_dir_all(root);
    }
}
