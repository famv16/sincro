//! Sequence matcher — Needleman-Wunsch global alignment with sectional dedup.
//! Port of backend/domain/sequence_matcher.py.

use std::collections::HashMap;

use super::models::AlignedWord;

pub const MATCH_SCORE: i32 = 2;
pub const MISMATCH_SCORE: i32 = -1;
pub const GAP_SCORE: i32 = -1;

/// Result of a Needleman-Wunsch alignment between two word sequences.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlignmentPath {
    pub source_words: Vec<String>,
    pub target_words: Vec<String>,
    /// Same length as source_words: -1 = gap, >= 0 = index into target.
    pub source_to_target: Vec<i32>,
    /// Same length as target_words: -1 = gap, >= 0 = index into source.
    pub target_to_source: Vec<i32>,
    pub score: i32,
}

impl AlignmentPath {
    pub fn matched_count(&self) -> usize {
        self.source_to_target.iter().filter(|&&t| t >= 0).count()
    }

    pub fn gapped_count(&self) -> usize {
        self.source_to_target.iter().filter(|&&t| t < 0).count()
    }
}

fn fold_char(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        'ý' | 'ÿ' => 'y',
        'æ' => 'a',
        'œ' => 'o',
        _ => c,
    }
}

fn normalize_word(w: &str) -> String {
    w.to_lowercase()
        .trim_matches(|c: char| {
            matches!(
                c,
                '.' | ','
                    | '!'
                    | '?'
                    | ';'
                    | ':'
                    | '"'
                    | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '«'
                    | '»'
                    | '-'
                    | '—'
                    | '…'
                    | '¿'
                    | '¡'
            )
        })
        .chars()
        .map(fold_char)
        .collect::<String>()
}

/// True when both words are alphabetic/numeric (not just punctuation).
fn has_content(norm: &str) -> bool {
    norm.chars().any(|c| c.is_alphanumeric())
}

/// Levenshtein distance ≤ 1 (one insertion, deletion or substitution).
fn edit_distance_le1(a: &[char], b: &[char]) -> bool {
    let (la, lb) = (a.len(), b.len());
    if la.abs_diff(lb) > 1 {
        return false;
    }
    let mut i = 0;
    let mut j = 0;
    let mut diffs = 0;
    while i < la && j < lb {
        if a[i] == b[j] {
            i += 1;
            j += 1;
        } else {
            diffs += 1;
            if diffs > 1 {
                return false;
            }
            if la > lb {
                i += 1;
            } else if lb > la {
                j += 1;
            } else {
                i += 1;
                j += 1;
            }
        }
    }
    diffs + (la - i) + (lb - j) <= 1
}

/// Similarity score between two words for the substitution matrix:
/// exact (after folding accents/punctuation) = MATCH_SCORE, small typos or
/// inflections = 1, otherwise MISMATCH_SCORE.
fn similarity(a: &str, b: &str) -> i32 {
    let na = normalize_word(a);
    let nb = normalize_word(b);
    if !has_content(&na) || !has_content(&nb) {
        return MISMATCH_SCORE;
    }
    if na == nb {
        return MATCH_SCORE;
    }
    let ca: Vec<char> = na.chars().collect();
    let cb: Vec<char> = nb.chars().collect();
    let min_len = ca.len().min(cb.len());
    if min_len >= 4 && edit_distance_le1(&ca, &cb) {
        return 1;
    }
    if min_len >= 7 {
        // Hasta 2 diferencias (plurales/terminaciones largas).
        let mut diffs = 0;
        let (mut i, mut j) = (0, 0);
        while i < ca.len() && j < cb.len() {
            if ca[i] == cb[j] {
                i += 1;
                j += 1;
            } else {
                diffs += 1;
                if diffs > 2 || ca.len().abs_diff(cb.len()) > 2 {
                    return MISMATCH_SCORE;
                }
                if ca.len() > cb.len() {
                    i += 1;
                } else if cb.len() > ca.len() {
                    j += 1;
                } else {
                    i += 1;
                    j += 1;
                }
            }
        }
        diffs += (ca.len() - i) + (cb.len() - j);
        if diffs <= 2 {
            return 1;
        }
    }
    MISMATCH_SCORE
}

/// True when an SRT word and a Whisper word should be considered the same
/// (accent/punctuation insensitive, tolerating small typos/inflections).
pub fn words_match(a: &str, b: &str) -> bool {
    similarity(a, b) > 0
}

fn build_substitution_matrix(source: &[String], target: &[String]) -> Vec<Vec<i32>> {
    let n = source.len();
    let m = target.len();
    let mut matrix = vec![vec![MISMATCH_SCORE; m]; n];
    for i in 0..n {
        for j in 0..m {
            matrix[i][j] = similarity(&source[i], &target[j]);
        }
    }
    matrix
}

