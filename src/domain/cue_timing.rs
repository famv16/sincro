//! Cue timing policy — pure post-processing of aligned word timings.
//! Port of backend/domain/cue_timing.py.

use super::models::AlignedWord;
use super::srt::SrtCue;

/// Extra room after the last confident word so a cue stays readable.
pub const TAIL_MS: i64 = 120;
/// Minimum empty space between one cue's end and the next cue's start.
pub const MIN_GAP_MS: i64 = 50;
/// Minimum cue duration so very short phrases remain readable.
pub const MIN_DURATION_MS: i64 = 700;
/// Maximum cue duration.
pub const MAX_DURATION_MS: i64 = 8000;

/// One source cue handed to the timing policy.
#[derive(Debug, Clone, Default)]
pub struct CueSource {
    pub index: u32,
    pub text: String,
    pub words: Vec<AlignedWord>,
    pub fallback_start_ms: i64,
    pub fallback_end_ms: i64,
}

fn to_ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

fn raw_bounds(source: &CueSource, tail_ms: i64) -> (i64, i64) {
    let confident: Vec<&AlignedWord> = source.words.iter().filter(|w| w.confidence > 0.0).collect();

    if !confident.is_empty() {
        let start_ms = confident.iter().map(|w| to_ms(w.start)).min().unwrap();
        let end_ms = confident.iter().map(|w| to_ms(w.end)).max().unwrap() + tail_ms;
        return (start_ms, end_ms);
    }

    if !source.words.is_empty() {
        if source.fallback_end_ms > source.fallback_start_ms {
            return (source.fallback_start_ms, source.fallback_end_ms);
        }
        let start_ms = source.words.iter().map(|w| to_ms(w.start)).min().unwrap();
        let end_ms = source.words.iter().map(|w| to_ms(w.end)).max().unwrap();
        return (start_ms, end_ms);
    }

    (source.fallback_start_ms, source.fallback_end_ms)
}

fn cue_confidence(source: &CueSource) -> f64 {
    if source.words.is_empty() {
        return 1.0;
    }
    source.words.iter().map(|w| w.confidence).sum::<f64>() / source.words.len() as f64
}

/// Turn per-cue aligned words into ordered, readable `SrtCue` objects.
pub fn apply_cue_timing_policy(cues: &[CueSource]) -> Vec<SrtCue> {
    apply_cue_timing_policy_with(cues, TAIL_MS, MIN_GAP_MS, MIN_DURATION_MS, MAX_DURATION_MS)
}

