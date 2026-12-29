use crate::frecency::FrecencyStore;
use crate::fuzzy::fuzzy_match;
use crate::snippets::IndexedSnippet;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const TIER_FRONTMOST_DEMOTED: u8 = 0;
const TIER_NORMAL: u8 = 1;
const TIER_EXACT_KEYWORD: u8 = 2;

/// 15-minute half-life for OS-wide activation recency in empty-query suggestions.
const ACTIVATION_HALF_LIFE_SECS: f64 = 15.0 * 60.0;
const ACTIVATION_MAX_AGE_SECS: i64 = 6 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub is_running: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub parent: String,
    #[serde(default)]
    pub is_directory: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    App,
    Snippet,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub path: Option<String>,
    pub is_running: bool,
    #[serde(default)]
    pub is_directory: bool,
    pub keyword: Option<String>,
    pub match_indices: Vec<usize>,
    pub score: i64,
}

struct RankedResult {
    tier: u8,
    recency_tiebreaker: i64,
    result: SearchResult,
}

#[allow(clippy::too_many_arguments)]
pub fn search_items(
    raw_query: &str,
    apps: &[AppEntry],
    snippets: &[IndexedSnippet],
    frecency: &FrecencyStore,
    recent_activations: &HashMap<String, i64>,
    frontmost_app_id: Option<&str>,
    now_secs: i64,
    limit: usize,
) -> Vec<SearchResult> {
    if limit == 0 {
        return Vec::new();
    }

    let trimmed = raw_query.trim_start();
    let (snippets_only, query) = if let Some(rest) = trimmed.strip_prefix(';') {
        (true, rest.trim())
    } else {
        (false, trimmed.trim())
    };

    let mut ranked = Vec::new();

    if !snippets_only {
        for app in apps {
            let frecency_score = frecency.score_at(&app.id, now_secs);
            let activated_at = recent_activations.get(&app.id).copied().unwrap_or(0);

            if query.is_empty() {
                let frecency_bonus = empty_query_frecency_bonus(frecency_score);
                let running_bonus = if app.is_running { 45 } else { 0 };
                let activation_bonus = activation_recency_bonus(activated_at, now_secs);
                let tier = if frontmost_app_id == Some(app.id.as_str()) {
                    TIER_FRONTMOST_DEMOTED
                } else {
                    TIER_NORMAL
                };

                ranked.push(RankedResult {
                    tier,
                    recency_tiebreaker: activated_at,
                    result: SearchResult {
                        id: app.id.clone(),
                        kind: ItemKind::App,
                        title: app.name.clone(),
                        subtitle: app.path.clone(),
                        path: Some(app.path.clone()),
                        is_running: app.is_running,
                        is_directory: false,
                        keyword: None,
                        match_indices: Vec::new(),
                        score: frecency_bonus + running_bonus + activation_bonus,
                    },
                });
                continue;
            }

            let name_match = fuzzy_match(query, &app.name);
            let best_keyword_score = app
                .keywords
                .iter()
                .filter_map(|kw| fuzzy_match(query, kw).map(|m| m.score - 12))
                .max();

            let (base_score, match_indices) = match (name_match, best_keyword_score) {
                (Some(nm), Some(ks)) if ks > nm.score => (ks, Vec::new()),
                (Some(nm), _) => (nm.score, nm.positions),
                (None, Some(ks)) => (ks, Vec::new()),
                (None, None) => continue,
            };

            let frecency_bonus = active_query_frecency_bonus(frecency_score);
            let query_pick_bonus =
                query_pick_bonus_for(frecency.query_score_at(query, &app.id, now_secs));
            let running_bonus = if app.is_running { 10 } else { 0 };

            ranked.push(RankedResult {
                tier: TIER_NORMAL,
                recency_tiebreaker: activated_at,
                result: SearchResult {
                    id: app.id.clone(),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.path.clone(),
                    path: Some(app.path.clone()),
                    is_running: app.is_running,
                    is_directory: false,
                    keyword: None,
                    match_indices,
                    score: base_score + frecency_bonus + query_pick_bonus + running_bonus,
                },
            });
        }
    }

    for entry in snippets {
        let snippet = &entry.snippet;
        let frecency_score = frecency.score_at(&entry.id, now_secs);
        let keyword = snippet.normalized_keyword().map(str::to_string);

        if query.is_empty() {
            let frecency_bonus = empty_query_frecency_bonus(frecency_score);
            if !snippets_only && frecency_bonus == 0 {
                continue;
            }
            ranked.push(RankedResult {
                tier: TIER_NORMAL,
                recency_tiebreaker: 0,
                result: SearchResult {
                    id: entry.id.clone(),
                    kind: ItemKind::Snippet,
                    title: snippet.name.clone(),
                    subtitle: snippet.preview(),
                    path: None,
                    is_running: false,
                    is_directory: false,
                    keyword,
                    match_indices: Vec::new(),
                    score: frecency_bonus,
                },
            });
            continue;
        }

        let name_match = fuzzy_match(query, &snippet.name);
        let exact_keyword = keyword
            .as_deref()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(query));

        let keyword_fuzzy_score = if exact_keyword {
            Some(900)
        } else {
            keyword
                .as_deref()
                .and_then(|kw| fuzzy_match(query, kw).map(|m| m.score + 32))
        };

        let (base_score, match_indices) = match (name_match, keyword_fuzzy_score) {
            (Some(nm), Some(ks)) if ks > nm.score => (ks, nm.positions),
            (Some(nm), _) => (nm.score, nm.positions),
            (None, Some(ks)) => (ks, Vec::new()),
            (None, None) => continue,
        };

        let tier = if exact_keyword {
            TIER_EXACT_KEYWORD
        } else {
            TIER_NORMAL
        };
        let frecency_bonus = active_query_frecency_bonus(frecency_score);
        let query_pick_bonus =
            query_pick_bonus_for(frecency.query_score_at(query, &entry.id, now_secs));

        ranked.push(RankedResult {
            tier,
            recency_tiebreaker: 0,
            result: SearchResult {
                id: entry.id.clone(),
                kind: ItemKind::Snippet,
                title: snippet.name.clone(),
                subtitle: snippet.preview(),
                path: None,
                is_running: false,
                is_directory: false,
                keyword,
                match_indices,
                score: base_score + frecency_bonus + query_pick_bonus,
            },
        });
    }

    ranked.sort_by(|a, b| {
        b.tier
            .cmp(&a.tier)
            .then_with(|| b.result.score.cmp(&a.result.score))
            .then_with(|| b.recency_tiebreaker.cmp(&a.recency_tiebreaker))
            .then_with(|| b.result.is_running.cmp(&a.result.is_running))
            .then_with(|| {
                a.result
                    .title
                    .to_lowercase()
                    .cmp(&b.result.title.to_lowercase())
            })
    });
    ranked.truncate(limit);
    ranked.into_iter().map(|r| r.result).collect()
}