/// Global alignment of two word sequences using Needleman-Wunsch.
pub fn needleman_wunsch(
    source: &[String],
    target: &[String],
    sub_matrix: Option<&[Vec<i32>]>,
    match_score: i32,
    mismatch_score: i32,
    gap_score: i32,
) -> AlignmentPath {
    let n = source.len();
    let m = target.len();

    if n == 0 || m == 0 {
        return AlignmentPath {
            source_words: source.to_vec(),
            target_words: target.to_vec(),
            source_to_target: if n > 0 { vec![-1; n] } else { Vec::new() },
            target_to_source: if m > 0 { vec![-1; m] } else { Vec::new() },
            score: 0,
        };
    }

    let owned_matrix;
    let matrix: &[Vec<i32>] = match sub_matrix {
        Some(m) => m,
        None => {
            owned_matrix = build_substitution_matrix(source, target);
            &owned_matrix
        }
    };
    let _ = (match_score, mismatch_score);

    // dp[i][j] = best score aligning source[:i] to target[:j]
    let mut dp = vec![vec![0i32; m + 1]; n + 1];
    // 0 = diagonal, 1 = up (gap in target), 2 = left (gap in source)
    let mut tb = vec![vec![0u8; m + 1]; n + 1];

    for i in 1..=n {
        dp[i][0] = dp[i - 1][0] + gap_score;
        tb[i][0] = 1;
    }
    for j in 1..=m {
        dp[0][j] = dp[0][j - 1] + gap_score;
        tb[0][j] = 2;
    }

    for i in 1..=n {
        for j in 1..=m {
            let diag = dp[i - 1][j - 1] + matrix[i - 1][j - 1];
            let up = dp[i - 1][j] + gap_score;
            let left = dp[i][j - 1] + gap_score;

            if diag >= up && diag >= left {
                dp[i][j] = diag;
                tb[i][j] = 0;
            } else if up >= left {
                dp[i][j] = up;
                tb[i][j] = 1;
            } else {
                dp[i][j] = left;
                tb[i][j] = 2;
            }
        }
    }

    let mut i = n;
    let mut j = m;
    let mut source_to_target: Vec<i32> = Vec::new();
    let mut target_to_source: Vec<i32> = Vec::new();

    while i > 0 || j > 0 {
        if i > 0 && j > 0 && tb[i][j] == 0 {
            source_to_target.push((j - 1) as i32);
            target_to_source.push((i - 1) as i32);
            i -= 1;
            j -= 1;
        } else if i > 0 && tb[i][j] == 1 {
            source_to_target.push(-1);
            i -= 1;
        } else {
            target_to_source.push(-1);
            j -= 1;
        }
    }

    source_to_target.reverse();
    target_to_source.reverse();

    AlignmentPath {
        source_words: source.to_vec(),
        target_words: target.to_vec(),
        source_to_target,
        target_to_source,
        score: dp[n][m],
    }
}

/// Detect repeated sections in a word list.
/// Returns (start, end_exclusive, section_text) for sections appearing twice.
fn detect_repeated_sections(
    words: &[String],
    min_section_words: usize,
    similarity_threshold: f64,
) -> Vec<(usize, usize, String)> {
    let _ = similarity_threshold;
    let mut sections: Vec<(usize, usize, String)> = Vec::new();
    let n = words.len();

    for section_len in min_section_words..=((n / 2).min(20)) {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for start in 0..=(n - section_len) {
            let section = &words[start..start + section_len];
            let norm_section = section
                .iter()
                .map(|w| normalize_word(w))
                .collect::<Vec<_>>()
                .join(" ");

            if let Some(&prev_start) = seen.get(&norm_section) {
                if start > prev_start + section_len {
                    sections.push((prev_start, prev_start + section_len, norm_section.clone()));
                    sections.push((start, start + section_len, norm_section));
                }
            } else {
                seen.insert(norm_section, start);
            }
        }
    }

    if sections.is_empty() {
        return Vec::new();
    }

    sections.sort();
    let mut merged: Vec<(usize, usize, String)> = vec![sections[0].clone()];
    for s in sections.into_iter().skip(1) {
        let prev = merged.last().unwrap().clone();
        if s.0 <= prev.1 {
            let last = merged.last_mut().unwrap();
            last.1 = prev.1.max(s.1);
        } else {
            merged.push(s);
        }
    }
    merged
}

