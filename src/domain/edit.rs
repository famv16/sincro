//! Cue editing operations: split, merge, delete and renumbering.

use super::srt::SrtCue;

/// Renumber cues sequentially starting at 1.
pub fn renumber(cues: &mut [SrtCue]) {
    for (i, cue) in cues.iter_mut().enumerate() {
        cue.index = (i + 1) as u32;
    }
}

/// Split the cue at `idx` at `at_ms`, distributing its words by time proportion.
pub fn split_cue(cues: &mut Vec<SrtCue>, idx: usize, at_ms: i64) -> Result<(), String> {
    let cue = cues
        .get(idx)
        .ok_or_else(|| "subtítulo inexistente".to_string())?;
    if at_ms <= cue.start_ms || at_ms >= cue.end_ms {
        return Err("el punto de corte debe estar dentro del subtítulo".to_string());
    }
    let words: Vec<&str> = cue.text.split_whitespace().collect();
    if words.len() < 2 {
        return Err("no se puede partir un subtítulo de una sola palabra".to_string());
    }
    let span = (cue.end_ms - cue.start_ms) as f64;
    let fraction = (at_ms - cue.start_ms) as f64 / span;
    let mut cut = (words.len() as f64 * fraction).round() as usize;
    cut = cut.clamp(1, words.len() - 1);

    let first_text = words[..cut].join(" ");
    let second_text = words[cut..].join(" ");

    let original = &cues[idx];
    let first = SrtCue {
        index: original.index,
        start_ms: original.start_ms,
        end_ms: at_ms,
        text: first_text,
        confidence: original.confidence,
    };
    let second = SrtCue {
        index: original.index + 1,
        start_ms: at_ms,
        end_ms: original.end_ms,
        text: second_text,
        confidence: original.confidence,
    };
    cues[idx] = first;
    cues.insert(idx + 1, second);
    renumber(cues);
    Ok(())
}

/// Merge cue `idx` with the following cue (text joined by a space).
pub fn merge_with_next(cues: &mut Vec<SrtCue>, idx: usize) -> Result<(), String> {
    if idx + 1 >= cues.len() {
        return Err("no hay subtítulo siguiente para fusionar".to_string());
    }
    let next = cues.remove(idx + 1);
    let cue = &mut cues[idx];
    if !cue.text.trim().is_empty() && !next.text.trim().is_empty() {
        cue.text.push(' ');
    }
    cue.text.push_str(&next.text);
    cue.end_ms = cue.end_ms.max(next.end_ms);
    renumber(cues);
    Ok(())
}

/// Delete the cue at `idx`.
pub fn delete_cue(cues: &mut Vec<SrtCue>, idx: usize) -> Result<(), String> {
    if idx >= cues.len() {
        return Err("subtítulo inexistente".to_string());
    }
    cues.remove(idx);
    renumber(cues);
    Ok(())
}

/// Move the cue's text (and confidence) one position up (`delta = -1`) or down
/// (`delta = 1`), keeping the timings where they are.
pub fn move_cue(cues: &mut [SrtCue], idx: usize, delta: isize) -> Result<(), String> {
    let target = idx as isize + delta;
    if idx >= cues.len() || target < 0 || target as usize >= cues.len() {
        return Err("no hay subtítulo en esa dirección".to_string());
    }
    let target = target as usize;
    let text = cues[idx].text.clone();
    let conf = cues[idx].confidence;
    cues[idx].text = cues[target].text.clone();
    cues[idx].confidence = cues[target].confidence;
    cues[target].text = text;
    cues[target].confidence = conf;
    Ok(())
}

/// Insert a new cue at `at_ms`: if the playhead is inside a cue, split it;
/// otherwise insert a new 2-second cue at that time.
pub fn add_cue_at(cues: &mut Vec<SrtCue>, at_ms: i64) -> Result<(), String> {
    if let Some(idx) = cues
        .iter()
        .position(|c| at_ms > c.start_ms && at_ms < c.end_ms)
    {
        return split_cue(cues, idx, at_ms);
    }
    let cue = SrtCue::new(
        (cues.len() + 1) as u32,
        at_ms,
        at_ms + 2000,
        "Nuevo subtítulo",
    );
    let pos = cues
        .iter()
        .position(|c| c.start_ms > at_ms)
        .unwrap_or(cues.len());
    cues.insert(pos, cue);
    renumber(cues);
    Ok(())
}

/// Merge cue `idx` with the previous cue.
pub fn merge_with_prev(cues: &mut Vec<SrtCue>, idx: usize) -> Result<(), String> {
    if idx == 0 {
        return Err("no hay subtítulo anterior para fusionar".to_string());
    }
    merge_with_next(cues, idx - 1)
}

/// Insert a copied cue at `at_ms` (keeping its duration), sorted by start time.
pub fn paste_cue(cues: &mut Vec<SrtCue>, template: &SrtCue, at_ms: i64) -> Result<(), String> {
    let duration = (template.end_ms - template.start_ms).max(1);
    let mut cue = template.clone();
    cue.start_ms = at_ms.max(0);
    cue.end_ms = cue.start_ms + duration;
    let pos = cues
        .iter()
        .position(|c| c.start_ms > cue.start_ms)
        .unwrap_or(cues.len());
    cues.insert(pos, cue);
    renumber(cues);
    Ok(())
}

/// Minimum cue duration kept by timeline dragging, so a block never becomes
/// impossible to grab or grow again.
pub const MIN_CUE_DURATION_MS: i64 = 100;

