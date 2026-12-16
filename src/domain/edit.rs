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
}
