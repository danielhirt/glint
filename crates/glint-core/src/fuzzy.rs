#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i64,
    pub positions: Vec<usize>,
}

const MAX_DP_LEN: usize = 256;

/// Case-insensitive fuzzy matcher using dynamic programming to pick the highest-scoring
/// alignment (preferring exact matches, prefixes, word boundaries, camelCase, and tight runs).
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let q_chars: Vec<char> = query.chars().collect();
    if q_chars.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }

    let t_chars: Vec<char> = target.chars().collect();
    let m = q_chars.len();
    let n = t_chars.len();
    if m > n {
        return None;
    }

    let q_lower: Vec<char> = q_chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let t_lower: Vec<char> = t_chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();

    // Fast linear subsequence check before allocating DP tables.
    let mut qi = 0;
    for &tc in &t_lower {
        if tc == q_lower[qi] {
            qi += 1;
            if qi == m {
                break;
            }
        }
    }
    if qi < m {
        return None;
    }

    // Exact case-insensitive match fast path.
    if m == n {
        let mut exact_case_bonus = 0i64;
        for i in 0..m {
            if q_chars[i] == t_chars[i] {
                exact_case_bonus += 2;
            }
        }
        return Some(FuzzyMatch {
            score: 400 + (m as i64 * 26) + exact_case_bonus,
            positions: (0..m).collect(),
        });
    }

    if n > MAX_DP_LEN || m > MAX_DP_LEN {
        return greedy_fallback(&q_chars, &q_lower, &t_chars, &t_lower);
    }

    let boundaries = compute_boundary_bonuses(&t_chars);
    let neg_inf = i64::MIN / 4;

    let mut dp = vec![neg_inf; m * n];
    let mut back = vec![usize::MAX; m * n];

    // Row 0: matching first query character at any valid position j.
    for j in 0..n {
        if t_lower[j] == q_lower[0] {
            let case_bonus = if t_chars[j] == q_chars[0] { 2 } else { 0 };
            let start_penalty = (j as i64).min(24) * 2;
            dp[j] = 10 + boundaries[j] + case_bonus - start_penalty;
        }
    }

    for i in 1..m {
        let prev_row = (i - 1) * n;
        let curr_row = i * n;

        // Track best prior position k < j with gap penalty.
        // Because gap penalty caps at 12, scan prior matches directly; n <= 256 so this is tiny.
        for j in i..n {
            if t_lower[j] != q_lower[i] {
                continue;
            }
            let case_bonus = if t_chars[j] == q_chars[i] { 2 } else { 0 };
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

    let mut positions = vec![0usize; m];
    let mut curr = best_end;
    for i in (0..m).rev() {
        positions[i] = curr;
        if i > 0 {
            curr = back[i * n + curr];
        }
    }

    // Prefix bonus when matching from the very start of target.
    let prefix_bonus = if positions[0] == 0 {
        let consecutive_prefix = positions
            .iter()
            .enumerate()
            .take_while(|&(idx, &pos)| idx == pos)
            .count();
        24 + (consecutive_prefix as i64 * 4)
    } else {
        0
    };

    // Slight length penalty so tighter targets win ties ("Mail" > "MailMate").
    let length_penalty = ((n - m) as i64).min(64);

    Some(FuzzyMatch {
        score: best_score + prefix_bonus - length_penalty,
        positions,
    })
}

fn compute_boundary_bonuses(chars: &[char]) -> Vec<i64> {
    let mut bonuses = vec![0i64; chars.len()];
    for (idx, &ch) in chars.iter().enumerate() {
        if idx == 0 {
            bonuses[idx] = 24;
            continue;
        }
        let prev = chars[idx - 1];
        if matches!(prev, ' ' | '-' | '_' | '/' | '.' | ':') {
            bonuses[idx] = 18;
        } else if prev.is_lowercase() && ch.is_uppercase() {
            bonuses[idx] = 14;
        }
    }
    bonuses
}

fn greedy_fallback(
    q_chars: &[char],
    q_lower: &[char],
    t_chars: &[char],
    t_lower: &[char],
) -> Option<FuzzyMatch> {
    let mut positions = Vec::with_capacity(q_lower.len());
    let mut qi = 0;
    let mut score = 0i64;
    for (ti, &tc) in t_lower.iter().enumerate() {
        if tc == q_lower[qi] {
            if let Some(&prev) = positions.last() {
                if ti == prev + 1 {
                    score += 16;
                }
            }
            if t_chars[ti] == q_chars[qi] {
                score += 2;
            }
            score += 10;
            positions.push(ti);
            qi += 1;
            if qi == q_lower.len() {
                break;
            }
        }
    }
    if qi == q_lower.len() {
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
}
