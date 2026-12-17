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

fn capitalize_first(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(c) => c.to_uppercase().collect::<String>() + ch.as_str(),
        None => String::new(),
    }
}

/// Parte el texto en 1–2 líneas de hasta `MAX_LINE` caracteres, balanceadas.
fn wrap_lines_balanced(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let total: usize = words.iter().map(|w| w.chars().count()).sum::<usize>()
        + words.len().saturating_sub(1);
    if total <= MAX_LINE {
        return vec![text.to_string()];
    }
    let mut best: Option<(usize, String, String)> = None;
    for split in 1..words.len() {
        let l1 = words[..split].join(" ");
        let l2 = words[split..].join(" ");
        let n1 = l1.chars().count();
        let n2 = l2.chars().count();
        if n1 <= MAX_LINE && n2 <= MAX_LINE {
            let worst = n1.max(n2);
            if best.as_ref().map(|(w, _, _)| worst < *w).unwrap_or(true) {
                best = Some((worst, l1, l2));
            }
        }
    }
    if let Some((_, l1, l2)) = best {
        return vec![l1, l2];
    }
    // No entra en 2 líneas: devuelve el ajuste greedy (el llamador lo evita
    // cortando el cue antes de pasarse de 2 líneas).
    let mut lines = Vec::new();
    let mut cur = String::new();
    for w in words {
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

fn fits_two_lines(text: &str) -> bool {
    let lines = wrap_lines_balanced(text);
    !lines.is_empty()
        && lines.len() <= 2
        && lines.iter().all(|l| l.chars().count() <= MAX_LINE)
}

/// Arma subtítulos legibles a partir de las palabras de Whisper/Groq:
/// 1–2 líneas de ≤ 42 caracteres, hasta 6 s, cortes en pausas y puntuación,
/// sin perder palabras ni solapar tiempos.
pub fn srt_from_words(words: &[AlignedWord]) -> Result<SrtFile, String> {
    struct Piece {
        text: String,
        start: i64,
        end: i64,
    }
    let mut tokens: Vec<Piece> = Vec::new();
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
        tokens.push(Piece { text, start, end });
    }

    let mut cues: Vec<SrtCue> = Vec::new();

    fn flush(cur: &mut Vec<Piece>, cues: &mut Vec<SrtCue>) {
        if cur.is_empty() {
            return;
        }
        let start = cur.iter().map(|p| p.start).min().unwrap_or(0);
        let last_end = cur.iter().map(|p| p.end).max().unwrap_or(start);
        let mut end = last_end + 100;
        if end - start < MIN_CUE_MS {
            end = start + MIN_CUE_MS;
        }
        if end - start > MAX_CUE_MS {
            end = start + MAX_CUE_MS;
        }
        let join = cur
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        cur.clear();
        let lines = wrap_lines_balanced(&join);
        if lines.is_empty() {
            return;
        }
        let text = lines
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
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

    let mut cur: Vec<Piece> = Vec::new();
    for token in tokens {
        if let Some(last) = cur.last()
            && token.start - last.end > GAP_MS
        {
            flush(&mut cur, &mut cues);
        }
        if !cur.is_empty() {
            let prospective = cur
                .iter()
                .map(|p| p.text.as_str())
                .chain(std::iter::once(token.text.as_str()))
                .collect::<Vec<_>>()
                .join(" ");
            let first_start = cur.first().map(|p| p.start).unwrap_or(token.start);
            let duration = token.end - first_start;
            if duration > MAX_CUE_MS || !fits_two_lines(&prospective) {
                flush(&mut cur, &mut cues);
            }
        }
        let ends_sentence = matches!(
            token.text.chars().last(),
            Some('.') | Some('!') | Some('?') | Some('…')
        );
        let ends_clause = matches!(
            token.text.chars().last(),
            Some(',') | Some(';') | Some(':')
        );
        cur.push(Piece {
            text: token.text,
            start: token.start,
            end: token.end,
        });
        let cur_start = cur.first().map(|p| p.start).unwrap_or(0);
        let cur_end = cur.iter().map(|p| p.end).max().unwrap_or(cur_start);
        let cur_len: usize = cur
            .iter()
            .map(|p| p.text.chars().count() + 1)
            .sum::<usize>();
        if (ends_sentence && (cur_end - cur_start >= 900 || cur_len >= 24))
            || (ends_clause && cur_len >= 30)
        {
            flush(&mut cur, &mut cues);
        }
    }
    flush(&mut cur, &mut cues);

    for i in 0..cues.len() {
        if i > 0 && cues[i].start_ms < cues[i - 1].end_ms + 10 {
            let prev_start = cues[i - 1].start_ms;
            let new_prev_end = (cues[i].start_ms - 10).max(prev_start + 300);
            if new_prev_end < cues[i].end_ms {
                cues[i - 1].end_ms = new_prev_end;
            }
            if cues[i].start_ms <= cues[i - 1].end_ms {
                cues[i].start_ms = cues[i - 1].end_ms + 10;
            }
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
    fn never_drops_words_and_keeps_lines_short() {
        let mut words = Vec::new();
        let mut t = 0.0;
        for i in 0..80 {
            words.push(w("palabra", t, t + 0.28));
            t += 0.32;
            let _ = i;
        }
        let srt = srt_from_words(&words).unwrap();
        assert!(srt.cues.len() > 2);
        let joined: Vec<String> = srt
            .cues
            .iter()
            .flat_map(|c| {
                c.text
                    .to_lowercase()
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(joined.len(), 80);
        for c in &srt.cues {
            let lines: Vec<&str> = c.text.lines().collect();
            assert!(lines.len() <= 2, "más de 2 líneas: {:?}", c.text);
            for l in lines {
                assert!(l.chars().count() <= MAX_LINE, "línea larga: {l}");
            }
            assert!(c.end_ms - c.start_ms <= MAX_CUE_MS);
            assert!(c.end_ms - c.start_ms >= 300);
        }
        for pair in srt.cues.windows(2) {
            assert!(pair[1].start_ms > pair[0].end_ms);
        }
    }

    #[test]
    fn breaks_at_sentence_end_and_balances_lines() {
        let words = vec![
            w("esta", 0.0, 0.2),
            w("es", 0.3, 0.45),
            w("una", 0.5, 0.7),
            w("frase", 0.75, 1.0),
            w("completa.", 1.05, 1.4),
            w("ahora", 1.8, 2.0),
            w("viene", 2.1, 2.4),
            w("otra", 2.5, 2.7),
            w("idea", 2.8, 3.1),
            w("distinta", 3.2, 3.6),
        ];
        let srt = srt_from_words(&words).unwrap();
        assert_eq!(srt.cues.len(), 2);
        assert!(srt.cues[0].text.ends_with("completa."));
        assert!(srt.cues[1].text.to_lowercase().starts_with("ahora"));
        // Líneas balanceadas cuando el cue es largo.
        let long: Vec<AlignedWord> = "uno dos tres cuatro cinco seis siete ocho nueve diez once doce trece catorce"
            .split_whitespace()
            .enumerate()
            .map(|(i, t)| w(t, i as f64 * 0.3, i as f64 * 0.3 + 0.25))
            .collect();
        let srt2 = srt_from_words(&long).unwrap();
        for c in &srt2.cues {
            let lines: Vec<&str> = c.text.lines().collect();
            if lines.len() == 2 {
                let a = lines[0].chars().count();
                let b = lines[1].chars().count();
                assert!(a <= MAX_LINE && b <= MAX_LINE);
                assert!((a as i32 - b as i32).abs() <= 12, "desbalanceadas: {lines:?}");
            }
        }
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