/// Change a cue's timing without clamping against its neighbours: overlaps are
/// allowed (the editor flags them as «⚠ solapa») and the cue keeps its duration
/// when dragged. A minimum duration is enforced so small blocks can always be
/// selected and enlarged again. Returns the final (start, end).
pub fn resize_cue(cues: &mut [SrtCue], idx: usize, start_ms: i64, end_ms: i64) -> (i64, i64) {
    if idx >= cues.len() {
        return (start_ms, end_ms);
    }
    let cur = &cues[idx];
    let mut start = start_ms.max(0);
    let mut end = end_ms.max(0);
    if end - start < MIN_CUE_DURATION_MS {
        // Elegir qué borde se movió: si se movió el inicio, se mantiene el fin;
        // si se movió el fin, se mantiene el inicio.
        let start_moved = (start - cur.start_ms).abs();
        let end_moved = (end - cur.end_ms).abs();
        if start_moved > end_moved {
            start = (end - MIN_CUE_DURATION_MS).max(0);
        } else {
            end = start + MIN_CUE_DURATION_MS;
        }
    }
    if end <= start {
        end = start + MIN_CUE_DURATION_MS;
    }
    cues[idx].start_ms = start;
    cues[idx].end_ms = end;
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<SrtCue> {
        vec![
            SrtCue::new(1, 1000, 4000, "uno dos tres cuatro"),
            SrtCue::new(2, 5000, 7000, "cinco seis"),
        ]
    }

    #[test]
    fn splits_words_by_time_proportion() {
        let mut cues = sample();
        split_cue(&mut cues, 0, 2500).unwrap();
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 2500);
        assert_eq!(cues[1].start_ms, 2500);
        assert_eq!(cues[1].end_ms, 4000);
        assert_eq!(cues[0].text, "uno dos");
        assert_eq!(cues[1].text, "tres cuatro");
        assert_eq!(
            cues.iter().map(|c| c.index).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn rejects_split_outside_range_or_single_word() {
        let mut cues = sample();
        assert!(split_cue(&mut cues, 0, 500).is_err());
        assert!(split_cue(&mut cues, 0, 4500).is_err());
        cues.push(SrtCue::new(3, 8000, 9000, "solo"));
        assert!(split_cue(&mut cues, 2, 8500).is_err());
        assert_eq!(cues.len(), 3);
    }

    #[test]
    fn merges_with_next_and_renumbers() {
        let mut cues = sample();
        merge_with_next(&mut cues, 0).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "uno dos tres cuatro cinco seis");
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 7000);
        assert_eq!(cues[0].index, 1);
        assert!(merge_with_next(&mut cues, 0).is_err());
    }

    #[test]
    fn deletes_and_renumbers() {
        let mut cues = sample();
        delete_cue(&mut cues, 0).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].index, 1);
        assert_eq!(cues[0].text, "cinco seis");
        assert!(delete_cue(&mut cues, 5).is_err());
    }

    #[test]
    fn move_cue_swaps_text_down_and_up() {
        let mut cues = sample();
        move_cue(&mut cues, 0, 1).unwrap();
        assert_eq!(cues[0].text, "cinco seis");
        assert_eq!(cues[1].text, "uno dos tres cuatro");
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[1].start_ms, 5000);
        move_cue(&mut cues, 1, -1).unwrap();
        assert_eq!(cues[0].text, "uno dos tres cuatro");
        assert!(move_cue(&mut cues, 1, 1).is_err());
    }

    #[test]
    fn add_cue_splits_inside_or_inserts_in_gap() {
        let mut cues = sample();
        add_cue_at(&mut cues, 2500).unwrap();
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].text, "uno dos");
        add_cue_at(&mut cues, 9000).unwrap();
        assert_eq!(cues.len(), 4);
        assert_eq!(cues.last().unwrap().start_ms, 9000);
        assert_eq!(cues.last().unwrap().end_ms, 11000);
        assert_eq!(
            cues.iter().map(|c| c.index).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    #[test]
    fn merge_with_prev_joins_into_previous() {
        let mut cues = sample();
        merge_with_prev(&mut cues, 1).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "uno dos tres cuatro cinco seis");
        assert!(merge_with_prev(&mut cues, 0).is_err());
    }

    #[test]
    fn paste_cue_inserts_sorted_with_original_duration() {
        let mut cues = sample();
        let template = SrtCue::new(1, 0, 1500, "copiado");
        paste_cue(&mut cues, &template, 300).unwrap();
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].text, "copiado");
        assert_eq!(cues[0].start_ms, 300);
        assert_eq!(cues[0].end_ms, 1800);
        assert_eq!(
            cues.iter().map(|c| c.index).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn resize_allows_overlap_and_keeps_duration() {
        let mut cues = sample();
        // Mover el cue 1 a la izquierda solapando al 0 no debe encogerlo.
        let (s, e) = resize_cue(&mut cues, 1, 1500, 3500);
        assert_eq!((s, e), (1500, 3500));
        assert_eq!(cues[1].end_ms - cues[1].start_ms, 2000);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1000, 4000));
        // Agrandar el cue 0 hacia la derecha puede invadir al siguiente.
        let (s, e) = resize_cue(&mut cues, 0, 1000, 6000);
        assert_eq!((s, e), (1000, 6000));
    }

    #[test]
    fn resize_keeps_min_duration_and_can_grow_again() {
        let mut cues = sample();
        // Achicar de más no lo colapsa a 0: queda en el mínimo y se puede volver a agrandar.
        let (s, e) = resize_cue(&mut cues, 0, 1000, 60);
        assert_eq!((s, e), (1000, 1000 + MIN_CUE_DURATION_MS));
        let (s2, e2) = resize_cue(&mut cues, 0, 1000, 2500);
        assert_eq!((s2, e2), (1000, 2500));
        // Mover un bloque diminuto conserva al menos el mínimo.
        let (s3, e3) = resize_cue(&mut cues, 0, 3000, 3030);
        assert!(e3 - s3 >= MIN_CUE_DURATION_MS);
    }
}
