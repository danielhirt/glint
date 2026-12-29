use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i64,
    /// Unicode scalar indices into the original target string, including any trailing
    /// combining marks attached to matched base scalars.
    pub positions: Vec<usize>,
}

const MAX_DP_LEN: usize = 256;

#[derive(Debug, Clone)]
struct FoldedUnit {
    folded: char,
    original: char,
    scalar_indices: Vec<usize>,
}

/// Accent- and case-insensitive fuzzy matcher using dynamic programming to pick the
/// highest-scoring alignment (preferring exact matches, prefixes, word boundaries,
/// camelCase, and tight runs).
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let q_units = fold_units(query);
    if q_units.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }

    let t_units = fold_units(target);
    let m = q_units.len();
    let n = t_units.len();
    if m > n {
        return None;
    }

    // Fast linear subsequence check before allocating DP tables.
    let mut qi = 0;
    for tu in &t_units {
        if tu.folded == q_units[qi].folded {
            qi += 1;
            if qi == m {
                break;
            }
        }
    }
    if qi < m {
        return None;
    }

    // Exact match fast path.
    if m == n {
        let mut exact_case_bonus = 0i64;
        for i in 0..m {
            if q_units[i].original == t_units[i].original {
                exact_case_bonus += 2;
            }
        }
        let positions = collect_scalar_positions(&t_units, &(0..m).collect::<Vec<_>>());
        return Some(FuzzyMatch {
            score: 400 + (m as i64 * 26) + exact_case_bonus,
            positions,
        });
    }

    if n > MAX_DP_LEN || m > MAX_DP_LEN {
        return greedy_fallback(&q_units, &t_units);
    }

    let boundaries = compute_boundary_bonuses(&t_units);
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
            let start_penalty = (j as i64).min(24) * 2;
            dp[j] = 10 + boundaries[j] + case_bonus - start_penalty;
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
            let base = 10 + boundaries[j] + case_bonus;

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
        let s = dp[last_row + j];
        if s > best_score {
            best_score = s;
            best_end = j;
        }
    }

    if best_end == usize::MAX {
        return None;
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
    let positions = collect_scalar_positions(&t_units, &unit_positions);

    Some(FuzzyMatch {
        score: best_score + prefix_bonus - length_penalty,
        positions,
    })
}

/// Folds a string into accent- and case-insensitive units while retaining each unit's
/// original Unicode scalar indices (including trailing combining marks).
fn fold_units(s: &str) -> Vec<FoldedUnit> {
    let mut units: Vec<FoldedUnit> = Vec::with_capacity(s.len());

    for (scalar_idx, ch) in s.chars().enumerate() {
        if is_combining_mark(ch) {
            if let Some(last) = units.last_mut() {
                last.scalar_indices.push(scalar_idx);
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
                scalar_indices: vec![scalar_idx],
            });
            base_emitted = true;
        }

        if !base_emitted {
            let folded = ch.to_lowercase().next().unwrap_or(ch);
            units.push(FoldedUnit {
                folded,
                original: ch,
                scalar_indices: vec![scalar_idx],
            });
        }
    }

    units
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
        out.extend_from_slice(&units[idx].scalar_indices);
    }
    out
}

fn compute_boundary_bonuses(units: &[FoldedUnit]) -> Vec<i64> {
    let mut bonuses = vec![0i64; units.len()];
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
    bonuses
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
}
