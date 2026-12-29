pub mod config;
pub mod frecency;
pub mod fuzzy;
pub mod search;
pub mod snippets;

use chrono::Local;
use config::{Config, HotkeySpec, Paths};
use frecency::FrecencyStore;
use search::{AppEntry, SearchResult, search_items};
use serde::Serialize;
use snippets::{RenderContext, Snippet, load_snippets, render_snippet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReloadReport {
    pub config_reloaded: bool,
    pub snippets_reloaded: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedConfigSnapshot {
    pub config: Config,
    pub parsed_hotkey: HotkeySpec,
    pub config_file: PathBuf,
    pub snippets_file: PathBuf,
    pub frecency_file: PathBuf,
}

pub struct Engine {
    paths: Paths,
    config: Config,
    apps: Vec<AppEntry>,
    snippets: Vec<Snippet>,
    frecency: FrecencyStore,
    config_mtime: Option<SystemTime>,
    snippets_mtime: Option<SystemTime>,
}

impl Engine {
    pub fn from_env() -> Self {
        Self::new(Paths::from_env())
    }

    pub fn new(paths: Paths) -> Self {
        let config_file = paths.config_file();
        let config_mtime = file_mtime(&config_file);
        let config = Config::load_from(&config_file).unwrap_or_default();

        let snippets_file = config.resolved_snippets_path(&paths);
        let snippets_mtime = file_mtime(&snippets_file);
        let snippets = load_snippets(&snippets_file).unwrap_or_default();

        let frecency = FrecencyStore::load_from(&paths.frecency_file());

        Self {
            paths,
            config,
            apps: Vec::new(),
            snippets,
            frecency,
            config_mtime,
            snippets_mtime,
        }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn config_snapshot(&self) -> ResolvedConfigSnapshot {
        let parsed_hotkey = self
            .config
            .parsed_hotkey()
            .unwrap_or_else(|_| Config::default().parsed_hotkey().expect("default hotkey valid"));
        ResolvedConfigSnapshot {
            config: self.config.clone(),
            parsed_hotkey,
            config_file: self.paths.config_file(),
            snippets_file: self.config.resolved_snippets_path(&self.paths),
            frecency_file: self.paths.frecency_file(),
        }
    }

    pub fn effective_app_dirs(&self, platform_defaults: &[String]) -> Vec<PathBuf> {
        self.config
            .effective_app_dirs(&self.paths, platform_defaults)
    }

    pub fn set_apps(&mut self, apps: Vec<AppEntry>) {
        self.apps = apps;
    }

    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn reload_if_changed(&mut self) -> ReloadReport {
        self.reload(false)
    }

    pub fn force_reload(&mut self) -> ReloadReport {
        self.reload(true)
    }

    fn reload(&mut self, force: bool) -> ReloadReport {
        let mut report = ReloadReport {
            config_reloaded: false,
            snippets_reloaded: false,
            warning: None,
        };

        let config_file = self.paths.config_file();
        let current_cfg_mtime = file_mtime(&config_file);
        let prev_snippets_file = self.config.resolved_snippets_path(&self.paths);

        if force || current_cfg_mtime != self.config_mtime {
            self.config_mtime = current_cfg_mtime;
            match Config::load_from(&config_file) {
                Ok(cfg) => {
                    self.config = cfg;
                    report.config_reloaded = true;
                }
                Err(err) => {
                    report.warning = Some(err);
                }
            }
        }

        let snippets_file = self.config.resolved_snippets_path(&self.paths);
        let current_snip_mtime = file_mtime(&snippets_file);
        let snippets_path_changed = snippets_file != prev_snippets_file;

        if force || snippets_path_changed || current_snip_mtime != self.snippets_mtime {
            self.snippets_mtime = current_snip_mtime;
            match load_snippets(&snippets_file) {
                Ok(snips) => {
                    self.snippets = snips;
                    report.snippets_reloaded = true;
                }
                Err(err) => {
                    if report.warning.is_none() {
                        report.warning = Some(err);
                    }
                }
            }
        }

        report
    }

    pub fn search(&self, query: &str, limit: Option<usize>) -> Vec<SearchResult> {
        let max = limit.unwrap_or(self.config.appearance.max_results);
        search_items(
            query,
            &self.apps,
            &self.snippets,
            &self.frecency,
            now_unix_secs(),
            max,
        )
    }

    pub fn record_use(&mut self, item_id: &str) {
        self.frecency.record_at(item_id, now_unix_secs());
        let _ = self.frecency.save_to(&self.paths.frecency_file());
    }

    pub fn render_snippet(&self, snippet_index: usize, clipboard: Option<&str>) -> Option<String> {
        let snippet = self.snippets.get(snippet_index)?;
        let ctx = RenderContext {
            clipboard,
            now: Local::now(),
        };
        Some(render_snippet(&snippet.content, &ctx))
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temp_paths(label: &str) -> (PathBuf, Paths) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("glint-engine-test-{label}-{nanos}"));
        let cfg = root.join("config");
        let data = root.join("data");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&data).unwrap();
        (root.clone(), Paths::from_roots(cfg, data, Some(root)))
    }

    #[test]
    fn engine_searches_records_frecency_and_reloads_snippets() {
        let (root, paths) = temp_paths("lifecycle");
        fs::write(
            paths.default_snippets_file(),
            r#"
[[snippet]]
name = "Greeting"
keyword = "hi"
content = "Hello {{clipboard}}!"
"#,
        )
        .unwrap();

        let mut engine = Engine::new(paths.clone());
        engine.set_apps(vec![
            AppEntry {
                id: "com.apple.Notes".into(),
                name: "Notes".into(),
                path: "/System/Applications/Notes.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "com.apple.Mail".into(),
                name: "Mail".into(),
                path: "/System/Applications/Mail.app".into(),
                is_running: false,
                keywords: vec![],
            },
        ]);

        let res = engine.search("hi", None);
        assert_eq!(res[0].title, "Greeting");
        assert_eq!(
            engine.render_snippet(res[0].snippet_index.unwrap(), Some("world")),
            Some("Hello world!".to_string())
        );

        engine.record_use("com.apple.Notes");
        let empty = engine.search("", None);
        assert_eq!(empty[0].title, "Notes");

        // Verify frecency persisted to disk
        let engine2 = Engine::new(paths);
        assert!(engine2.frecency.score_at("com.apple.Notes", now_unix_secs()) > 0.5);

        let _ = fs::remove_dir_all(root);
    }
}
