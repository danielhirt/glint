use crate::actions::{ActionConfirmation, IndexedAction, SystemAction};
use crate::frecency::{FrecencyStore, UsageRecord};
use crate::fuzzy::{FoldedText, FuzzyScratch, fuzzy_match_folded, fuzzy_match_raw_target};
use crate::snippets::IndexedSnippet;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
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

/// Pre-folded application entry cached in `Engine` to avoid per-keystroke Unicode folding
/// and lowercasing.
#[derive(Debug, Clone)]
pub(crate) struct IndexedApp {
    pub entry: AppEntry,
    pub folded_name: FoldedText,
    pub folded_keywords: Vec<FoldedText>,
    pub lowercase_name: String,
}

impl IndexedApp {
    pub fn from_entry(entry: AppEntry) -> Self {
        let folded_name = FoldedText::new_target(&entry.name);
        let folded_keywords = entry
            .keywords
            .iter()
            .map(|kw| FoldedText::new_target(kw))
            .collect();
        let lowercase_name = entry.name.to_lowercase();
        Self {
            entry,
            folded_name,
            folded_keywords,
            lowercase_name,
        }
    }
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
    SystemAction,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<ActionConfirmation>,
    pub match_indices: Vec<usize>,
    pub score: i64,
}

#[derive(Clone, Copy)]
enum CandidateRef {
    App(usize),
    ExtraApp(usize),
    Action(usize),
    Snippet(usize),
}

struct ScoredCandidate<'a> {
    item: CandidateRef,
    tier: u8,
    score: i64,
    recency_tiebreaker: i64,
    is_running: bool,
    lowercase_title: &'a str,
    source_order: usize,
    match_indices: Vec<usize>,
}

fn cmp_scored_candidate(a: &ScoredCandidate<'_>, b: &ScoredCandidate<'_>) -> Ordering {
    b.tier
        .cmp(&a.tier)
        .then_with(|| b.score.cmp(&a.score))
        .then_with(|| b.recency_tiebreaker.cmp(&a.recency_tiebreaker))
        .then_with(|| b.is_running.cmp(&a.is_running))
        .then_with(|| a.lowercase_title.cmp(b.lowercase_title))
        .then_with(|| a.source_order.cmp(&b.source_order))
}

