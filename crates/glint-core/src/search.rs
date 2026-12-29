use crate::frecency::FrecencyStore;
use crate::fuzzy::fuzzy_match;
use crate::snippets::IndexedSnippet;
use serde::{Deserialize, Serialize};

const TIER_NORMAL: u8 = 1;
const TIER_EXACT_KEYWORD: u8 = 2;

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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    App,
    Snippet,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub path: Option<String>,
    pub is_running: bool,
    pub keyword: Option<String>,
    pub match_indices: Vec<usize>,
    pub score: i64,
}

struct RankedResult {
    tier: u8,
    result: SearchResult,
}

pub fn search_items(
    raw_query: &str,
    apps: &[AppEntry],
    snippets: &[IndexedSnippet],
    frecency: &FrecencyStore,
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
            if query.is_empty() {
                let frecency_bonus = empty_query_frecency_bonus(frecency_score);
                let running_bonus = if app.is_running { 45 } else { 0 };
                ranked.push(RankedResult {
                    tier: TIER_NORMAL,
                    result: SearchResult {
                        id: app.id.clone(),
                        kind: ItemKind::App,
                        title: app.name.clone(),
                        subtitle: app.path.clone(),
                        path: Some(app.path.clone()),
                        is_running: app.is_running,
                        keyword: None,
                        match_indices: Vec::new(),
                        score: frecency_bonus + running_bonus,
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
            let running_bonus = if app.is_running { 10 } else { 0 };

            ranked.push(RankedResult {
                tier: TIER_NORMAL,
                result: SearchResult {
                    id: app.id.clone(),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.path.clone(),
                    path: Some(app.path.clone()),
                    is_running: app.is_running,
                    keyword: None,
                    match_indices,
                    score: base_score + frecency_bonus + running_bonus,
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
                result: SearchResult {
                    id: entry.id.clone(),
                    kind: ItemKind::Snippet,
                    title: snippet.name.clone(),
                    subtitle: snippet.preview(),
                    path: None,
                    is_running: false,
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

        ranked.push(RankedResult {
            tier,
            result: SearchResult {
                id: entry.id.clone(),
                kind: ItemKind::Snippet,
                title: snippet.name.clone(),
                subtitle: snippet.preview(),
                path: None,
                is_running: false,
                keyword,
                match_indices,
                score: base_score + frecency_bonus,
            },
        });
    }

    ranked.sort_by(|a, b| {
        b.tier
            .cmp(&a.tier)
            .then_with(|| b.result.score.cmp(&a.result.score))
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
        let now = 1_700_000_000;
        frecency.record_at("com.apple.Safari", now);
        frecency.record_at("com.apple.Safari", now);

        let results = search_items("", &apps, &snippets, &frecency, now, 8);
        assert_eq!(results[0].title, "Safari");
        assert_eq!(results[1].title, "Terminal");
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn semicolon_filters_to_snippets_only() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let frecency = FrecencyStore::default();

        let all = search_items(";", &apps, &snippets, &frecency, 1_700_000_000, 8);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|r| r.kind == ItemKind::Snippet));

        let filtered = search_items(";tod", &apps, &snippets, &frecency, 1_700_000_000, 8);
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
        let now = 1_700_000_000;
        for day in 0..10 {
            for _ in 0..5 {
                frecency.record_at("com.apple.Terminal", now - day * 86_400);
            }
        }

        let results = search_items("terminal", &apps, &snippets, &frecency, now, 8);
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
        let now = 1_700_000_000;
        for day in 0..14 {
            frecency.record_at("com.apple.Notes", now - day * 86_400);
        }

        let results = search_items("te", &apps, &[], &frecency, now, 8);
        assert_eq!(results[0].title, "Terminal");
        assert_eq!(results[1].title, "Notes");
    }

    #[test]
    fn matches_app_alias_keywords() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let frecency = FrecencyStore::default();

        let results = search_items("code", &apps, &snippets, &frecency, 1_700_000_000, 8);
        assert_eq!(results[0].title, "Visual Studio Code");
    }
}
