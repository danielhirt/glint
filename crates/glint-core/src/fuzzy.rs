use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i64,
    /// Unicode scalar indices into the original target string, including any trailing
    /// combining marks attached to matched base scalars.
    pub positions: Vec<usize>,
}

const MAX_DP_LEN: usize = 256;
const MAX_GAP_PENALTY_LEN: usize = 12;
const FAR_GAP_TRANSITION: i64 = -3 - (MAX_GAP_PENALTY_LEN as i64) * 2;

#[derive(Debug, Clone, Copy)]
struct FoldedUnit {
    folded: char,
    original: char,
    scalar_start: u32,
    scalar_len: u16,
}

/// Pre-folded representation of a query or target string, avoiding repeated Unicode
/// normalization and boundary calculation across searches.
#[derive(Debug, Clone)]
pub struct FoldedText {
    units: Vec<FoldedUnit>,
    boundaries: Vec<i8>,
    ascii_lower: Option<Vec<u8>>,
}

impl FoldedText {
    /// Folds a query string without allocating boundary bonuses.
    pub fn new_query(s: &str) -> Self {
        let mut units = Vec::new();
        fold_units_into(s, &mut units);
        let ascii_lower = if s.is_ascii() {
            Some(s.bytes().map(|b| b.to_ascii_lowercase()).collect())
        } else {
            None
        };
        Self {
            units,
            boundaries: Vec::new(),
            ascii_lower,
        }
    }

    /// Folds a target string and precomputes its word/camelCase boundary bonuses.
    pub fn new_target(s: &str) -> Self {
        let mut units = Vec::new();
        fold_units_into(s, &mut units);
        let mut boundaries = Vec::new();
        compute_boundary_bonuses_into(&units, &mut boundaries);
        let ascii_lower = if s.is_ascii() {
            Some(s.bytes().map(|b| b.to_ascii_lowercase()).collect())
        } else {
            None
        };
        Self {
            units,
            boundaries,
            ascii_lower,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
}

/// Reusable scratch buffers for DP alignment and unindexed target folding across candidates.
#[derive(Debug, Default)]
pub struct FuzzyScratch {
    dp: Vec<i64>,
    back: Vec<usize>,
    unit_positions: Vec<usize>,
    target_units: Vec<FoldedUnit>,
    target_boundaries: Vec<i8>,
}

impl FuzzyScratch {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Accent- and case-insensitive fuzzy matcher using dynamic programming to pick the
/// highest-scoring alignment (preferring exact matches, prefixes, word boundaries,
/// camelCase, and tight runs).
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let folded_query = FoldedText::new_query(query);
    let mut scratch = FuzzyScratch::new();
    fuzzy_match_raw_target(&folded_query, target, &mut scratch)
}

/// Matches a pre-folded query against a pre-folded target, reusing `scratch` buffers.
pub fn fuzzy_match_folded(
    query: &FoldedText,
    target: &FoldedText,
    scratch: &mut FuzzyScratch,
) -> Option<FuzzyMatch> {
    if query.units.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }

    let m = query.units.len();
    let n = target.units.len();
    if m > n {
        return None;
    }

    // Ultra-fast ASCII byte subsequence pre-check when both sides are ASCII.
    if let (Some(q_ascii), Some(t_ascii)) = (&query.ascii_lower, &target.ascii_lower) {
        if !is_byte_subsequence(q_ascii, t_ascii) {
            return None;
        }
    } else if !is_unit_subsequence(&query.units, &target.units) {
        return None;
    }

    match_units_verified(&query.units, &target.units, &target.boundaries, scratch)
}

/// Matches a pre-folded query against an unindexed `&str` target (e.g., fallback file search),
/// performing a zero-allocation ASCII subsequence pre-check before folding or allocating DP.
pub fn fuzzy_match_raw_target(
    query: &FoldedText,
    target: &str,
    scratch: &mut FuzzyScratch,
) -> Option<FuzzyMatch> {
    if query.units.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }

