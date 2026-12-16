//! Genera un SRT desde palabras de Whisper (local y gratis) o alinea una letra
//! pegada a mano a los tiempos que Whisper detectó en el audio.

use crate::domain::aligner::{AlignStats, align_srt_with_words};
use crate::domain::models::AlignedWord;
use crate::domain::srt::{SrtCue, SrtFile};

const MAX_LINE: usize = 42;
const MAX_CUE_MS: i64 = 6000;
const MIN_CUE_MS: i64 = 700;
const GAP_MS: i64 = 650;

/// Saca marcas no habladas (`[Música]`, `(aplausos)`, `♪`, `*`) y normaliza espacios.
fn clean_text(s: &str) -> String {
    let mut out = String::new();
    let mut paren = 0i32;
    let mut brack = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => {
                paren += 1;
                continue;
            }
            ')' => {
                paren = (paren - 1).max(0);
                continue;
            }
            '[' => {
                brack += 1;
                continue;
            }
            ']' => {
                brack = (brack - 1).max(0);
                continue;
            }
            '♪' | '♫' | '*' => continue,
            _ => {}
        }
        if paren == 0 && brack == 0 {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_alnum(s: &str) -> bool {
    s.chars().any(|c| c.is_alphanumeric())
}

fn wrap_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        if cur.is_empty() {
            cur.push_str(w);
        } else if cur.chars().count() + 1 + w.chars().count() <= MAX_LINE {
            cur.push(' ');
            cur.push_str(w);
        } else {
            lines.push(std::mem::take(&mut cur));
            cur.push_str(w);
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn capitalize_first(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(c) => c.to_uppercase().collect::<String>() + ch.as_str(),
        None => String::new(),
    }
}

/// Arma cues legibles (1–2 líneas, ≤ 6 s) a partir de las palabras de Whisper.
pub fn srt_from_words(words: &[AlignedWord]) -> Result<SrtFile, String> {
    let mut cues: Vec<SrtCue> = Vec::new();
    let mut cur: Vec<(String, i64, i64)> = Vec::new();

    fn flush(cur: &mut Vec<(String, i64, i64)>, cues: &mut Vec<SrtCue>) {
        if cur.is_empty() {
            return;
        }
        let start = cur.iter().map(|(_, s, _)| *s).min().unwrap_or(0);
        let last_end = cur.iter().map(|(_, _, e)| *e).max().unwrap_or(start);
        let mut end = last_end + 90;
        if end - start < MIN_CUE_MS {
            end = start + MIN_CUE_MS;
        }
        if end - start > MAX_CUE_MS {
            end = start + MAX_CUE_MS;
        }
        let join = cur
            .iter()
            .map(|(t, _, _)| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        cur.clear();
        let lines = wrap_lines(&join);
        if lines.is_empty() {
            return;
        }
        let text = lines.into_iter().take(2).collect::<Vec<_>>().join("\n");
        if !has_alnum(&text) {
            return;
        }
        let idx = cues.len() as u32 + 1;
        cues.push(SrtCue::new(
            idx,
            start.max(0),
            end.max(start + 300),
            capitalize_first(&text),
        ));
    }

    for w in words {
        let text = clean_text(&w.text);
        if text.is_empty() || !has_alnum(&text) {
            continue;
        }
        let start = (w.start.max(0.0) * 1000.0).round() as i64;
        let mut end = (w.end.max(w.start) * 1000.0).round() as i64;
        if end <= start {
            end = start + 140;
        }
        if let Some((_, _, last_end)) = cur.last()
            && start - *last_end > GAP_MS
        {
            flush(&mut cur, &mut cues);
        }
        let joined_len: usize = cur.iter().map(|(t, _, _)| t.chars().count() + 1).sum::<usize>()
            + text.chars().count();
        let first_start = cur.first().map(|(_, s, _)| *s).unwrap_or(start);
        let too_long = joined_len > MAX_LINE * 2;
        let too_long_time = end - first_start > MAX_CUE_MS;
        if !cur.is_empty() && (too_long || too_long_time) {
            flush(&mut cur, &mut cues);
        }
        let ends_sentence = matches!(
            text.chars().last(),
            Some('.') | Some('!') | Some('?') | Some('…')
        );
        cur.push((text, start, end));
        let cur_start = cur.first().unwrap().1;
        let cur_end = cur.iter().map(|(_, _, e)| *e).max().unwrap_or(cur_start);
        if ends_sentence && cur_end - cur_start >= 1200 {
            flush(&mut cur, &mut cues);
        }
    }
    flush(&mut cur, &mut cues);

    for i in 0..cues.len() {
        if i > 0 && cues[i].start_ms < cues[i - 1].end_ms + 10 {
            cues[i].start_ms = cues[i - 1].end_ms + 10;
        }
        if cues[i].end_ms <= cues[i].start_ms {
            cues[i].end_ms = cues[i].start_ms + 400;
        }
    }
    if cues.is_empty() {
        return Err("Whisper no devolvió texto reconocible".to_string());
    }
    Ok(SrtFile { cues, path: None })
}

/// Toma una letra pegada (una línea por subtítulo) y la alinea a los tiempos de Whisper.
pub fn align_lyrics(
    lyrics: &str,
    words: &[AlignedWord],
    duration_s: f64,
) -> Result<(SrtFile, AlignStats), String> {
    let lines: Vec<String> = lyrics
        .lines()
        .map(clean_text)
        .filter(|l| has_alnum(l))
        .collect();
    if lines.is_empty() {
        return Err("pegá la letra (una línea por subtítulo)".to_string());
    }
    if words.is_empty() {
        return Err("Whisper no detectó palabras en el audio".to_string());
    }
    let start_s = words.first().map(|w| w.start.max(0.0)).unwrap_or(0.0);
    let mut end_s = words.iter().map(|w| w.end).fold(start_s, f64::max);
    if end_s <= start_s {
        end_s = duration_s.max(start_s + 1.0);
    }
    let total_weight: f64 = lines.iter().map(|l| l.chars().count().max(1) as f64).sum();
    let span = (end_s - start_s).max(0.5);
    let mut t = start_s;
    let mut cues = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let share = line.chars().count().max(1) as f64 / total_weight * span;
        let s = t;
        let e = if i + 1 == lines.len() {
            end_s
        } else {
            (t + share).max(s + 0.3)
        }
        .min(end_s);
        t = e;
        cues.push(SrtCue::new(
            i as u32 + 1,
            (s * 1000.0).round() as i64,
            (e * 1000.0).round() as i64,
            line.clone(),
        ));
    }
    let srt = SrtFile { cues, path: None };
    align_srt_with_words(&srt, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f64, end: f64) -> AlignedWord {
        AlignedWord::new(text, start, end, 0.9)
    }

    #[test]
    fn builds_cues_from_words_with_gaps() {
        let words = vec![
            w("hola", 0.2, 0.5),
            w("mundo", 0.6, 0.9),
            w("otra", 2.5, 2.8),
            w("frase", 2.9, 3.4),
        ];
        let srt = srt_from_words(&words).unwrap();
        assert_eq!(srt.cues.len(), 2);
        assert_eq!(srt.cues[0].text, "Hola mundo");
        assert_eq!(srt.cues[0].start_ms, 200);
        assert_eq!(srt.cues[1].text, "Otra frase");
    }

    #[test]
    fn strips_noise_and_skips_empty() {
        let words = vec![w("[Música]", 0.1, 0.5), w("hola", 0.6, 0.9), w("♪", 1.0, 1.2)];
        let srt = srt_from_words(&words).unwrap();
        assert_eq!(srt.cues.len(), 1);
        assert_eq!(srt.cues[0].text, "Hola");
    }

    #[test]
    fn long_phrase_is_split_and_never_overlaps() {
        let mut words = Vec::new();
        for i in 0..30 {
            let t = i as f64 * 0.35;
            words.push(w("palabra", t, t + 0.3));
        }
        let srt = srt_from_words(&words).unwrap();
        assert!(srt.cues.len() > 1);
        for c in &srt.cues {
            assert!(c.end_ms - c.start_ms <= MAX_CUE_MS + 200);
            for line in c.text.lines() {
                assert!(line.chars().count() <= MAX_LINE);
            }
        }
        for pair in srt.cues.windows(2) {
            assert!(pair[1].start_ms > pair[0].end_ms);
        }
    }

    #[test]
    fn empty_words_is_an_error() {
        assert!(srt_from_words(&[]).is_err());
    }

    #[test]
    fn aligns_pasted_lyrics_to_word_times() {
        let words = vec![
            w("hola", 1.0, 1.4),
            w("mundo", 1.5, 1.9),
            w("chau", 5.0, 5.4),
            w("mundo", 5.5, 5.9),
        ];
        let (srt, _) = align_lyrics("hola mundo\nchau mundo\n", &words, 6.0).unwrap();
        assert_eq!(srt.cues.len(), 2);
        assert_eq!(srt.cues[0].text, "hola mundo");
        assert_eq!(srt.cues[1].text, "chau mundo");
        assert!(srt.cues[0].start_ms <= 1100);
        assert!(srt.cues[1].start_ms >= 4500);
    }
}