/// Same as `apply_cue_timing_policy` with explicit policy values.
pub fn apply_cue_timing_policy_with(
    cues: &[CueSource],
    tail_ms: i64,
    min_gap_ms: i64,
    min_duration_ms: i64,
    max_duration_ms: i64,
) -> Vec<SrtCue> {
    let raw: Vec<(i64, i64)> = cues.iter().map(|c| raw_bounds(c, tail_ms)).collect();

    let mut results: Vec<SrtCue> = Vec::with_capacity(cues.len());
    let mut prev_end_ms: Option<i64> = None;

    for (i, source) in cues.iter().enumerate() {
        let (raw_start_ms, raw_end_ms) = raw[i];

        // Rule 3: keep the minimum gap after the previous cue.
        let mut start_ms = raw_start_ms;
        if let Some(prev) = prev_end_ms {
            start_ms = start_ms.max(prev + min_gap_ms);
        }
        start_ms = start_ms.max(0);

        // Rule 5: clamp the end to the maximum duration.
        let mut end_ms = raw_end_ms.min(start_ms + max_duration_ms);

        // Rule 2: leave room for the next cue.
        let next_raw_start_ms = if i + 1 < raw.len() {
            Some(raw[i + 1].0)
        } else {
            None
        };
        let next_room_end_ms = next_raw_start_ms.map(|s| s - min_gap_ms);
        if let Some(room) = next_room_end_ms {
            end_ms = end_ms.min(room);
        }

        let has_confident_word = source.words.iter().any(|w| w.confidence > 0.0);
        if !has_confident_word {
            // Rule 4a: a cue the transcription did not hear keeps its SRT
            // placement; it may grow forward, never backwards.
            let forward_cap_ms = match next_room_end_ms {
                Some(room) if room > start_ms => room,
                _ => match next_raw_start_ms {
                    Some(next_start) => next_start - 1,
                    None => start_ms + min_duration_ms,
                },
            };
            end_ms = end_ms.max((start_ms + min_duration_ms).min(forward_cap_ms));
        } else if end_ms - start_ms < min_duration_ms {
            // Rule 4b: anchored cues reach the minimum duration by extending
            // forward when there is room, otherwise by pulling the start back.
            let desired_end_ms = start_ms + min_duration_ms;
            let mut forward_limit_ms = start_ms + max_duration_ms;
            if let Some(room) = next_room_end_ms {
                forward_limit_ms = forward_limit_ms.min(room);
            }

            if desired_end_ms <= forward_limit_ms {
                end_ms = desired_end_ms;
            } else {
                let lower_bound_ms = match prev_end_ms {
                    Some(prev) => prev + min_gap_ms,
                    None => 0,
                };
                let pulled_start_ms = lower_bound_ms.max(end_ms - min_duration_ms).max(0);
                start_ms = start_ms.min(pulled_start_ms);
            }
        }

        // Rule 6: a cue always has positive duration.
        if end_ms <= start_ms {
            end_ms = start_ms + 1;
        }

        results.push(SrtCue {
            index: source.index,
            start_ms,
            end_ms,
            text: source.text.clone(),
            confidence: Some(cue_confidence(source)),
        });
        prev_end_ms = Some(end_ms);
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f64, end: f64, confidence: f64) -> AlignedWord {
        AlignedWord::new(text, start, end, confidence)
    }

    fn conf_word(text: &str, start: f64, end: f64) -> AlignedWord {
        word(text, start, end, 0.9)
    }

    fn interp(text: &str, start: f64, end: f64) -> AlignedWord {
        word(text, start, end, 0.0)
    }

    fn cue(
        index: u32,
        text: &str,
        words: Vec<AlignedWord>,
        fallback_start_ms: i64,
        fallback_end_ms: i64,
    ) -> CueSource {
        CueSource {
            index,
            text: text.to_string(),
            words,
            fallback_start_ms,
            fallback_end_ms,
        }
    }

    #[test]
    fn interpolated_outliers_do_not_stretch_cue() {
        let source = cue(
            10,
            "Príncipe de una raza",
            vec![
                interp("Príncipe", 27.38, 27.80),
                interp("de", 28.10, 28.30),
                interp("una", 39.90, 40.10),
                word("raza", 40.51, 41.71, 0.75),
                interp("final", 41.90, 42.20),
            ],
            0,
            0,
        );
        let result = apply_cue_timing_policy(&[source]);
        assert_eq!(result[0].start_ms, 40510);
        assert_eq!(result[0].end_ms, 41830);
        assert!(result[0].duration_ms() < 14000);
    }

    #[test]
    fn padded_tail_is_capped_and_next_cue_starts_on_voice() {
        let first = cue(
            2,
            "cuando escuchan mi voz",
            vec![
                conf_word("cuando", 2.80, 3.10),
                conf_word("escuchan", 3.20, 3.70),
                conf_word("mi", 3.80, 3.90),
                conf_word("voz", 5.00, 5.52),
            ],
            0,
            0,
        );
        let second = cue(
            3,
            "nací entre guerreros",
            vec![
                conf_word("nací", 7.00, 7.40),
                conf_word("entre", 7.50, 7.90),
                conf_word("guerreros", 8.00, 8.80),
            ],
            0,
            0,
        );
        let cues = apply_cue_timing_policy(&[first, second]);
        assert_eq!(cues[0].end_ms, 5640);
        assert_eq!(cues[1].start_ms, 7000);
        assert!(cues[1].start_ms >= cues[0].end_ms + 50);
        assert_ne!(cues[1].start_ms, cues[0].end_ms);
    }

    #[test]
    fn min_duration_extends_short_cue_forward() {
        let source = cue(1, "hola", vec![conf_word("hola", 1.00, 1.42)], 0, 0);
        let result = apply_cue_timing_policy(&[source]);
        assert_eq!(result[0].start_ms, 1000);
        assert_eq!(result[0].end_ms, 1700);
        assert_eq!(result[0].duration_ms(), 700);
    }

    #[test]
    fn min_gap_keeps_consecutive_cues_separated() {
        let first = cue(1, "primera", vec![conf_word("primera", 1.00, 2.00)], 0, 0);
        let second = cue(2, "segunda", vec![conf_word("segunda", 2.05, 2.30)], 0, 0);
        let cues = apply_cue_timing_policy(&[first, second]);
        assert_eq!(cues[0].end_ms, 2000);
        assert_eq!(cues[1].start_ms, 2050);
        assert_eq!(cues[1].start_ms - cues[0].end_ms, 50);
    }

    #[test]
    fn max_duration_clamps_long_span() {
        let source = cue(
            10,
            "Príncipe de una raza",
            vec![word("raza", 27.38, 41.80, 0.26)],
            0,
            0,
        );
        let result = apply_cue_timing_policy(&[source]);
        assert_eq!(result[0].start_ms, 27380);
        assert_eq!(result[0].end_ms, 35380);
        assert_eq!(result[0].duration_ms(), 8000);
        assert_eq!(result[0].text, "Príncipe de una raza");
    }

    #[test]
    fn all_interpolated_cue_still_produces_valid_ordered_cue() {
        let interpolated = cue(
            1,
            "solo interpolado",
            vec![
                interp("solo", 1.00, 1.20),
                interp("interpolado", 1.21, 1.30),
            ],
            0,
            0,
        );
        let following = cue(
            2,
            "siguiente",
            vec![conf_word("siguiente", 2.00, 2.20)],
            0,
            0,
        );
        let cues = apply_cue_timing_policy(&[interpolated, following]);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 1700);
        assert!(cues[0].start_ms < cues[0].end_ms);
        assert!(cues[1].start_ms >= cues[0].end_ms + 50);
    }

    #[test]
    fn text_and_one_based_index_are_preserved() {
        let first = cue(1, "hola mundo", vec![conf_word("hola", 1.00, 1.50)], 0, 0);
        let second = cue(
            2,
            "segunda línea",
            vec![conf_word("segunda", 2.00, 2.50)],
            0,
            0,
        );
        let cues = apply_cue_timing_policy(&[first, second]);
        assert_eq!(cues.iter().map(|c| c.index).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(
            cues.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
            vec!["hola mundo".to_string(), "segunda línea".to_string()]
        );
    }

    #[test]
    fn confidence_averages_all_words() {
        let source = cue(
            1,
            "media",
            vec![word("media", 1.00, 1.50, 0.8), interp("cola", 1.50, 1.70)],
            0,
            0,
        );
        let result = apply_cue_timing_policy(&[source]);
        assert_eq!(result[0].confidence, Some(0.4));
    }

    #[test]
    fn unmatched_ad_lib_keeps_srt_placement() {
        let source = cue(
            44,
            "PRÍNCIPE",
            vec![interp("PRÍNCIPE", 103.08, 103.08)],
            103_040,
            103_690,
        );
        let following = cue(
            45,
            "Mi orgullo no conoce cadenas",
            vec![conf_word("Mi", 103.70, 103.95)],
            0,
            0,
        );
        let cues = apply_cue_timing_policy(&[source, following]);
        assert_eq!(cues[0].start_ms, 103_040);
        assert_eq!(cues[0].end_ms, 103_650);
        assert_eq!(cues[0].duration_ms(), 610);
        assert!(cues[0].duration_ms() > 1);
        assert!(cues[1].start_ms >= cues[0].end_ms + 50);
    }

    #[test]
    fn unmatched_cue_without_room_stays_positive_duration() {
        let source = cue(
            1,
            "PRÍNCIPE",
            vec![interp("PRÍNCIPE", 103.08, 103.08)],
            103_040,
            103_690,
        );
        let following = cue(
            2,
            "siguiente",
            vec![conf_word("siguiente", 103.10, 103.40)],
            0,
            0,
        );
        let cues = apply_cue_timing_policy(&[source, following]);
        assert!(cues[0].end_ms > cues[0].start_ms);
        assert!(cues[0].start_ms >= 103_040);
    }

    #[test]
    fn cue_without_words_uses_original_timing() {
        let empty = cue(1, "sin palabras", vec![], 3000, 4000);
        let result = apply_cue_timing_policy(&[empty]);
        assert_eq!(result[0].start_ms, 3000);
        assert_eq!(result[0].end_ms, 4000);
        assert_eq!(result[0].confidence, Some(1.0));
    }
}