    let m = query.units.len();

    // Zero-allocation ASCII fast path for rejecting non-matches and scoring exact matches.
    if let Some(q_ascii) = &query.ascii_lower
        && target.is_ascii()
    {
        let t_bytes = target.as_bytes();
        let n = t_bytes.len();
        if m > n {
            return None;
        }
        let mut qi = 0;
        for &tb in t_bytes {
            if tb.to_ascii_lowercase() == q_ascii[qi] {
                qi += 1;
                if qi == m {
                    break;
                }
            }
        }
        if qi < m {
            return None;
        }
        if m == n {
            let mut exact_case_bonus = 0i64;
            for (qu, &tb) in query.units.iter().zip(t_bytes.iter()) {
                if qu.original == tb as char {
                    exact_case_bonus += 2;
                }
            }
            return Some(FuzzyMatch {
                score: 400 + (m as i64 * 26) + exact_case_bonus,
                positions: (0..m).collect(),
            });
        }

        fold_ascii_into(t_bytes, &mut scratch.target_units);
        compute_boundary_bonuses_into(&scratch.target_units, &mut scratch.target_boundaries);
        return match_units_from_scratch(&query.units, scratch);
    }

    fold_units_into(target, &mut scratch.target_units);
    if m > scratch.target_units.len() || !is_unit_subsequence(&query.units, &scratch.target_units) {
        return None;
    }

    if m == scratch.target_units.len() {
        return Some(exact_match_units(&query.units, &scratch.target_units));
    }

    compute_boundary_bonuses_into(&scratch.target_units, &mut scratch.target_boundaries);
    match_units_from_scratch(&query.units, scratch)
}

fn match_units_from_scratch(
    q_units: &[FoldedUnit],
    scratch: &mut FuzzyScratch,
) -> Option<FuzzyMatch> {
    let m = q_units.len();
    let n = scratch.target_units.len();

    if n > MAX_DP_LEN || m > MAX_DP_LEN {
        return greedy_fallback(q_units, &scratch.target_units);
    }

    run_dp(
        q_units,
        &scratch.target_units,
        &scratch.target_boundaries,
        &mut scratch.dp,
        &mut scratch.back,
        &mut scratch.unit_positions,
    )
}

fn match_units_verified(
    q_units: &[FoldedUnit],
    t_units: &[FoldedUnit],
    boundaries: &[i8],
    scratch: &mut FuzzyScratch,
) -> Option<FuzzyMatch> {
    let m = q_units.len();
    let n = t_units.len();

    if m == n {
        return Some(exact_match_units(q_units, t_units));
    }

    if n > MAX_DP_LEN || m > MAX_DP_LEN {
        return greedy_fallback(q_units, t_units);
    }

    run_dp(
        q_units,
        t_units,
        boundaries,
        &mut scratch.dp,
        &mut scratch.back,
        &mut scratch.unit_positions,
    )
}

fn exact_match_units(q_units: &[FoldedUnit], t_units: &[FoldedUnit]) -> FuzzyMatch {
    let m = q_units.len();
    let mut exact_case_bonus = 0i64;
    let mut total_scalars = 0usize;
    for i in 0..m {
        if q_units[i].original == t_units[i].original {
            exact_case_bonus += 2;
        }
        total_scalars += t_units[i].scalar_len as usize;
    }
    let mut positions = Vec::with_capacity(total_scalars);
    for unit in t_units {
        let start = unit.scalar_start as usize;
        let end = start + unit.scalar_len as usize;
        positions.extend(start..end);
    }
    FuzzyMatch {
        score: 400 + (m as i64 * 26) + exact_case_bonus,
        positions,
    }
}