pub fn rank_file_results(
    raw_query: &str,
    files: &[FileEntry],
    frecency: &FrecencyStore,
    now_secs: i64,
    limit: usize,
) -> Vec<SearchResult> {
    if limit == 0 {
        return Vec::new();
    }

    let query = raw_query.trim();
    if query.is_empty() {
        return Vec::new();
    }

    let mut ranked = Vec::new();
    for file in files {
        let id = format!("file:{}", file.path);
        let compact_full = if file.parent == "~" {
            format!("~/{}", file.name)
        } else if file.parent == "/" {
            format!("/{}", file.name)
        } else {
            format!("{}/{}", file.parent, file.name)
        };

        let name_match = fuzzy_match(query, &file.name);
        let path_match = if name_match.is_none() {
            let direct_exact = query == "~" && file.path.ends_with(&file.name);
            if direct_exact {
                Some(350)
            } else {
                fuzzy_match(query, &compact_full)
                    .or_else(|| fuzzy_match(query, &file.path))
                    .map(|m| m.score - 20)
            }
        } else {
            None
        };

        let (base_score, match_indices) = match (name_match, path_match) {
            (Some(nm), _) => (nm.score, nm.positions),
            (None, Some(ps)) => (ps, Vec::new()),
            (None, None) => continue,
        };

        let frecency_bonus = active_query_frecency_bonus(frecency.score_at(&id, now_secs));
        let query_pick_bonus = query_pick_bonus_for(frecency.query_score_at(query, &id, now_secs));
        // Mild depth preference so files closer to the search root win close ties.
        let depth_penalty = (file.path.matches('/').count() as i64).min(12) * 2;

        ranked.push(SearchResult {
            id,
            kind: ItemKind::File,
            title: file.name.clone(),
            subtitle: file.parent.clone(),
            path: Some(file.path.clone()),
            is_running: false,
            is_directory: file.is_directory,
            keyword: None,
            match_indices,
            score: base_score + frecency_bonus + query_pick_bonus - depth_penalty,
        });
    }

    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.subtitle.len().cmp(&b.subtitle.len()))
    });
    ranked.truncate(limit);
    ranked
}