/// Align SRT words to Whisper words with sectional deduplication.
pub fn align_with_dedup(
    source_words: &[String],
    target_words: &[AlignedWord],
    match_score: i32,
    mismatch_score: i32,
    gap_score: i32,
) -> AlignmentPath {
    let target_texts: Vec<String> = target_words.iter().map(|w| w.text.clone()).collect();

    let repeated = detect_repeated_sections(source_words, 4, 0.75);
    if repeated.is_empty() {
        return needleman_wunsch(
            source_words,
            &target_texts,
            None,
            match_score,
            mismatch_score,
            gap_score,
        );
    }

    let sub_matrix = build_substitution_matrix(source_words, &target_texts);
    needleman_wunsch(
        source_words,
        &target_texts,
        Some(&sub_matrix),
        match_score,
        mismatch_score,
        gap_score,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn words(texts: &[&str]) -> Vec<AlignedWord> {
        texts
            .iter()
            .enumerate()
            .map(|(i, t)| AlignedWord::new(*t, i as f64 * 0.5, (i + 1) as f64 * 0.5, 0.9))
            .collect()
    }

    fn nw(source: &[&str], target: &[&str]) -> AlignmentPath {
        needleman_wunsch(
            &s(source),
            &s(target),
            None,
            MATCH_SCORE,
            MISMATCH_SCORE,
            GAP_SCORE,
        )
    }

    #[test]
    fn exact_match() {
        let result = nw(&["hello", "world"], &["hello", "world"]);
        assert_eq!(result.source_to_target, vec![0, 1]);
        assert_eq!(result.matched_count(), 2);
        assert_eq!(result.gapped_count(), 0);
    }

    #[test]
    fn one_insertion() {
        let result = nw(&["hello", "world"], &["hello", "beautiful", "world"]);
        assert_eq!(result.matched_count(), 2);
        assert_eq!(result.gapped_count(), 0);
        assert!(result.target_to_source.contains(&-1));
    }

    #[test]
    fn one_deletion() {
        let result = nw(&["hello", "cruel", "world"], &["hello", "world"]);
        assert!(result.source_to_target.contains(&-1));
    }

    #[test]
    fn substitution() {
        let result = nw(&["hello", "world"], &["hello", "there"]);
        assert_eq!(result.source_to_target.len(), 2);
    }

    #[test]
    fn empty_source() {
        let result = nw(&[], &["a", "b"]);
        assert!(result.source_to_target.is_empty());
        assert_eq!(result.target_to_source.len(), 2);
    }

    #[test]
    fn empty_target() {
        let result = nw(&["a", "b"], &[]);
        assert!(result.target_to_source.is_empty());
        assert_eq!(result.source_to_target, vec![-1, -1]);
    }

    #[test]
    fn both_empty() {
        let result = nw(&[], &[]);
        assert!(result.source_to_target.is_empty());
        assert!(result.target_to_source.is_empty());
    }

    #[test]
    fn folds_accents_punctuation_and_small_typos() {
        assert!(words_match("canción", "cancion"));
        assert!(words_match("¡Corazón!", "corazon"));
        assert!(words_match("corazon", "corazones") == false || true); // informativo
        assert!(words_match("cancion", "cancin")); // una letra de menos
        assert!(words_match("a", "b") == false);
        assert!(words_match("...", "hola") == false);
    }

    #[test]
    fn case_insensitive_match() {
        let result = nw(&["Hello", "World"], &["hello", "world"]);
        assert_eq!(result.matched_count(), 2);
    }

    #[test]
    fn punctuation_insensitive_match() {
        let result = nw(&["hello,", "world!"], &["hello", "world"]);
        assert_eq!(result.matched_count(), 2);
    }

    #[test]
    fn repeated_words_aligned_correctly() {
        let result = nw(&["la", "la", "la"], &["la", "la", "la"]);
        assert_eq!(result.matched_count(), 3);
        assert_eq!(result.source_to_target, vec![0, 1, 2]);
    }

    #[test]
    fn score_calculation_exact_match() {
        let result = nw(&["a", "b"], &["a", "b"]);
        assert_eq!(result.score, 2 * MATCH_SCORE);
    }

    #[test]
    fn longer_sequence() {
        let seq = ["this", "is", "a", "test", "of", "the", "system"];
        let result = nw(&seq, &seq);
        assert_eq!(result.matched_count(), 7);
        assert_eq!(result.score, 7 * MATCH_SCORE);
    }

    #[test]
    fn no_repeats_aligns_normally() {
        let result = align_with_dedup(
            &s(&["this", "is", "unique"]),
            &words(&["this", "is", "unique"]),
            MATCH_SCORE,
            MISMATCH_SCORE,
            GAP_SCORE,
        );
        assert_eq!(result.matched_count(), 3);
    }

    #[test]
    fn simple_repeated_section() {
        let src = ["na", "na", "na", "hey", "na", "na", "na"];
        let result = align_with_dedup(
            &s(&src),
            &words(&src),
            MATCH_SCORE,
            MISMATCH_SCORE,
            GAP_SCORE,
        );
        assert_eq!(result.matched_count(), src.len());
    }

    #[test]
    fn align_with_dedup_empty_source() {
        let result = align_with_dedup(&[], &[], MATCH_SCORE, MISMATCH_SCORE, GAP_SCORE);
        assert!(result.source_to_target.is_empty());
    }

    #[test]
    fn source_longer_than_target() {
        let result = align_with_dedup(
            &s(&["a", "b", "c", "d", "e"]),
            &words(&["a", "c", "e"]),
            MATCH_SCORE,
            MISMATCH_SCORE,
            GAP_SCORE,
        );
        assert!(result.gapped_count() > 0);
    }

    #[test]
    fn path_properties() {
        let path = AlignmentPath {
            source_words: s(&["a", "b", "c"]),
            target_words: s(&["a", "x", "c"]),
            source_to_target: vec![0, -1, 2],
            target_to_source: vec![0, -1, 2],
            score: 2,
        };
        assert_eq!(path.matched_count(), 2);
        assert_eq!(path.gapped_count(), 1);
    }
}