/// $O(m \cdot n)$ DP alignment mathematically equivalent to the full $O(m \cdot n^2)$
/// recurrence (including exact earliest-predecessor tie-breaking).
fn run_dp(
    q_units: &[FoldedUnit],
    t_units: &[FoldedUnit],
    boundaries: &[i8],
    dp: &mut Vec<i64>,
    back: &mut Vec<usize>,
    unit_positions: &mut Vec<usize>,
) -> Option<FuzzyMatch> {
    let m = q_units.len();
    let n = t_units.len();
    let neg_inf = i64::MIN / 4;
    let table_len = m * n;

    dp.clear();
    dp.resize(table_len, neg_inf);
    back.clear();
    back.resize(table_len, usize::MAX);

    let q0 = q_units[0];
    for j in 0..n {
        if t_units[j].folded == q0.folded {
            let case_bonus = if t_units[j].original == q0.original {
                2
            } else {
                0
            };
            let start_penalty = (j as i64).min(24) * 2;
            dp[j] = 10 + i64::from(boundaries[j]) + case_bonus - start_penalty;
        }
    }

    for (i, q_unit) in q_units.iter().enumerate().skip(1) {
        let prev_row = (i - 1) * n;
        let curr_row = i * n;

        // Track the best predecessor in `k <= j - 13` (gap >= 12, constant transition -27)
        // in increasing `k` order with strict `>` to preserve exact tie-breaking.
        let mut best_far_score = neg_inf;
        let mut best_far_k = usize::MAX;

        for (j, t_unit) in t_units.iter().enumerate().skip(i) {
            if j >= i + MAX_GAP_PENALTY_LEN {
                let k_enter = j - MAX_GAP_PENALTY_LEN - 1;
                let prev_score = dp[prev_row + k_enter];
                if prev_score > neg_inf / 2 && prev_score > best_far_score {
                    best_far_score = prev_score;
                    best_far_k = k_enter;
                }
            }

            if t_unit.folded != q_unit.folded {
                continue;
            }
            let case_bonus = if t_unit.original == q_unit.original {
                2
            } else {
                0
            };
            let base = 10 + i64::from(boundaries[j]) + case_bonus;

            let mut best_score = neg_inf;
            let mut best_prev = usize::MAX;

            if best_far_k != usize::MAX {
                best_score = best_far_score + base + FAR_GAP_TRANSITION;
                best_prev = best_far_k;
            }

            let near_start = (i - 1).max(j.saturating_sub(MAX_GAP_PENALTY_LEN));
            for k in near_start..j {
                let prev_score = dp[prev_row + k];
                if prev_score <= neg_inf / 2 {
                    continue;
                }
                let gap = j - k - 1;
                let transition = if gap == 0 { 16 } else { -3 - (gap as i64) * 2 };
                let candidate = prev_score + base + transition;
                if candidate > best_score {
                    best_score = candidate;
                    best_prev = k;
                }
            }

            if best_prev != usize::MAX {
                dp[curr_row + j] = best_score;
                back[curr_row + j] = best_prev;
            }
        }
    }

    let last_row = (m - 1) * n;
    let mut best_end = usize::MAX;
    let mut best_score = neg_inf;
    for j in (m - 1)..n {
        let s = dp[last_row + j];
        if s > best_score {
            best_score = s;
            best_end = j;
        }
    }

    if best_end == usize::MAX {
        return None;
    }

    unit_positions.clear();
    unit_positions.resize(m, 0);
    let mut curr = best_end;
    for i in (0..m).rev() {
        unit_positions[i] = curr;
        if i > 0 {
            curr = back[i * n + curr];
        }
    }

    let prefix_bonus = if unit_positions[0] == 0 {
        let consecutive_prefix = unit_positions
            .iter()
            .enumerate()
            .take_while(|&(idx, &pos)| idx == pos)
            .count();
        24 + (consecutive_prefix as i64 * 4)
    } else {
        0
    };

    let length_penalty = ((n - m) as i64).min(64);
    let positions = collect_scalar_positions(t_units, unit_positions);

    Some(FuzzyMatch {
        score: best_score + prefix_bonus - length_penalty,
        positions,
    })
}