fn activation_recency_bonus(activated_at: i64, now_secs: i64) -> i64 {
    if activated_at <= 0 {
        return 0;
    }
    let age = (now_secs - activated_at).max(0);
    if age > ACTIVATION_MAX_AGE_SECS {
        return 0;
    }
    (120.0 * 0.5_f64.powf(age as f64 / ACTIVATION_HALF_LIFE_SECS)).round() as i64
}

fn empty_query_frecency_bonus(frecency: f64) -> i64 {
    if frecency <= 0.0 {
        return 0;
    }
    ((frecency + 1.0).ln() * 65.0).round() as i64
}

/// Capped frecency boost during active search so usage history breaks close ties
/// without overpowering stronger prefix/boundary matches.
fn active_query_frecency_bonus(frecency: f64) -> i64 {
    if frecency <= 0.0 {
        return 0;
    }
    ((frecency + 1.0).ln() * 14.0).round().min(36.0) as i64
}

/// Boost when the user previously chose this exact item for the exact same query.
fn query_pick_bonus_for(query_score: f64) -> i64 {
    if query_score <= 0.0 {
        return 0;
    }
    ((query_score + 1.0).ln() * 32.0).round().min(65.0) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snippets::{Snippet, index_snippets};

    fn sample_apps() -> Vec<AppEntry> {
        vec![
            AppEntry {
                id: "com.apple.Safari".into(),
                name: "Safari".into(),
                path: "/Applications/Safari.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "com.apple.Terminal".into(),
                name: "Terminal".into(),
                path: "/System/Applications/Utilities/Terminal.app".into(),
                is_running: true,
                keywords: vec![],
            },
            AppEntry {
                id: "com.microsoft.VSCode".into(),
                name: "Visual Studio Code".into(),
                path: "/Applications/Visual Studio Code.app".into(),
                is_running: false,
                keywords: vec!["Code".into()],
            },
        ]
    }

    fn sample_snippets() -> Vec<IndexedSnippet> {
        index_snippets(vec![
            Snippet {
                name: "Email Sign-off".into(),
                keyword: Some("sig".into()),
                content: "Best,\nDaniel".into(),
            },
            Snippet {
                name: "Today ISO".into(),
                keyword: Some("today".into()),
                content: "{{date}}".into(),
            },
        ])
    }

    #[test]
    fn empty_query_prioritizes_frecency_and_running_apps() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;
        frecency.record_at("com.apple.Safari", now);
        frecency.record_at("com.apple.Safari", now);

        let results = search_items("", &apps, &snippets, &frecency, &activations, None, now, 8);
        assert_eq!(results[0].title, "Safari");
        assert_eq!(results[1].title, "Terminal");
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn empty_query_demotes_frontmost_app_and_ranks_recently_activated_first() {
        let apps = sample_apps();
        let frecency = FrecencyStore::default();
        let now = 1_700_000_000;
        let mut activations = HashMap::new();
        activations.insert("com.apple.Terminal".to_string(), now - 5);
        activations.insert("com.microsoft.VSCode".to_string(), now - 20);

        // Terminal is currently frontmost -> demoted so VS Code (previous app) sits at #1.
        let results = search_items(
            "",
            &apps,
            &[],
            &frecency,
            &activations,
            Some("com.apple.Terminal"),
            now,
            8,
        );
        assert_eq!(results[0].title, "Visual Studio Code");
        assert_eq!(results.last().unwrap().title, "Terminal");

        // When typing an explicit query, frontmost app is NOT demoted.
        let explicit = search_items(
            "term",
            &apps,
            &[],
            &frecency,
            &activations,
            Some("com.apple.Terminal"),
            now,
            8,
        );
        assert_eq!(explicit[0].title, "Terminal");
    }

    #[test]
    fn per_query_memory_lifts_chosen_app_without_affecting_other_queries() {
        let apps = vec![
            AppEntry {
                id: "app:chrome".into(),
                name: "Chrome".into(),
                path: "/Applications/Google Chrome.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "app:calendar".into(),
                name: "Calendar".into(),
                path: "/System/Applications/Calendar.app".into(),
                is_running: false,
                keywords: vec![],
            },
        ];
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;

        // User picks Calendar twice for "c".
        frecency.record_with_query_at("app:calendar", Some("c"), now);
        frecency.record_with_query_at("app:calendar", Some("c"), now);

        let for_c = search_items("c", &apps, &[], &frecency, &activations, None, now, 8);
        assert_eq!(for_c[0].title, "Calendar");

        // Typing "ch" still cleanly resolves to Chrome.
        let for_ch = search_items("ch", &apps, &[], &frecency, &activations, None, now, 8);
        assert_eq!(for_ch[0].title, "Chrome");
    }

    #[test]
    fn semicolon_filters_to_snippets_only() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let frecency = FrecencyStore::default();
        let activations = HashMap::new();

        let all = search_items(
            ";",
            &apps,
            &snippets,
            &frecency,
            &activations,
            None,
            1_700_000_000,
            8,
        );
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|r| r.kind == ItemKind::Snippet));

        let filtered = search_items(
            ";tod",
            &apps,
            &snippets,
            &frecency,
            &activations,
            None,
            1_700_000_000,
            8,
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title, "Today ISO");
    }

    #[test]
    fn exact_snippet_keyword_always_beats_heavily_used_running_app() {
        let apps = sample_apps();
        let snippets = index_snippets(vec![Snippet {
            name: "Terminal Greeting".into(),
            keyword: Some("terminal".into()),
            content: "echo hi".into(),
        }]);
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;
        for day in 0..10 {
            for _ in 0..5 {
                frecency.record_at("com.apple.Terminal", now - day * 86_400);
            }
        }

        let results = search_items(
            "terminal",
            &apps,
            &snippets,
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(results[0].kind, ItemKind::Snippet);
        assert_eq!(results[0].title, "Terminal Greeting");
        assert_eq!(results[1].title, "Terminal");
    }

    #[test]
    fn prefix_match_beats_weak_middle_match_even_with_frecency() {
        let apps = vec![
            AppEntry {
                id: "com.apple.Notes".into(),
                name: "Notes".into(),
                path: "/System/Applications/Notes.app".into(),
                is_running: true,
                keywords: vec![],
            },
            AppEntry {
                id: "com.apple.Terminal".into(),
                name: "Terminal".into(),
                path: "/System/Applications/Utilities/Terminal.app".into(),
                is_running: false,
                keywords: vec![],
            },
        ];
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;
        for day in 0..14 {
            frecency.record_at("com.apple.Notes", now - day * 86_400);
        }

        let results = search_items("te", &apps, &[], &frecency, &activations, None, now, 8);
        assert_eq!(results[0].title, "Terminal");
        assert_eq!(results[1].title, "Notes");
    }

    #[test]
    fn matches_app_alias_keywords() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let frecency = FrecencyStore::default();
        let activations = HashMap::new();

        let results = search_items(
            "code",
            &apps,
            &snippets,
            &frecency,
            &activations,
            None,
            1_700_000_000,
            8,
        );
        assert_eq!(results[0].title, "Visual Studio Code");
    }

    #[test]
    fn ranks_fallback_file_results_by_fuzzy_quality_and_depth() {
        let files = vec![
            FileEntry {
                path: "/Users/daniel/a/b/c/d/my_budget_notes.txt".into(),
                name: "my_budget_notes.txt".into(),
                parent: "~/a/b/c/d".into(),
                is_directory: false,
            },
            FileEntry {
                path: "/Users/daniel/Documents/Budget.xlsx".into(),
                name: "Budget.xlsx".into(),
                parent: "~/Documents".into(),
                is_directory: false,
            },
            FileEntry {
                path: "/Users/daniel/Documents/Café Menu.pdf".into(),
                name: "Café Menu.pdf".into(),
                parent: "~/Documents".into(),
                is_directory: false,
            },
        ];
        let frecency = FrecencyStore::default();

        let budget = rank_file_results("budget", &files, &frecency, 1_700_000_000, 8);
        assert_eq!(budget.len(), 2);
        assert_eq!(budget[0].kind, ItemKind::File);
        assert_eq!(budget[0].title, "Budget.xlsx");
        assert_eq!(budget[0].match_indices, vec![0, 1, 2, 3, 4, 5]);

        let cafe = rank_file_results("cafe", &files, &frecency, 1_700_000_000, 8);
        assert_eq!(cafe.len(), 1);
        assert_eq!(cafe[0].title, "Café Menu.pdf");
    }
}
