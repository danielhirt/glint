pub mod actions;
pub mod config;
pub mod frecency;
pub mod fuzzy;
pub mod search;
pub mod snippets;

use actions::{ActionRegistry, IndexedAction, SystemAction};
use chrono::Local;
use config::{Config, HotkeySpec, Paths};
use frecency::{AsyncFrecencyWriter, FrecencyStore};
use search::{AppEntry, FileEntry, IndexedApp, SearchResult, rank_file_results, search_indexed};
use serde::Serialize;
use snippets::{
    IndexedSnippet, RenderContext, Snippet, SnippetPayload, index_snippets, load_snippets,
    render_snippet, save_snippets,
};
use std::collections::{HashMap, HashSet};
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
    pub warning: Option<String>,
}

pub struct Engine {
    paths: Paths,
    config: Config,
    apps: Vec<IndexedApp>,
    extra_running_apps: Vec<IndexedApp>,
    snippets: Vec<IndexedSnippet>,
    actions: ActionRegistry,
    supported_action_keys: Option<HashSet<String>>,
    cached_active_actions: Vec<IndexedAction>,
    frecency: FrecencyStore,
    frecency_writer: AsyncFrecencyWriter,
    recent_activations: HashMap<String, i64>,
    frontmost_app_id: Option<String>,
    config_mtime: Option<SystemTime>,
    snippets_mtime: Option<SystemTime>,
    config_warning: Option<String>,
    snippets_warning: Option<String>,
    frecency_warning: Option<String>,
}

impl Engine {
    pub fn from_env() -> Self {
        Self::new(Paths::from_env())
    }

