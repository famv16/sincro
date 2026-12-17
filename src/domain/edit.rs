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

/// Minimum cue duration kept by timeline dragging/resizing, so a block never
/// becomes impossible to grab or grow again.
pub const MIN_CUE_DURATION_MS: i64 = 100;
/// Gap kept between adjacent cues (no overlaps are created by dragging).
pub const CUE_GAP_MS: i64 = 10;

/// Which edge/operation is being dragged on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeMode {
    Move,
    Start,
    End,
}

/// Change a cue's timing without overlapping its neighbours and without
/// shrinking it: moving preserves the duration (clamped where it hits a
/// neighbour), resizing clamps only the dragged edge and keeps at least
/// `MIN_CUE_DURATION_MS`. Returns the final (start, end).
pub fn resize_cue(
    cues: &mut [SrtCue],
    idx: usize,
    start_ms: i64,
    end_ms: i64,
    mode: ResizeMode,
) -> (i64, i64) {
    if idx >= cues.len() {
        return (start_ms, end_ms);
    }
    let prev_end = idx.checked_sub(1).map(|i| cues[i].end_ms);
    let next_start = cues.get(idx + 1).map(|c| c.start_ms);
    let cur_start = cues[idx].start_ms;
    let cur_end = cues[idx].end_ms;
    let min_start_bound = prev_end.map(|p| p + CUE_GAP_MS).unwrap_or(0).max(0);

    let (new_start, new_end) = match mode {
        ResizeMode::Move => {
            let dur = (end_ms - start_ms).max(MIN_CUE_DURATION_MS);
            let max_start_bound = next_start
                .map(|n| n - CUE_GAP_MS - dur)
                .unwrap_or(i64::MAX);
            if min_start_bound > max_start_bound {
                return (cur_start, cur_end);
            }
            let s = start_ms.clamp(min_start_bound, max_start_bound.max(min_start_bound));
            (s, s + dur)
        }
        ResizeMode::Start => {
            let e = cur_end;
            let max_start_bound = e - MIN_CUE_DURATION_MS;
            if min_start_bound > max_start_bound {
                return (cur_start, cur_end);
            }
            let s = start_ms.clamp(min_start_bound, max_start_bound);
            (s, e)
        }
        ResizeMode::End => {
            let s = cur_start;
            let min_end_bound = s + MIN_CUE_DURATION_MS;
            let max_end_bound = next_start
                .map(|n| n - CUE_GAP_MS)
                .unwrap_or(i64::MAX);
            if min_end_bound > max_end_bound {
                return (cur_start, cur_end);
            }
            let e = end_ms.clamp(min_end_bound, max_end_bound.max(min_end_bound));
            (s, e)
        }
    };
    cues[idx].start_ms = new_start;
    cues[idx].end_ms = new_end;
    (new_start, new_end)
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
    fn move_clamps_without_overlap_and_keeps_duration() {
        let mut cues = sample();
        // Mover el cue 1 encima del 0: se frena antes del 0 sin encogerse.
        let (s, e) = resize_cue(&mut cues, 1, 1000, 3000, ResizeMode::Move);
        assert_eq!(s, cues[0].end_ms + CUE_GAP_MS);
        assert_eq!(e - s, 2000);
        assert!(s >= cues[0].end_ms + CUE_GAP_MS);
        // Agregar un tercero y mover el 1 contra el tercero: no lo achica.
        cues.push(SrtCue::new(3, 9000, 10000, "fin"));
        let (s2, e2) = resize_cue(&mut cues, 1, 8500, 10500, ResizeMode::Move);
        assert_eq!(e2, 9000 - CUE_GAP_MS);
        assert_eq!(e2 - s2, 2000);
    }

    #[test]
    fn resize_edges_clamp_against_neighbours_and_keep_min_duration() {
        let mut cues = sample();
        // Agrandar el fin del cue 0 no puede invadir al cue 1.
        let (_, e) = resize_cue(&mut cues, 0, 1000, 6000, ResizeMode::End);
        assert_eq!(e, 5000 - CUE_GAP_MS);
        // Mover el inicio del cue 1 no puede invadir al cue 0.
        let (s, e) = resize_cue(&mut cues, 1, 0, 7000, ResizeMode::Start);
        assert_eq!(s, cues[0].end_ms + CUE_GAP_MS);
        assert_eq!(e, 7000);
        // Achicar de más mantiene el mínimo y luego se puede volver a agrandar.
        let (s2, e2) = resize_cue(&mut cues, 0, 1000, 60, ResizeMode::End);
        assert_eq!(e2 - s2, MIN_CUE_DURATION_MS);
        let (_, e3) = resize_cue(&mut cues, 0, 1000, 2500, ResizeMode::End);
        assert_eq!(e3, 2500);
    }

    #[test]
    fn no_overlap_is_ever_created_by_resize() {
        let mut cues = sample();
        for (mode, s, e) in [
            (ResizeMode::Move, 3000, 5000),
            (ResizeMode::Move, 5000, 7000),
            (ResizeMode::Start, 0, 7000),
            (ResizeMode::End, 1000, 99999),
        ] {
            let (ns, ne) = resize_cue(&mut cues, 1, s, e, mode);
            assert!(ne > ns);
            assert!(ns >= cues[0].end_ms + CUE_GAP_MS, "solape con anterior: {ns}");
        }
        // El cue 0 no puede crecer dentro del cue 1.
        let (_, e) = resize_cue(&mut cues, 0, 1000, 99999, ResizeMode::End);
        assert!(e <= cues[1].start_ms - CUE_GAP_MS);
    }
}