#[allow(clippy::too_many_arguments)]
pub fn search_items(
    raw_query: &str,
    apps: &[AppEntry],
    snippets: &[IndexedSnippet],
    actions: &[SystemAction],
    frecency: &FrecencyStore,
    recent_activations: &HashMap<String, i64>,
    frontmost_app_id: Option<&str>,
    now_secs: i64,
    limit: usize,
) -> Vec<SearchResult> {
    let indexed_apps: Vec<IndexedApp> = apps.iter().cloned().map(IndexedApp::from_entry).collect();
    let indexed_actions: Vec<IndexedAction> = actions
        .iter()
        .cloned()
        .map(IndexedAction::from_action)
        .collect();
    search_indexed(
        raw_query,
        &indexed_apps,
        &[],
        snippets,
        &indexed_actions,
        frecency,
        recent_activations,
        frontmost_app_id,
        now_secs,
        limit,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn search_indexed(
    raw_query: &str,
    apps: &[IndexedApp],
    extra_running_apps: &[IndexedApp],
    snippets: &[IndexedSnippet],
    actions: &[IndexedAction],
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

    let folded_query = if query.is_empty() {
        None
    } else {
        Some(FoldedText::new_query(query))
    };
    let query_picks: Option<&HashMap<String, UsageRecord>> = if query.is_empty() {
        None
    } else {
        frecency.picks_for_query(query)
    };
    let mut scratch = FuzzyScratch::new();

    let total_apps = apps.len() + extra_running_apps.len();
    let mut candidates: Vec<ScoredCandidate<'_>> =
        Vec::with_capacity(if query.is_empty() { total_apps } else { 32 });
    let mut source_order = 0usize;

    if !snippets_only {
        let all_apps = apps
            .iter()
            .enumerate()
            .map(|(idx, a)| (CandidateRef::App(idx), a))
            .chain(
                extra_running_apps
                    .iter()
                    .enumerate()
                    .map(|(idx, a)| (CandidateRef::ExtraApp(idx), a)),
            );

        for (item_ref, indexed) in all_apps {
            let app = &indexed.entry;
            let frecency_score = frecency.score_at(&app.id, now_secs);
            let activated_at = recent_activations.get(&app.id).copied().unwrap_or(0);

            if let Some(ref fq) = folded_query {
                let name_match = fuzzy_match_folded(fq, &indexed.folded_name, &mut scratch);
                let best_keyword_score = indexed
                    .folded_keywords
                    .iter()
                    .filter_map(|kw| fuzzy_match_folded(fq, kw, &mut scratch).map(|m| m.score - 12))
                    .max();

                let (base_score, match_indices) = match (name_match, best_keyword_score) {
                    (Some(nm), Some(ks)) if ks > nm.score => (ks, Vec::new()),
                    (Some(nm), _) => (nm.score, nm.positions),
                    (None, Some(ks)) => (ks, Vec::new()),
                    (None, None) => continue,
                };

                let frecency_bonus = active_query_frecency_bonus(frecency_score);
                let query_pick_bonus = query_picks
                    .map(|p| {
                        query_pick_bonus_for(FrecencyStore::score_in_picks(p, &app.id, now_secs))
                    })
                    .unwrap_or(0);
                let running_bonus = if app.is_running { 10 } else { 0 };

                candidates.push(ScoredCandidate {
                    item: item_ref,
                    tier: TIER_NORMAL,
                    score: base_score + frecency_bonus + query_pick_bonus + running_bonus,
                    recency_tiebreaker: activated_at,
                    is_running: app.is_running,
                    lowercase_title: &indexed.lowercase_name,
                    source_order,
                    match_indices,
                });
                source_order += 1;
            } else {
                let frecency_bonus = empty_query_frecency_bonus(frecency_score);
                let running_bonus = if app.is_running { 45 } else { 0 };
                let activation_bonus = activation_recency_bonus(activated_at, now_secs);
                let tier = if frontmost_app_id == Some(app.id.as_str()) {
                    TIER_FRONTMOST_DEMOTED
                } else {
                    TIER_NORMAL
                };

                candidates.push(ScoredCandidate {
                    item: item_ref,
                    tier,
                    score: frecency_bonus + running_bonus + activation_bonus,
                    recency_tiebreaker: activated_at,
                    is_running: app.is_running,
                    lowercase_title: &indexed.lowercase_name,
                    source_order,
                    match_indices: Vec::new(),
                });
                source_order += 1;
            }
        }

        // System actions require at least 3 characters and a word-prefix match on the title
        // or a keyword, and skip general frecency so short/accidental queries never rank a
        // destructive or power command above apps or suppress file search.
        if let Some(ref fq) = folded_query
            && !actions.is_empty()
            && query.chars().count() >= 3
        {
            let q_lower = query.to_lowercase();
            let query_tokens: Vec<&str> = q_lower.split_whitespace().collect();

            for (idx, indexed_action) in actions.iter().enumerate() {
                let title_match = if has_word_prefix_match_precomputed(
                    &q_lower,
                    &query_tokens,
                    &indexed_action.lowercase_title,
                    &indexed_action.title_words,
                ) {
                    fuzzy_match_folded(fq, &indexed_action.folded_title, &mut scratch)
                } else {
                    None
                };

                let best_keyword_score = indexed_action
                    .keywords
                    .iter()
                    .filter(|kw| {
                        has_word_prefix_match_precomputed(
                            &q_lower,
                            &query_tokens,
                            &kw.lower,
                            &kw.words,
                        )
                    })
                    .filter_map(|kw| {
                        fuzzy_match_folded(fq, &kw.folded, &mut scratch)
                            .map(|m| (m.score - 12).min(180))
                    })
                    .max();

                let (base_score, match_indices) = match (title_match, best_keyword_score) {
                    (Some(tm), Some(ks)) if ks > tm.score => (ks, Vec::new()),
                    (Some(tm), _) => (tm.score, tm.positions),
                    (None, Some(ks)) => (ks, Vec::new()),
                    (None, None) => continue,
                };

                let query_pick_bonus = query_picks
                    .map(|p| {
                        query_pick_bonus_for(FrecencyStore::score_in_picks(
                            p,
                            &indexed_action.action.id,
                            now_secs,
                        ))
                    })
                    .unwrap_or(0);

                candidates.push(ScoredCandidate {
                    item: CandidateRef::Action(idx),
                    tier: TIER_NORMAL,
                    score: base_score + query_pick_bonus,
                    recency_tiebreaker: 0,
                    is_running: false,
                    lowercase_title: &indexed_action.lowercase_title,
                    source_order,
                    match_indices,
                });
                source_order += 1;
            }
        }
    }

    for (idx, entry) in snippets.iter().enumerate() {
        let frecency_score = frecency.score_at(&entry.id, now_secs);

        let Some(ref fq) = folded_query else {
            let frecency_bonus = empty_query_frecency_bonus(frecency_score);
            if !snippets_only && frecency_bonus == 0 {
                continue;
            }
            candidates.push(ScoredCandidate {
                item: CandidateRef::Snippet(idx),
                tier: TIER_NORMAL,
                score: frecency_bonus,
                recency_tiebreaker: 0,
                is_running: false,
                lowercase_title: &entry.lowercase_name,
                source_order,
                match_indices: Vec::new(),
            });
            source_order += 1;
            continue;
        };

        let name_match = fuzzy_match_folded(fq, &entry.folded_name, &mut scratch);
        let exact_keyword = entry
            .normalized_keyword
            .as_deref()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(query));

        let keyword_fuzzy_score = if exact_keyword {
            Some(900)
        } else {
            entry
                .folded_keyword
                .as_ref()
                .and_then(|kw| fuzzy_match_folded(fq, kw, &mut scratch).map(|m| m.score + 32))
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
        let query_pick_bonus = query_picks
            .map(|p| query_pick_bonus_for(FrecencyStore::score_in_picks(p, &entry.id, now_secs)))
            .unwrap_or(0);

        candidates.push(ScoredCandidate {
            item: CandidateRef::Snippet(idx),
            tier,
            score: base_score + frecency_bonus + query_pick_bonus,
            recency_tiebreaker: 0,
            is_running: false,
            lowercase_title: &entry.lowercase_name,
            source_order,
            match_indices,
        });
        source_order += 1;
    }

    if candidates.len() > limit {
        candidates.select_nth_unstable_by(limit, cmp_scored_candidate);
        candidates.truncate(limit);
    }
    candidates.sort_by(cmp_scored_candidate);

    candidates
        .into_iter()
        .map(|cand| match cand.item {
            CandidateRef::App(idx) => {
                let app = &apps[idx].entry;
                SearchResult {
                    id: app.id.clone(),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.path.clone(),
                    path: Some(app.path.clone()),
                    is_running: app.is_running,
                    is_directory: false,
                    keyword: None,
                    action_key: None,
                    icon: None,
                    confirmation: None,
                    match_indices: cand.match_indices,
                    score: cand.score,
                }
            }
            CandidateRef::ExtraApp(idx) => {
                let app = &extra_running_apps[idx].entry;
                SearchResult {
                    id: app.id.clone(),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.path.clone(),
                    path: Some(app.path.clone()),
                    is_running: app.is_running,
                    is_directory: false,
                    keyword: None,
                    action_key: None,
                    icon: None,
                    confirmation: None,
                    match_indices: cand.match_indices,
                    score: cand.score,
                }
            }
            CandidateRef::Action(idx) => {
                let action = &actions[idx].action;
                SearchResult {
                    id: action.id.clone(),
                    kind: ItemKind::SystemAction,
                    title: action.title.clone(),
                    subtitle: action.subtitle.clone(),
                    path: None,
                    is_running: false,
                    is_directory: false,
                    keyword: None,
                    action_key: Some(action.action_key.clone()),
                    icon: Some(action.icon.clone()),
                    confirmation: action.confirmation.clone(),
                    match_indices: cand.match_indices,
                    score: cand.score,
                }
            }
            CandidateRef::Snippet(idx) => {
                let entry = &snippets[idx];
                SearchResult {
                    id: entry.id.clone(),
                    kind: ItemKind::Snippet,
                    title: entry.snippet.name.clone(),
                    subtitle: entry.preview.clone(),
                    path: None,
                    is_running: false,
                    is_directory: false,
                    keyword: entry.normalized_keyword.clone(),
                    action_key: None,
                    icon: None,
                    confirmation: None,
                    match_indices: cand.match_indices,
                    score: cand.score,
                }
            }
        })
        .collect()
}

struct ScoredFile<'a> {
    idx: usize,
    score: i64,
    name: &'a str,
    parent_len: usize,
    match_indices: Vec<usize>,
}

fn cmp_scored_file(a: &ScoredFile<'_>, b: &ScoredFile<'_>) -> Ordering {
    b.score
        .cmp(&a.score)
        .then_with(|| cmp_ignore_case(a.name, b.name))
        .then_with(|| a.parent_len.cmp(&b.parent_len))
        .then_with(|| a.idx.cmp(&b.idx))
}

pub fn rank_file_results(
    raw_query: &str,
    files: &[FileEntry],
    frecency: &FrecencyStore,
    now_secs: i64,
    limit: usize,
) -> Vec<SearchResult> {
    if limit == 0 || files.is_empty() {
        return Vec::new();
    }

    let query = raw_query.trim();
    if query.is_empty() {
        return Vec::new();
    }

    let folded_query = FoldedText::new_query(query);
    let query_picks = frecency.picks_for_query(query);
    let has_frecency_entries = !frecency.entries.is_empty() || query_picks.is_some();
    let mut scratch = FuzzyScratch::new();
    let mut id_buf = String::with_capacity(128);
    let mut compact_buf = String::with_capacity(128);
    let mut ranked: Vec<ScoredFile<'_>> = Vec::with_capacity(files.len().min(64));

    for (idx, file) in files.iter().enumerate() {
        let name_match = fuzzy_match_raw_target(&folded_query, &file.name, &mut scratch);
        let path_match = if name_match.is_none() {
            let direct_exact = query == "~" && file.path.ends_with(&file.name);
            if direct_exact {
                Some(350)
            } else {
                compact_buf.clear();
                if file.parent == "~" {
                    compact_buf.push_str("~/");
                    compact_buf.push_str(&file.name);
                } else if file.parent == "/" {
                    compact_buf.push('/');
                    compact_buf.push_str(&file.name);
                } else {
                    compact_buf.push_str(&file.parent);
                    compact_buf.push('/');
                    compact_buf.push_str(&file.name);
                }

                fuzzy_match_raw_target(&folded_query, &compact_buf, &mut scratch)
                    .or_else(|| fuzzy_match_raw_target(&folded_query, &file.path, &mut scratch))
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

        let (frecency_bonus, query_pick_bonus) = if has_frecency_entries {
            id_buf.clear();
            id_buf.push_str("file:");
            id_buf.push_str(&file.path);
            let fb = active_query_frecency_bonus(frecency.score_at(&id_buf, now_secs));
            let qpb = query_picks
                .map(|p| query_pick_bonus_for(FrecencyStore::score_in_picks(p, &id_buf, now_secs)))
                .unwrap_or(0);
            (fb, qpb)
        } else {
            (0, 0)
        };

        // Mild depth preference so files closer to the search root win close ties.
        let depth_penalty =
            (file.path.as_bytes().iter().filter(|&&b| b == b'/').count() as i64).min(12) * 2;

        ranked.push(ScoredFile {
            idx,
            score: base_score + frecency_bonus + query_pick_bonus - depth_penalty,
            name: &file.name,
            parent_len: file.parent.len(),
            match_indices,
        });
    }

    if ranked.len() > limit {
        ranked.select_nth_unstable_by(limit, cmp_scored_file);
        ranked.truncate(limit);
    }
    ranked.sort_by(cmp_scored_file);

    ranked
        .into_iter()
        .map(|cand| {
            let file = &files[cand.idx];
            let mut id = String::with_capacity(5 + file.path.len());
            id.push_str("file:");
            id.push_str(&file.path);
            SearchResult {
                id,
                kind: ItemKind::File,
                title: file.name.clone(),
                subtitle: file.parent.clone(),
                path: Some(file.path.clone()),
                is_running: false,
                is_directory: file.is_directory,
                keyword: None,
                action_key: None,
                icon: None,
                confirmation: None,
                match_indices: cand.match_indices,
                score: cand.score,
            }
        })
        .collect()
}

/// Zero-allocation case-insensitive comparison for ASCII strings with Unicode fallback.
fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (&ab, &bb) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
            let ord = ab.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// Returns true if every whitespace-separated query token matches a word prefix in `target`
/// (case-insensitive), or the full trimmed query is a prefix of `target` or any word in `target`.
fn has_word_prefix_match_precomputed(
    q_lower: &str,
    query_tokens: &[&str],
    t_lower: &str,
    target_words: &[String],
) -> bool {
    if q_lower.is_empty() {
        return false;
    }
    if t_lower.starts_with(q_lower) {
        return true;
    }
    if target_words.is_empty() || query_tokens.is_empty() {
        return false;
    }
    query_tokens
        .iter()
        .all(|tok| target_words.iter().any(|word| word.starts_with(tok)))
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
    use crate::actions::ActionRegistry;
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
        let actions = ActionRegistry::builtin();
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;
        frecency.record_at("com.apple.Safari", now);
        frecency.record_at("com.apple.Safari", now);
        frecency.record_at("system:sleep", now);

        let results = search_items(
            "",
            &apps,
            &snippets,
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(results[0].title, "Safari");
        assert_eq!(results[1].title, "Terminal");
        // System actions never appear on an empty query for safety.
        assert!(results.iter().all(|r| r.kind != ItemKind::SystemAction));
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

        let results = search_items(
            "",
            &apps,
            &[],
            &[],
            &frecency,
            &activations,
            Some("com.apple.Terminal"),
            now,
            8,
        );
        assert_eq!(results[0].title, "Visual Studio Code");
        assert_eq!(results.last().unwrap().title, "Terminal");

        let explicit = search_items(
            "term",
            &apps,
            &[],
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

        frecency.record_with_query_at("app:calendar", Some("c"), now);
        frecency.record_with_query_at("app:calendar", Some("c"), now);

        let for_c = search_items("c", &apps, &[], &[], &frecency, &activations, None, now, 8);
        assert_eq!(for_c[0].title, "Calendar");

        let for_ch = search_items("ch", &apps, &[], &[], &frecency, &activations, None, now, 8);
        assert_eq!(for_ch[0].title, "Chrome");
    }

    #[test]
    fn semicolon_filters_to_snippets_only() {
        let apps = sample_apps();
        let snippets = sample_snippets();
        let actions = ActionRegistry::builtin();
        let frecency = FrecencyStore::default();
        let activations = HashMap::new();

        let all = search_items(
            ";",
            &apps,
            &snippets,
            actions.actions(),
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
            actions.actions(),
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
            &[],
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

        let results = search_items("te", &apps, &[], &[], &frecency, &activations, None, now, 8);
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
            &[],
            &frecency,
            &activations,
            None,
            1_700_000_000,
            8,
        );
        assert_eq!(results[0].title, "Visual Studio Code");
    }

    #[test]
    fn searches_system_actions_by_title_and_keywords_with_confirmation_metadata() {
        let apps = sample_apps();
        let actions = ActionRegistry::builtin();
        let frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;

        let trash = search_items(
            "empty trash",
            &apps,
            &[],
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(trash[0].kind, ItemKind::SystemAction);
        assert_eq!(trash[0].action_key.as_deref(), Some("empty_trash"));
        assert!(trash[0].confirmation.is_none());

        let sleep = search_items(
            "suspend",
            &apps,
            &[],
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(sleep[0].kind, ItemKind::SystemAction);
        assert_eq!(sleep[0].action_key.as_deref(), Some("sleep"));
        assert!(sleep[0].confirmation.is_none());

        let close_all = search_items(
            "quit all",
            &apps,
            &[],
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(close_all[0].kind, ItemKind::SystemAction);
        assert_eq!(close_all[0].action_key.as_deref(), Some("close_all_apps"));
        assert!(close_all[0].confirmation.is_some());
    }

    #[test]
    fn short_and_loose_queries_do_not_trigger_system_actions_or_outrank_apps() {
        let apps = vec![
            AppEntry {
                id: "app:clock".into(),
                name: "Clock".into(),
                path: "/System/Applications/Clock.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "app:docker".into(),
                name: "Docker".into(),
                path: "/Applications/Docker.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "app:powerpoint".into(),
                name: "Microsoft PowerPoint".into(),
                path: "/Applications/Microsoft PowerPoint.app".into(),
                is_running: false,
                keywords: vec![],
            },
            AppEntry {
                id: "app:windows".into(),
                name: "Windows App".into(),
                path: "/Applications/Windows App.app".into(),
                is_running: false,
                keywords: vec![],
            },
        ];
        let actions = ActionRegistry::builtin();
        let mut frecency = FrecencyStore::default();
        let activations = HashMap::new();
        let now = 1_700_000_000;

        // Even after heavy use, short queries must never match system actions.
        for _ in 0..5 {
            frecency.record_at("system:empty_trash", now);
            frecency.record_at("system:sleep", now);
            frecency.record_at("system:close_all_apps", now);
        }

        for short_query in ["e", "em", "c", "cl", "d", "t", "tr", "bi", "de"] {
            let res = search_items(
                short_query,
                &apps,
                &[],
                actions.actions(),
                &frecency,
                &activations,
                None,
                now,
                8,
            );
            assert!(
                res.iter().all(|r| r.kind != ItemKind::SystemAction),
                "short query '{short_query}' unexpectedly matched a system action: {res:?}"
            );
        }

        // Loose non-word-prefix queries must not match Close All Applications (leaves file fallback free).
        for loose_query in ["clean", "colla"] {
            let res = search_items(
                loose_query,
                &apps,
                &[],
                actions.actions(),
                &frecency,
                &activations,
                None,
                now,
                8,
            );
            assert!(
                res.iter().all(|r| r.kind != ItemKind::SystemAction),
                "loose query '{loose_query}' unexpectedly matched a system action"
            );
        }

        // Generic app queries must resolve to real apps, not actions.
        let win = search_items(
            "windows",
            &apps,
            &[],
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(win[0].title, "Windows App");

        let pwr = search_items(
            "power",
            &apps,
            &[],
            actions.actions(),
            &frecency,
            &activations,
            None,
            now,
            8,
        );
        assert_eq!(pwr[0].title, "Microsoft PowerPoint");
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