    pub fn new(paths: Paths) -> Self {
        let config_file = paths.config_file();
        let config_mtime = file_mtime(&config_file);
        let (config, config_warning) = match Config::load_with_warnings(&config_file) {
            Ok(loaded) => (loaded.config, join_warnings(&loaded.warnings)),
            Err(err) => (Config::default(), Some(err)),
        };

        let snippets_file = config.resolved_snippets_path(&paths);
        let snippets_mtime = file_mtime(&snippets_file);
        let (snippets, snippets_warning) = match load_snippets(&snippets_file) {
            Ok(snips) => (snips, None),
            Err(err) => (Vec::new(), Some(err)),
        };

        let (frecency, frecency_warning) =
            FrecencyStore::load_from_with_warning(&paths.frecency_file());

        let actions = ActionRegistry::builtin();
        let cached_active_actions = build_active_actions(&actions, None);

        Self {
            paths,
            config,
            apps: Vec::new(),
            extra_running_apps: Vec::new(),
            snippets,
            actions,
            supported_action_keys: None,
            cached_active_actions,
            frecency,
            frecency_writer: AsyncFrecencyWriter::new(),
            recent_activations: HashMap::new(),
            frontmost_app_id: None,
            config_mtime,
            snippets_mtime,
            config_warning,
            snippets_warning,
            frecency_warning,
        }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn active_warning(&self) -> Option<String> {
        let frecency_warning = if self.frecency_writer.has_succeeded_write() {
            None
        } else {
            self.frecency_warning.as_deref()
        };
        let parts: Vec<&str> = [
            self.config_warning.as_deref(),
            self.snippets_warning.as_deref(),
            frecency_warning,
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }

    pub fn config_snapshot(&self) -> ResolvedConfigSnapshot {
        let parsed_hotkey = self.config.parsed_hotkey().unwrap_or_else(|_| {
            Config::default()
                .parsed_hotkey()
                .expect("default hotkey valid")
        });
        ResolvedConfigSnapshot {
            config: self.config.clone(),
            parsed_hotkey,
            config_file: self.paths.config_file(),
            snippets_file: self.config.resolved_snippets_path(&self.paths),
            frecency_file: self.paths.frecency_file(),
            warning: self.active_warning(),
        }
    }

    pub fn effective_app_dirs(&self, platform_defaults: &[String]) -> Vec<PathBuf> {
        self.config
            .effective_app_dirs(&self.paths, platform_defaults)
    }

    pub fn effective_file_search_dirs(&self) -> Vec<PathBuf> {
        self.config.effective_file_search_dirs(&self.paths)
    }

    pub fn set_apps(&mut self, apps: Vec<AppEntry>) {
        self.apps = apps.into_iter().map(IndexedApp::from_entry).collect();
        self.extra_running_apps.clear();
    }

    /// Updates running state in-place across indexed apps without re-folding the full catalog,
    /// and replaces any extra running apps outside configured `app_dirs`.
    pub fn set_running_apps(
        &mut self,
        running_ids: &HashSet<String>,
        extra_running: Vec<AppEntry>,
    ) {
        let mut known_ids: HashSet<&str> = HashSet::with_capacity(self.apps.len());
        let mut known_paths: HashSet<&str> = HashSet::with_capacity(self.apps.len());
        for indexed in &mut self.apps {
            indexed.entry.is_running = running_ids.contains(&indexed.entry.id);
            known_ids.insert(&indexed.entry.id);
            known_paths.insert(&indexed.entry.path);
        }

        let mut extras = Vec::with_capacity(extra_running.len());
        let mut seen_extra_paths: HashSet<String> = HashSet::with_capacity(extra_running.len());
        for mut entry in extra_running {
            if known_ids.contains(entry.id.as_str())
                || known_paths.contains(entry.path.as_str())
                || !seen_extra_paths.insert(entry.path.clone())
            {
                continue;
            }
            entry.is_running = true;
            extras.push(IndexedApp::from_entry(entry));
        }
        self.extra_running_apps = extras;
    }

    pub fn record_activation(&mut self, app_id: &str) {
        self.recent_activations
            .insert(app_id.to_string(), now_unix_secs());
    }

    pub fn set_frontmost_app(&mut self, app_id: Option<String>) {
        self.frontmost_app_id = app_id;
    }

    pub fn snippets(&self) -> &[IndexedSnippet] {
        &self.snippets
    }

    pub fn snippet_uses_clipboard(&self, snippet_id: &str) -> bool {
        self.snippets
            .iter()
            .find(|s| s.id == snippet_id)
            .is_some_and(IndexedSnippet::uses_clipboard)
    }

    pub fn actions(&self) -> &[SystemAction] {
        self.actions.actions()
    }

    pub fn builtin_action_keys(&self) -> Vec<String> {
        self.actions.action_keys()
    }

    /// Limits searchable system actions to the keys supported by the active platform host.
    pub fn set_supported_action_keys(&mut self, keys: Vec<String>) {
        self.supported_action_keys = Some(keys.into_iter().collect());
        self.cached_active_actions =
            build_active_actions(&self.actions, self.supported_action_keys.as_ref());
    }

    pub fn register_action(&mut self, action: SystemAction) {
        self.actions.register(action);
        self.cached_active_actions =
            build_active_actions(&self.actions, self.supported_action_keys.as_ref());
    }

    pub fn get_action_by_id(&self, id: &str) -> Option<&SystemAction> {
        self.actions.get_by_id(id)
    }

    pub fn reload_if_changed(&mut self) -> ReloadReport {
        self.reload(false)
    }

    pub fn force_reload(&mut self) -> ReloadReport {
        self.reload(true)
    }

    fn reload(&mut self, force: bool) -> ReloadReport {
        let mut config_reloaded = false;
        let mut snippets_reloaded = false;

        let config_file = self.paths.config_file();
        let current_cfg_mtime = file_mtime(&config_file);
        let prev_snippets_file = self.config.resolved_snippets_path(&self.paths);

        if force || current_cfg_mtime != self.config_mtime {
            self.config_mtime = current_cfg_mtime;
            match Config::load_with_warnings(&config_file) {
                Ok(loaded) => {
                    self.config = loaded.config;
                    self.config_warning = join_warnings(&loaded.warnings);
                    config_reloaded = true;
                }
                Err(err) => {
                    self.config_warning = Some(err);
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
                    self.snippets_warning = None;
                    snippets_reloaded = true;
                }
                Err(err) => {
                    self.snippets_warning = Some(err);
                }
            }
        }

        ReloadReport {
            config_reloaded,
            snippets_reloaded,
            warning: self.active_warning(),
        }
    }

    pub fn search(&self, query: &str, limit: Option<usize>) -> Vec<SearchResult> {
        let max = limit.unwrap_or(self.config.appearance.max_results);
        search_indexed(
            query,
            &self.apps,
            &self.extra_running_apps,
            &self.snippets,
            &self.cached_active_actions,
            &self.frecency,
            &self.recent_activations,
            self.frontmost_app_id.as_deref(),
            now_unix_secs(),
            max,
        )
    }

    pub fn rank_files(
        &self,
        query: &str,
        files: &[FileEntry],
        limit: Option<usize>,
    ) -> Vec<SearchResult> {
        let max = limit.unwrap_or(self.config.appearance.max_results);
        rank_file_results(query, files, &self.frecency, now_unix_secs(), max)
    }

    pub fn record_use(&mut self, item_id: &str) {
        self.record_use_with_query(item_id, None);
    }

    pub fn record_use_with_query(&mut self, item_id: &str, query: Option<&str>) {
        self.frecency
            .record_with_query_at(item_id, query, now_unix_secs());
        self.frecency_writer.flush();
        if self.frecency.save_to(&self.paths.frecency_file()).is_ok() {
            self.frecency_warning = None;
        }
    }

    /// Updates frecency in memory immediately and persists `frecency.json` on a background
    /// coalescing writer thread so action execution never blocks on disk I/O.
    pub fn record_use_async(&mut self, item_id: &str) {
        self.record_use_with_query_async(item_id, None);
    }

    pub fn record_use_with_query_async(&mut self, item_id: &str, query: Option<&str>) {
        self.frecency
            .record_with_query_at(item_id, query, now_unix_secs());
        if let Ok(encoded) = self.frecency.to_json() {
            self.frecency_writer
                .enqueue(self.paths.frecency_file(), encoded);
        }
    }

    pub fn flush_frecency(&self) {
        self.frecency_writer.flush();
    }

    pub fn render_snippet_by_id(
        &self,
        snippet_id: &str,
        clipboard: Option<&str>,
    ) -> Option<String> {
        let entry = self.snippets.iter().find(|s| s.id == snippet_id)?;
        let ctx = RenderContext {
            clipboard,
            now: Local::now(),
        };
        Some(render_snippet(&entry.snippet.content, &ctx))
    }

    pub fn get_snippet_by_id(&self, snippet_id: &str) -> Option<SnippetPayload> {
        self.snippets
            .iter()
            .find(|s| s.id == snippet_id)
            .map(SnippetPayload::from)
    }

    pub fn create_snippet(
        &mut self,
        name: String,
        keyword: Option<String>,
        content: String,
    ) -> Result<SnippetPayload, String> {
        let new_snippet = Snippet::validated(name, keyword, content)?;
        let mut updated: Vec<Snippet> = self.snippets.iter().map(|s| s.snippet.clone()).collect();
        let target_idx = updated.len();
        updated.push(new_snippet);

        let snippets_file = self.config.resolved_snippets_path(&self.paths);
        save_snippets(&snippets_file, &updated)?;
        self.snippets = index_snippets(updated);
        self.snippets_mtime = file_mtime(&snippets_file);
        self.snippets_warning = None;

        Ok(SnippetPayload::from(&self.snippets[target_idx]))
    }

    pub fn update_snippet(
        &mut self,
        snippet_id: &str,
        name: String,
        keyword: Option<String>,
        content: String,
    ) -> Result<SnippetPayload, String> {
        let pos = self
            .snippets
            .iter()
            .position(|s| s.id == snippet_id)
            .ok_or_else(|| format!("snippet '{snippet_id}' not found"))?;
        let edited = Snippet::validated(name, keyword, content)?;

        let mut updated: Vec<Snippet> = self.snippets.iter().map(|s| s.snippet.clone()).collect();
        updated[pos] = edited;

        let snippets_file = self.config.resolved_snippets_path(&self.paths);
        save_snippets(&snippets_file, &updated)?;
        self.snippets = index_snippets(updated);
        self.snippets_mtime = file_mtime(&snippets_file);
        self.snippets_warning = None;

        let payload = SnippetPayload::from(&self.snippets[pos]);
        if self.frecency.rename_id(snippet_id, &payload.id) {
            self.frecency_writer.flush();
            let _ = self.frecency.save_to(&self.paths.frecency_file());
        }
        Ok(payload)
    }

    pub fn delete_snippet(&mut self, snippet_id: &str) -> Result<bool, String> {
        let Some(pos) = self.snippets.iter().position(|s| s.id == snippet_id) else {
            return Ok(false);
        };

        let mut updated: Vec<Snippet> = self.snippets.iter().map(|s| s.snippet.clone()).collect();
        updated.remove(pos);

        let snippets_file = self.config.resolved_snippets_path(&self.paths);
        save_snippets(&snippets_file, &updated)?;
        self.snippets = index_snippets(updated);
        self.snippets_mtime = file_mtime(&snippets_file);
        self.snippets_warning = None;
        Ok(true)
    }
}

fn build_active_actions(
    registry: &ActionRegistry,
    supported: Option<&HashSet<String>>,
) -> Vec<IndexedAction> {
    registry
        .actions()
        .iter()
        .filter(|a| supported.is_none_or(|keys| keys.contains(&a.action_key)))
        .cloned()
        .map(IndexedAction::from_action)
        .collect()
}

fn join_warnings(warnings: &[String]) -> Option<String> {
    if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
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
    fn engine_searches_records_frecency_and_renders_by_stable_id_across_reloads() {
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
        let greeting_id = res[0].id.clone();
        assert!(engine.snippet_uses_clipboard(&greeting_id));

        fs::write(
            paths.default_snippets_file(),
            r#"
[[snippet]]
name = "First"
keyword = "first"
content = "Wrong snippet"

[[snippet]]
name = "Greeting"
keyword = "hi"
content = "Hello {{clipboard}}!"
"#,
        )
        .unwrap();
        let report = engine.force_reload();
        assert!(report.snippets_reloaded);
        assert!(!engine.snippet_uses_clipboard("snippet:kw:first"));
        assert_eq!(
            engine.render_snippet_by_id(&greeting_id, Some("world")),
            Some("Hello world!".to_string())
        );

        engine.record_use_with_query("com.apple.Notes", Some("n"));
        let empty = engine.search("", None);
        assert_eq!(empty[0].title, "Notes");

        // Demoting frontmost app surfaces Mail first on empty query.
        engine.set_frontmost_app(Some("com.apple.Notes".into()));
        let demoted = engine.search("", None);
        assert_eq!(demoted[0].title, "Mail");

        let engine2 = Engine::new(paths);
        assert!(
            engine2
                .frecency
                .score_at("com.apple.Notes", now_unix_secs())
                > 0.5
        );
        assert!(
            engine2
                .frecency
                .query_score_at("n", "com.apple.Notes", now_unix_secs())
                > 0.5
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn engine_updates_running_apps_in_place_and_tracks_extras() {
        let (root, paths) = temp_paths("running-apps");
        let mut engine = Engine::new(paths);
        engine.set_apps(vec![
            AppEntry {
                id: "app:/Applications/Safari.app".into(),
                name: "Safari".into(),
                path: "/Applications/Safari.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "app:/System/Applications/Notes.app".into(),
                name: "Notes".into(),
                path: "/System/Applications/Notes.app".into(),
                is_running: false,
                keywords: vec![],
            },
        ]);

        let running_ids: HashSet<String> = ["app:/System/Applications/Notes.app".to_string()]
            .into_iter()
            .collect();
        engine.set_running_apps(
            &running_ids,
            vec![
                // Duplicate of an already-indexed app should be ignored.
                AppEntry {
                    id: "app:/System/Applications/Notes.app".into(),
                    name: "Notes".into(),
                    path: "/System/Applications/Notes.app".into(),
                    is_running: true,
                    keywords: vec![],
                },
                AppEntry {
                    id: "app:/opt/custom/Tool.app".into(),
                    name: "Custom Tool".into(),
                    path: "/opt/custom/Tool.app".into(),
                    is_running: true,
                    keywords: vec![],
                },
            ],
        );

        let empty = engine.search("", None);
        assert_eq!(empty.len(), 3);
        assert!(empty.iter().any(|r| r.title == "Notes" && r.is_running));
        assert!(empty.iter().any(|r| r.title == "Safari" && !r.is_running));
        assert!(
            empty
                .iter()
                .any(|r| r.title == "Custom Tool" && r.is_running)
        );

        let extra_match = engine.search("custom", None);
        assert_eq!(extra_match.len(), 1);
        assert_eq!(extra_match[0].title, "Custom Tool");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn startup_and_reload_config_warnings_persist_until_fixed() {
        let (root, paths) = temp_paths("warnings");
        fs::write(paths.config_file(), "hotkey = [unclosed").unwrap();

        let mut engine = Engine::new(paths.clone());
        assert!(engine.config_snapshot().warning.is_some());
        assert!(engine.reload_if_changed().warning.is_some());
        assert!(engine.reload_if_changed().warning.is_some());

        fs::write(paths.config_file(), "hotkey = \"cmd+shift+k\"\n").unwrap();
        let fixed = engine.force_reload();
        assert!(fixed.config_reloaded);
        assert!(fixed.warning.is_none());
        assert!(engine.config_snapshot().warning.is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn engine_creates_updates_and_deletes_snippets_persisting_toml_and_frecency() {
        let (root, paths) = temp_paths("snippet-crud");
        let mut engine = Engine::new(paths.clone());

        // Validation rejects empty name or content.
        assert!(
            engine
                .create_snippet("   ".into(), None, "body".into())
                .is_err()
        );
        assert!(
            engine
                .create_snippet("Valid".into(), None, String::new())
                .is_err()
        );

        let created = engine
            .create_snippet(
                "Email Sign-off".into(),
                Some("sig".into()),
                "Best,\nDaniel".into(),
            )
            .unwrap();
        assert_eq!(created.id, "snippet:kw:sig");
        assert_eq!(engine.get_snippet_by_id(&created.id), Some(created.clone()));

        engine.record_use_with_query(&created.id, Some("sig"));

        let updated = engine
            .update_snippet(
                &created.id,
                "Work Sign-off".into(),
                Some("wsig".into()),
                "Thanks,\nDaniel".into(),
            )
            .unwrap();
        assert_eq!(updated.id, "snippet:kw:wsig");
        assert!(engine.frecency.score_at(&updated.id, now_unix_secs()) > 0.5);

        // Fresh engine sees persisted TOML update immediately.
        let reloaded = Engine::new(paths.clone());
        assert_eq!(
            reloaded.get_snippet_by_id(&updated.id),
            Some(updated.clone())
        );

        assert!(engine.delete_snippet(&updated.id).unwrap());
        assert!(!engine.delete_snippet(&updated.id).unwrap());
        assert!(engine.snippets().is_empty());

        let reloaded_after_delete = Engine::new(paths);
        assert!(reloaded_after_delete.snippets().is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn engine_filters_system_actions_by_host_supported_keys() {
        let (root, paths) = temp_paths("supported-actions");
        let mut engine = Engine::new(paths);
        engine.set_supported_action_keys(vec!["sleep".to_string()]);

        assert_eq!(engine.search("sleep", None).len(), 1);
        assert!(engine.search("empty trash", None).is_empty());
        assert!(engine.search("close all", None).is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_async_frecency_write_preserves_existing_warning_until_save_succeeds() {
        let (root, paths) = temp_paths("async-warning");
        // Make frecency_file a directory so both startup read and async save fail cleanly.
        fs::create_dir_all(paths.frecency_file()).unwrap();

        let mut engine = Engine::new(paths.clone());
        assert!(engine.active_warning().is_some());

        engine.record_use_with_query_async("com.apple.Safari", Some("saf"));
        engine.flush_frecency();
        assert!(
            engine.active_warning().is_some(),
            "failed background write must not clear frecency warning"
        );

        // Remove the blocking directory so the next async write succeeds and clears the warning.
        fs::remove_dir(paths.frecency_file()).unwrap();
        engine.record_use_with_query_async("com.apple.Safari", Some("saf"));
        engine.flush_frecency();
        assert!(engine.active_warning().is_none());

        let _ = fs::remove_dir_all(root);
    }
}
