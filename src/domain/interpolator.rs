//! Gap interpolator — linear interpolation for missed words.
//! Port of backend/domain/interpolator.py.

use super::models::AlignedWord;

fn uniform_interpolation(words: &[String]) -> Vec<AlignedWord> {
    if words.is_empty() {
        return Vec::new();
    }
    let per_word = 0.25;
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            let start = i as f64 * per_word;
            AlignedWord::new(word.clone(), start, start + 0.2, 0.0)
        })
        .collect()
}

/// Interpolate timestamps for words that lack alignment.
///
/// `source_words` and `aligned_target` must have the same length. Words that
/// have no match (None) or zero confidence receive interpolated timestamps
/// with confidence 0.0.
pub fn interpolate_gaps(
    source_words: &[String],
    aligned_target: &[Option<AlignedWord>],
) -> Result<Vec<AlignedWord>, String> {
    if source_words.len() != aligned_target.len() {
        return Err(format!(
            "Length mismatch: {} source words vs {} aligned targets",
            source_words.len(),
            aligned_target.len()
        ));
    }

    let anchors: Vec<usize> = aligned_target
        .iter()
        .enumerate()
        .filter(|(_, a)| a.as_ref().is_some_and(|w| w.confidence > 0.0))
        .map(|(i, _)| i)
        .collect();

    if anchors.is_empty() {
        return Ok(uniform_interpolation(source_words));
    }

    let mut result: Vec<AlignedWord> = Vec::with_capacity(source_words.len());

    for (i, word) in source_words.iter().enumerate() {
        let aligned = aligned_target[i].as_ref();
        if let Some(a) = aligned {
            if a.confidence > 0.0 {
                result.push(a.clone());
                continue;
            }
        }

        if anchors.len() == 1 {
            let anchor_idx = anchors[0];
            let anchor = aligned_target[anchor_idx].as_ref().unwrap();
            let avg_duration = anchor.duration();
            let (estimated_start, estimated_end) = if i < anchor_idx {
                let words_before = (anchor_idx - i) as f64;
                let estimated_start = anchor.start - (avg_duration * (words_before + 1.0));
                (estimated_start, estimated_start + avg_duration)
            } else {
                let words_after = (i - anchor_idx) as f64;
                let estimated_start = anchor.end + (avg_duration * words_after);
                (estimated_start, estimated_start + avg_duration)
            };
            result.push(AlignedWord::new(
                word.clone(),
                estimated_start.max(0.0),
                estimated_end.max(0.0),
                0.0,
            ));
            continue;
        }

        // Gap before the first anchor: extrapolate backwards.
        if i < anchors[0] {
            let first_anchor = aligned_target[anchors[0]].as_ref().unwrap();
            let gap_size = (anchors[0] - i) as f64;
            let per_word = first_anchor.duration();
            let offset = per_word * (gap_size + 1.0);
            let estimated_start = (first_anchor.start - offset).max(0.0);
            let estimated_end = estimated_start + per_word;
            result.push(AlignedWord::new(
                word.clone(),
                estimated_start,
                estimated_end,
                0.0,
            ));
            continue;
        }

        // Gap after the last anchor: extrapolate forwards.
        if i > *anchors.last().unwrap() {
            let last_anchor = aligned_target[*anchors.last().unwrap()].as_ref().unwrap();
            let gap_size = (i - *anchors.last().unwrap()) as f64;
            let per_word = last_anchor.duration();
            let offset = per_word * gap_size;
            let estimated_start = last_anchor.end + offset;
            let estimated_end = estimated_start + per_word;
            result.push(AlignedWord::new(
                word.clone(),
                estimated_start,
                estimated_end,
                0.0,
            ));
            continue;
        }

        // Between two anchors: linear interpolation.
        let left_anchor = *anchors.iter().filter(|&&a| a < i).max().unwrap();
        let right_anchor = *anchors.iter().filter(|&&a| a > i).min().unwrap();
        let left = aligned_target[left_anchor].as_ref().unwrap();
        let right = aligned_target[right_anchor].as_ref().unwrap();

        let left_idx = left_anchor;
        let right_idx = right_anchor;
        let total_gap_words = right_idx as f64 - left_idx as f64 - 1.0;

        if total_gap_words <= 0.0 {
            result.push(AlignedWord::new(word.clone(), left.end, right.start, 0.0));
            continue;
        }

        let pos_in_gap = (i - left_idx) as f64;
        let span = right.start - left.end;
        let start = left.end + span * (pos_in_gap - 1.0) / (total_gap_words + 1.0);
        let end = left.end + span * pos_in_gap / (total_gap_words + 1.0);
        result.push(AlignedWord::new(
            word.clone(),
            start.max(0.0),
            end.max(0.0),
            0.0,
        ));
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn word(text: &str, start: f64, end: f64, confidence: f64) -> AlignedWord {
        AlignedWord::new(text, start, end, confidence)
    }

    #[test]
    fn all_aligned_returns_as_is() {
        let source = s(&["hello", "world"]);
        let aligned = vec![
            Some(word("hello", 0.0, 0.5, 1.0)),
            Some(word("world", 0.6, 1.0, 1.0)),
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].start, 0.0);
        assert_eq!(result[0].end, 0.5);
        assert_eq!(result[0].confidence, 1.0);
        assert_eq!(result[1].start, 0.6);
    }

    #[test]
    fn single_gap_interpolated() {
        let source = s(&["hello", "there", "world"]);
        let aligned = vec![
            Some(word("hello", 0.0, 0.5, 1.0)),
            None,
            Some(word("world", 1.0, 1.5, 1.0)),
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].text, "hello");
        assert_eq!(result[0].start, 0.0);
        assert_eq!(result[1].text, "there");
        assert!(result[1].start >= 0.5 && result[1].start < 1.0);
        assert_eq!(result[1].confidence, 0.0);
        assert_eq!(result[2].text, "world");
        assert_eq!(result[2].start, 1.0);
    }

    #[test]
    fn multiple_gaps_interpolated() {
        let source = s(&["a", "b", "c", "d", "e"]);
        let aligned = vec![
            Some(word("a", 0.0, 0.5, 1.0)),
            None,
            None,
            None,
            Some(word("e", 2.0, 2.5, 1.0)),
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 5);
        assert_eq!(result[0].start, 0.0);
        assert_eq!(result[4].start, 2.0);
        assert!(result[1].start >= result[0].end);
        assert!(result[2].start >= result[1].end);
        assert!(result[3].start >= result[2].end);
        assert!(result[4].start >= result[3].end);
        assert!(result[1..4].iter().all(|w| w.confidence == 0.0));
    }

    #[test]
    fn gap_at_start() {
        let source = s(&["missing", "hello", "world"]);
        let aligned = vec![
            None,
            Some(word("hello", 1.0, 1.5, 1.0)),
            Some(word("world", 1.6, 2.0, 1.0)),
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].text, "missing");
        assert_eq!(result[0].confidence, 0.0);
        assert!(result[0].end <= result[1].start);
    }

    #[test]
    fn gap_at_end() {
        let source = s(&["hello", "world", "missing"]);
        let aligned = vec![
            Some(word("hello", 0.0, 0.5, 1.0)),
            Some(word("world", 0.6, 1.0, 1.0)),
            None,
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[2].text, "missing");
        assert_eq!(result[2].confidence, 0.0);
        assert!(result[2].start >= result[1].end);
    }

    #[test]
    fn all_missing_no_anchors() {
        let source = s(&["a", "b", "c"]);
        let aligned = vec![None, None, None];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 3);
        assert!(result[0].start >= 0.0);
        assert!(result[1].start > result[0].end);
        assert!(result[2].start > result[1].end);
        assert!(result.iter().all(|w| w.confidence == 0.0));
    }

    #[test]
    fn raises_on_length_mismatch() {
        let source = s(&["a", "b"]);
        let aligned = vec![Some(word("a", 0.0, 0.5, 1.0))];
        let err = interpolate_gaps(&source, &aligned).unwrap_err();
        assert!(err.contains("Length mismatch"), "got: {err}");
    }

    #[test]
    fn zero_confidence_treated_as_gap() {
        let source = s(&["hello", "world"]);
        let aligned = vec![
            Some(word("hello", 0.0, 0.5, 0.0)),
            Some(word("world", 0.6, 1.0, 0.9)),
        ];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result[0].confidence, 0.0);
        assert_eq!(result[1].confidence, 0.9);
    }

    #[test]
    fn single_anchor_uses_duration_estimate() {
        let source = s(&["before", "anchor", "after"]);
        let aligned = vec![None, Some(word("anchor", 1.0, 1.3, 1.0)), None];
        let result = interpolate_gaps(&source, &aligned).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(result[1].start, 1.0);
        assert!(result[0].end <= result[1].start);
        assert!(result[2].start >= result[1].end);
    }
}