#[inline]
fn is_byte_subsequence(q_ascii: &[u8], t_ascii: &[u8]) -> bool {
    let m = q_ascii.len();
    let mut qi = 0;
    for &tb in t_ascii {
        if tb == q_ascii[qi] {
            qi += 1;
            if qi == m {
                return true;
            }
        }
    }
    false
}

#[inline]
fn is_unit_subsequence(q_units: &[FoldedUnit], t_units: &[FoldedUnit]) -> bool {
    let m = q_units.len();
    let mut qi = 0;
    for tu in t_units {
        if tu.folded == q_units[qi].folded {
            qi += 1;
            if qi == m {
                return true;
            }
        }
    }
    false
}

#[inline]
fn fold_ascii_into(bytes: &[u8], units: &mut Vec<FoldedUnit>) {
    units.clear();
    units.reserve(bytes.len());
    for (idx, &b) in bytes.iter().enumerate() {
        units.push(FoldedUnit {
            folded: b.to_ascii_lowercase() as char,
            original: b as char,
            scalar_start: idx as u32,
            scalar_len: 1,
        });
    }
}

/// Folds a string into accent- and case-insensitive units while retaining each unit's
/// original Unicode scalar span (including trailing combining marks).
fn fold_units_into(s: &str, units: &mut Vec<FoldedUnit>) {
    if s.is_ascii() {
        fold_ascii_into(s.as_bytes(), units);
        return;
    }

    units.clear();
    units.reserve(s.len());

    for (scalar_idx, ch) in s.chars().enumerate() {
        if ch.is_ascii() {
            units.push(FoldedUnit {
                folded: ch.to_ascii_lowercase(),
                original: ch,
                scalar_start: scalar_idx as u32,
                scalar_len: 1,
            });
            continue;
        }

        if is_combining_mark(ch) {
            if let Some(last) = units.last_mut() {
                last.scalar_len = last.scalar_len.saturating_add(1);
            }
            continue;
        }

        let mut base_emitted = false;
        for decomposed in ch.nfd() {
            if is_combining_mark(decomposed) {
                continue;
            }
            let folded = decomposed.to_lowercase().next().unwrap_or(decomposed);
            units.push(FoldedUnit {
                folded,
                original: ch,
                scalar_start: scalar_idx as u32,
                scalar_len: 1,
            });
            base_emitted = true;
        }

        if !base_emitted {
            let folded = ch.to_lowercase().next().unwrap_or(ch);
            units.push(FoldedUnit {
                folded,
                original: ch,
                scalar_start: scalar_idx as u32,
                scalar_len: 1,
            });
        }
    }
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn collect_scalar_positions(units: &[FoldedUnit], matched_units: &[usize]) -> Vec<usize> {
    let mut out = Vec::with_capacity(matched_units.len());
    for &idx in matched_units {
        let u = units[idx];
        let start = u.scalar_start as usize;
        let end = start + u.scalar_len as usize;
        out.extend(start..end);
    }
    out
}

fn compute_boundary_bonuses_into(units: &[FoldedUnit], bonuses: &mut Vec<i8>) {
    bonuses.clear();
    bonuses.resize(units.len(), 0);
    for (idx, unit) in units.iter().enumerate() {
        if idx == 0 {
            bonuses[idx] = 24;
            continue;
        }
        let prev = units[idx - 1].original;
        if matches!(prev, ' ' | '-' | '_' | '/' | '.' | ':') {
            bonuses[idx] = 18;
        } else if prev.is_lowercase() && unit.original.is_uppercase() {
            bonuses[idx] = 14;
        }
    }
}

fn greedy_fallback(q_units: &[FoldedUnit], t_units: &[FoldedUnit]) -> Option<FuzzyMatch> {
    let mut matched_units = Vec::with_capacity(q_units.len());
    let mut qi = 0;
    let mut score = 0i64;
    for (ti, tu) in t_units.iter().enumerate() {
        if tu.folded == q_units[qi].folded {
            if let Some(&prev) = matched_units.last()
                && ti == prev + 1
            {
                score += 16;
            }
            if tu.original == q_units[qi].original {
                score += 2;
            }
            score += 10;
            matched_units.push(ti);
            qi += 1;
            if qi == q_units.len() {
                break;
            }
        }
    }
    if qi == q_units.len() {
        let positions = collect_scalar_positions(t_units, &matched_units);
        Some(FuzzyMatch { score, positions })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference $O(m \cdot n^2)$ DP implementation used to verify the $O(m \cdot n)$ optimizer.
    fn reference_dp_match(query: &str, target: &str) -> Option<FuzzyMatch> {
        let mut q_units = Vec::new();
        let mut t_units = Vec::new();
        fold_units_into(query, &mut q_units);
        fold_units_into(target, &mut t_units);
        let m = q_units.len();
        let n = t_units.len();
        if m == 0 {
            return Some(FuzzyMatch {
                score: 0,
                positions: Vec::new(),
            });
        }
        if m > n || !is_unit_subsequence(&q_units, &t_units) {
            return None;
        }
        if m == n {
            return Some(exact_match_units(&q_units, &t_units));
        }
        let mut boundaries = Vec::new();
        compute_boundary_bonuses_into(&t_units, &mut boundaries);
        let neg_inf = i64::MIN / 4;
        let mut dp = vec![neg_inf; m * n];
        let mut back = vec![usize::MAX; m * n];
        for j in 0..n {
            if t_units[j].folded == q_units[0].folded {
                let case_bonus = if t_units[j].original == q_units[0].original {
                    2
                } else {
                    0
                };
                dp[j] = 10 + i64::from(boundaries[j]) + case_bonus - (j as i64).min(24) * 2;
            }
        }
        for (i, q_unit) in q_units.iter().enumerate().skip(1) {
            let prev_row = (i - 1) * n;
            let curr_row = i * n;
            for (j, t_unit) in t_units.iter().enumerate().skip(i) {
                if t_unit.folded != q_unit.folded {
                    continue;
                }
                let case_bonus = if t_unit.original == q_unit.original {
                    2
                } else {
                    0
                };
                let base = 10 + i64::from(boundaries[j]) + case_bonus;
                let mut best_score = neg_inf;
                let mut best_prev = usize::MAX;
                for k in (i - 1)..j {
                    let prev_score = dp[prev_row + k];
                    if prev_score <= neg_inf / 2 {
                        continue;
                    }
                    let gap = j - k - 1;
                    let transition = if gap == 0 {
                        16
                    } else {
                        -3 - (gap.min(12) as i64) * 2
                    };
                    let candidate = prev_score + base + transition;
                    if candidate > best_score {
                        best_score = candidate;
                        best_prev = k;
                    }
                }
                if best_prev != usize::MAX {
                    dp[curr_row + j] = best_score;
                    back[curr_row + j] = best_prev;
                }
            }
        }
        let last_row = (m - 1) * n;
        let mut best_end = usize::MAX;
        let mut best_score = neg_inf;
        for j in (m - 1)..n {
            if dp[last_row + j] > best_score {
                best_score = dp[last_row + j];
                best_end = j;
            }
        }
        let mut unit_positions = vec![0usize; m];
        let mut curr = best_end;
        for i in (0..m).rev() {
            unit_positions[i] = curr;
            if i > 0 {
                curr = back[i * n + curr];
            }
        }
        let prefix_bonus = if unit_positions[0] == 0 {
            let consecutive = unit_positions
                .iter()
                .enumerate()
                .take_while(|&(idx, &pos)| idx == pos)
                .count();
            24 + (consecutive as i64 * 4)
        } else {
            0
        };
        let length_penalty = ((n - m) as i64).min(64);
        Some(FuzzyMatch {
            score: best_score + prefix_bonus - length_penalty,
            positions: collect_scalar_positions(&t_units, &unit_positions),
        })
    }

    #[test]
    fn exact_match_beats_prefix_and_subsequence() {
        let exact = fuzzy_match("mail", "Mail").unwrap();
        let prefix = fuzzy_match("mail", "MailMate").unwrap();
        let middle = fuzzy_match("mail", "AirMail").unwrap();

        assert!(exact.score > prefix.score);
        assert!(prefix.score > middle.score);
        assert_eq!(exact.positions, vec![0, 1, 2, 3]);
    }

    #[test]
    fn prefers_word_boundaries_for_initials() {
        let m = fuzzy_match("vsc", "Visual Studio Code").unwrap();
        assert_eq!(m.positions, vec![0, 7, 14]);
    }

    #[test]
    fn prefers_camel_case_boundaries() {
        let m = fuzzy_match("it", "iTerm").unwrap();
        assert_eq!(m.positions, vec![0, 1]);

        let initials = fuzzy_match("am", "ActivityMonitor").unwrap();
        assert_eq!(initials.positions, vec![0, 8]);

        let word = fuzzy_match("ap", "ActivityMonitorApp").unwrap();
        assert_eq!(word.positions, vec![15, 16]);
    }

    #[test]
    fn returns_none_when_not_a_subsequence() {
        assert!(fuzzy_match("xyz", "Safari").is_none());
        assert!(fuzzy_match("longerquery", "short").is_none());
    }

    #[test]
    fn handles_unicode_char_indices() {
        let m = fuzzy_match("cf", "Café Finder").unwrap();
        assert_eq!(m.positions, vec![0, 5]);
    }

    #[test]
    fn matches_accented_and_nfd_text_with_aligned_scalar_positions() {
        let nfc = fuzzy_match("cafe", "Café").unwrap();
        assert_eq!(nfc.positions, vec![0, 1, 2, 3]);

        let nfd_target = "Cafe\u{0301} Finder";
        let nfd_ascii = fuzzy_match("cafe", nfd_target).unwrap();
        assert_eq!(nfd_ascii.positions, vec![0, 1, 2, 3, 4]);

        let nfc_on_nfd = fuzzy_match("café", nfd_target).unwrap();
        assert_eq!(nfc_on_nfd.positions, vec![0, 1, 2, 3, 4]);

        let nfd_on_nfc = fuzzy_match("cafe\u{0301}", "Café").unwrap();
        assert_eq!(nfd_on_nfc.positions, vec![0, 1, 2, 3]);

        let after_accent = fuzzy_match("cf", nfd_target).unwrap();
        assert_eq!(after_accent.positions, vec![0, 6]);
    }

    #[test]
    fn optimized_dp_matches_reference_dp_across_long_and_repeated_targets() {
        let cases = [
            (
                "project/config",
                "/Users/daniel/Development/project-12/src/components/subdir/config_manager_v12.ts",
            ),
            (
                "aaa",
                "a_bbbbbbbbbbbbbbbb_a_cccccccccccccccc_a_dddddddddddddddd_a",
            ),
            (
                "cfg",
                "src/aaaaaaaaaaaaaaa/config/bbbbbbbbbbbbbbb/cfg_final_config.toml",
            ),
            (
                "cafe",
                "Documents/archive/2026/01/02/03/Cafe\u{0301}_Menu_Final.pdf",
            ),
            ("vsc", "Visual Studio Code"),
            ("abc", "axxxxxxxxxxxxbyyyyyyyyyyyyc"),
            ("abc", "axxxxxxxxxxxbyyyyyyyyyyyc"),
        ];

        let mut scratch = FuzzyScratch::new();
        for (q, t) in cases {
            let expected = reference_dp_match(q, t);
            let actual_raw = fuzzy_match(q, t);
            let fq = FoldedText::new_query(q);
            let ft = FoldedText::new_target(t);
            let actual_folded = fuzzy_match_folded(&fq, &ft, &mut scratch);
            assert_eq!(actual_raw, expected, "raw mismatch for ({q:?}, {t:?})");
            assert_eq!(
                actual_folded, expected,
                "folded mismatch for ({q:?}, {t:?})"
            );
        }
    }
}
