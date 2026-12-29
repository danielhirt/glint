use crate::frecency::FrecencyStore;
use crate::fuzzy::fuzzy_match;
use crate::snippets::Snippet;
use serde::{Deserialize, Serialize};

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
    pub snippet_index: Option<usize>,
    pub match_indices: Vec<usize>,
    pub score: i64,
}

pub fn search_items(
    raw_query: &str,
    apps: &[AppEntry],
    snippets: &[Snippet],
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

    let mut results = Vec::new();

    if !snippets_only {
        for app in apps {
            let frecency_bonus = frecency_bonus_for(frecency.score_at(&app.id, now_secs));
            let running_bonus = if app.is_running {
                if query.is_empty() { 45 } else { 25 }
            } else {
                0
            };

            if query.is_empty() {
                results.push(SearchResult {
                    id: app.id.clone(),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.path.clone(),
                    path: Some(app.path.clone()),
                    is_running: app.is_running,
                    keyword: None,
                    snippet_index: None,
                    match_indices: Vec::new(),
                    score: frecency_bonus + running_bonus,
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

            results.push(SearchResult {
                id: app.id.clone(),
                kind: ItemKind::App,
                title: app.name.clone(),
                subtitle: app.path.clone(),
                path: Some(app.path.clone()),
                is_running: app.is_running,
                keyword: None,
                snippet_index: None,
                match_indices,
                score: base_score + frecency_bonus + running_bonus,
            });
        }
    }

    for (index, snippet) in snippets.iter().enumerate() {
        let id = snippet.stable_id(index);
        let frecency_bonus = frecency_bonus_for(frecency.score_at(&id, now_secs));
        let keyword = snippet.normalized_keyword().map(str::to_string);

        if query.is_empty() {
            // In unified empty query, only surface snippets that have been used before
            // (so the default view stays focused on apps, while `;` shows all snippets).
            if !snippets_only && frecency_bonus == 0 {
                continue;
            }
            results.push(SearchResult {
                id,
                kind: ItemKind::Snippet,
                title: snippet.name.clone(),
                subtitle: snippet.preview(),
                path: None,
                is_running: false,
                keyword,
                snippet_index: Some(index),
                match_indices: Vec::new(),
                score: frecency_bonus,
            });
            continue;
        }

        let name_match = fuzzy_match(query, &snippet.name);
        let keyword_score = keyword.as_deref().and_then(|kw| {
            if kw.eq_ignore_ascii_case(query) {
                Some(900)
            } else {
                fuzzy_match(query, kw).map(|m| m.score + 40)
            }
        });

        let (base_score, match_indices) = match (name_match, keyword_score) {
            (Some(nm), Some(ks)) if ks > nm.score => (ks, nm.positions),
            (Some(nm), _) => (nm.score, nm.positions),
            (None, Some(ks)) => (ks, Vec::new()),
            (None, None) => continue,
        };

        results.push(SearchResult {
            id,
            kind: ItemKind::Snippet,
            title: snippet.name.clone(),
            subtitle: snippet.preview(),
            path: None,
            is_running: false,
            keyword,
            snippet_index: Some(index),
            match_indices,
            score: base_score + frecency_bonus,
        });
    }

    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.is_running.cmp(&a.is_running))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    results.truncate(limit);
    results
}

fn frecency_bonus_for(frecency: f64) -> i64 {
    if frecency <= 0.0 {
        return 0;
    }
    ((frecency + 1.0).ln() * 65.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn sample_snippets() -> Vec<Snippet> {
        vec![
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
        ]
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
        assert_eq!(results.len(), 3); // Unused snippets stay out of empty unified view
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
    fn exact_snippet_keyword_ranks_first() {
        let mut apps = sample_apps();
        apps.push(AppEntry {
            id: "com.example.Signal".into(),
            name: "Signal".into(),
            path: "/Applications/Signal.app".into(),
            is_running: true,
            keywords: vec![],
        });
        let snippets = sample_snippets();
        let frecency = FrecencyStore::default();

        let results = search_items("sig", &apps, &snippets, &frecency, 1_700_000_000, 8);
        assert_eq!(results[0].kind, ItemKind::Snippet);
        assert_eq!(results[0].title, "Email Sign-off");
        assert_eq!(results[1].title, "Signal");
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
