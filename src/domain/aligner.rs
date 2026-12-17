//! Alignment pipeline: flatten SRT words, match against Whisper words,
//! interpolate gaps and rebuild cues with the timing policy.
//! Port of backend/api/align.py (pipeline + helpers).

use super::cue_timing::{CueSource, apply_cue_timing_policy};
use super::interpolator::interpolate_gaps;
use super::matcher::{GAP_SCORE, MATCH_SCORE, MISMATCH_SCORE, align_with_dedup, words_match};
use super::models::AlignedWord;
use super::srt::{SrtCue, SrtFile};

/// Summary statistics of one alignment run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignStats {
    pub total_words: usize,
    pub matched_words: usize,
    pub missed_words: usize,
}

/// Flatten all cue texts into a word list plus the 0-based cue index per word.
pub fn flatten_cue_words(srt: &SrtFile) -> (Vec<String>, Vec<usize>) {
    let mut all_words = Vec::new();
    let mut word_to_cue = Vec::new();
    for (idx, cue) in srt.cues.iter().enumerate() {
        for word in cue.text.split_whitespace() {
            all_words.push(word.to_string());
            word_to_cue.push(idx);
        }
    }
    (all_words, word_to_cue)
}

/// Run the full alignment of `srt` against `whisper_words`.
pub fn align_srt_with_words(
    srt: &SrtFile,
    whisper_words: &[AlignedWord],
) -> Result<(SrtFile, AlignStats), String> {
    let (source_words, word_to_cue) = flatten_cue_words(srt);
    if source_words.is_empty() {
        return Err("El SRT no contiene palabras para alinear".to_string());
    }
    if whisper_words.is_empty() {
        return Err("Whisper no devolvió palabras para alinear".to_string());
    }

    let path = align_with_dedup(
        &source_words,
        whisper_words,
        MATCH_SCORE,
        MISMATCH_SCORE,
        GAP_SCORE,
    );
    // Un par diagonal puede ser una sustitución (palabras distintas): sólo
    // cuenta como ancla si las palabras realmente coinciden (con acentos,
    // puntuación o errores chicos tolerados); si no, se interpola el hueco.
    let aligned_target: Vec<Option<AlignedWord>> = path
        .source_to_target
        .iter()
        .enumerate()
        .map(|(src_idx, &tgt_idx)| {
            if tgt_idx >= 0
                && (tgt_idx as usize) < whisper_words.len()
                && words_match(
                    &source_words[src_idx],
                    &whisper_words[tgt_idx as usize].text,
                )
            {
                Some(whisper_words[tgt_idx as usize].clone())
            } else {
                None
            }
        })
        .collect();
    let matched_words = aligned_target.iter().filter(|w| w.is_some()).count();

    let interpolated = interpolate_gaps(&source_words, &aligned_target)?;
    let missed_words = interpolated.iter().filter(|w| w.confidence == 0.0).count();

    let mut cue_words: Vec<Vec<AlignedWord>> = vec![Vec::new(); srt.cues.len()];
    for (i, word) in interpolated.iter().enumerate() {
        if let Some(&cue_idx) = word_to_cue.get(i) {
            if cue_idx < cue_words.len() {
                cue_words[cue_idx].push(word.clone());
            }
        }
    }

    let sources: Vec<CueSource> = srt
        .cues
        .iter()
        .enumerate()
        .map(|(cue_idx, original)| CueSource {
            index: original.index,
            text: original.text.clone(),
            words: cue_words[cue_idx].clone(),
            fallback_start_ms: original.start_ms,
            fallback_end_ms: original.end_ms,
        })
        .collect();

    let new_cues: Vec<SrtCue> = apply_cue_timing_policy(&sources);

    Ok((
        SrtFile {
            cues: new_cues,
            path: srt.path.clone(),
        },
        AlignStats {
            total_words: source_words.len(),
            matched_words,
            missed_words,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f64, end: f64) -> AlignedWord {
        AlignedWord::new(text, start, end, 0.9)
    }

    fn srt() -> SrtFile {
        SrtFile {
            cues: vec![
                SrtCue::new(1, 5000, 8000, "hola mundo"),
                SrtCue::new(2, 9000, 12000, "chau mundo"),
            ],
            path: Some("test.srt".to_string()),
        }
    }

    #[test]
    fn flattens_words_with_cue_mapping() {
        let (words, map) = flatten_cue_words(&srt());
        assert_eq!(words, vec!["hola", "mundo", "chau", "mundo"]);
        assert_eq!(map, vec![0, 0, 1, 1]);
    }

    #[test]
    fn aligns_cues_to_whisper_word_timestamps() {
        let whisper = vec![
            word("hola", 1.0, 1.5),
            word("mundo", 1.6, 2.2),
            word("chau", 3.0, 3.4),
            word("mundo", 3.5, 4.0),
        ];
        let (aligned, stats) = align_srt_with_words(&srt(), &whisper).unwrap();
        assert_eq!(aligned.cues.len(), 2);
        assert_eq!(aligned.cues[0].start_ms, 1000);
        assert_eq!(aligned.cues[0].end_ms, 2320);
        assert_eq!(aligned.cues[1].start_ms, 3000);
        assert_eq!(aligned.cues[1].end_ms, 4120);
        assert_eq!(aligned.cues[0].text, "hola mundo");
        assert_eq!(stats.matched_words, 4);
        assert_eq!(stats.total_words, 4);
        assert_eq!(stats.missed_words, 0);
    }

    #[test]
    fn missing_words_are_interpolated() {
        let whisper = vec![word("hola", 1.0, 1.5), word("chau", 3.0, 3.4)];
        let (aligned, stats) = align_srt_with_words(&srt(), &whisper).unwrap();
        // "mundo" x2 were missed: interpolated inside the gaps.
        assert_eq!(stats.missed_words, 2);
        assert_eq!(aligned.cues[0].start_ms, 1000);
        assert!(aligned.cues[1].start_ms >= aligned.cues[0].end_ms + 50);
    }

    #[test]
    fn accents_and_punctuation_still_anchor_words() {
        let srt_accented = SrtFile {
            cues: vec![SrtCue::new(1, 0, 1000, "¡Canción del corazón!")],
            path: None,
        };
        let whisper = vec![
            word("cancion", 1.0, 1.3),
            word("del", 1.4, 1.5),
            word("corazon", 1.6, 2.0),
        ];
        let (aligned, stats) = align_srt_with_words(&srt_accented, &whisper).unwrap();
        assert_eq!(stats.matched_words, 3);
        assert_eq!(stats.missed_words, 0);
        assert_eq!(aligned.cues[0].start_ms, 1000);
    }

    #[test]
    fn mismatched_diagonal_is_not_used_as_anchor() {
        let srt_one = SrtFile {
            cues: vec![SrtCue::new(1, 5000, 8000, "hola mundo")],
            path: None,
        };
        let whisper = vec![word("hola", 1.0, 1.5), word("planeta", 12.0, 12.5)];
        let (aligned, stats) = align_srt_with_words(&srt_one, &whisper).unwrap();
        // "mundo" no coincide con "planeta": no debe anclarse a los 12 s.
        assert_eq!(stats.matched_words, 1);
        assert_eq!(stats.missed_words, 1);
        assert!(aligned.cues[0].end_ms < 11000);
    }

    #[test]
    fn errors_on_empty_srt_or_words() {
        let empty = SrtFile {
            cues: vec![SrtCue::new(1, 0, 1000, "   ")],
            path: None,
        };
        assert!(align_srt_with_words(&empty, &[word("a", 0.0, 1.0)]).is_err());
        assert!(align_srt_with_words(&srt(), &[]).is_err());
    }
}
