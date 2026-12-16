//! SRT cue data model, parser, serializer and validator.
//! Port of backend/models/srt_cue.py and backend/domain/srt_parser.py.

#[derive(Debug, Clone, PartialEq)]
pub struct SrtCue {
    pub index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub confidence: Option<f64>,
}

impl SrtCue {
    pub fn new(index: u32, start_ms: i64, end_ms: i64, text: impl Into<String>) -> Self {
        Self {
            index,
            start_ms,
            end_ms,
            text: text.into(),
            confidence: None,
        }
    }

    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SrtFile {
    pub cues: Vec<SrtCue>,
    pub path: Option<String>,
}

fn timestamp_to_ms(timestamp: &str) -> Option<i64> {
    let timestamp = timestamp.trim();
    let (clock, millis) = timestamp
        .rsplit_once([',', '.'])
        .map(|(c, m)| (c, m))
        .unwrap_or((timestamp, "0"));
    let parts: Vec<&str> = clock.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let s: i64 = parts[2].parse().ok()?;
    let ms: i64 = millis.parse().ok()?;
    Some(h * 3_600_000 + m * 60_000 + s * 1_000 + ms)
}

/// Format milliseconds as an SRT timestamp (`HH:MM:SS,mmm`).
pub fn ms_to_timestamp(ms: i64) -> String {
    let h = ms / 3_600_000;
    let rest = ms % 3_600_000;
    let m = rest / 60_000;
    let rest = rest % 60_000;
    let s = rest / 1_000;
    let ms = rest % 1_000;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Parse SRT content into an SRT file.
pub fn parse_srt(content: &str, path: Option<&str>) -> Result<SrtFile, String> {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();

    let mut cues = Vec::new();
    for block in trimmed.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let lines: Vec<&str> = block.lines().collect();
        if lines.is_empty() {
            continue;
        }

        // Locate the timing line (index line is optional like pysrt tolerates).
        let (index, timing_idx) = if lines[0].contains("-->") {
            ((cues.len() + 1) as u32, 0usize)
        } else {
            match lines[0].trim().parse::<u32>() {
                Ok(index) => (index, 1usize),
                Err(_) => continue,
            }
        };
        if timing_idx >= lines.len() {
            continue;
        }
        let timing_line = lines[timing_idx];
        let Some((left, right)) = timing_line.split_once("-->") else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) = (timestamp_to_ms(left), timestamp_to_ms(right)) else {
            continue;
        };

        let text = lines[timing_idx + 1..].join("\n").trim().to_string();

        cues.push(SrtCue {
            index,
            start_ms,
            end_ms,
            text,
            confidence: None,
        });
    }

    if cues.is_empty() {
        return Err("Parsed SRT contains no cues".to_string());
    }

    Ok(SrtFile {
        cues,
        path: path.map(|p| p.to_string()),
    })
}

/// Serialize cues back to SRT format.
pub fn serialize_srt(srt_file: &SrtFile) -> String {
    let mut lines: Vec<String> = Vec::new();
    for cue in &srt_file.cues {
        lines.push(cue.index.to_string());
        lines.push(format!(
            "{} --> {}",
            ms_to_timestamp(cue.start_ms),
            ms_to_timestamp(cue.end_ms)
        ));
        lines.push(cue.text.clone());
        lines.push(String::new());
    }
    let mut result = lines.join("\n");
    if !result.ends_with("\n\n") {
        result.push('\n');
    }
    result
}

impl SrtFile {
    pub fn to_srt(&self) -> String {
        serialize_srt(self)
    }

    /// Validate SRT structure. Returns a list of warning messages.
    pub fn validate(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for cue in &self.cues {
            if cue.end_ms <= cue.start_ms {
                warnings.push(format!(
                    "Cue {}: zero or negative duration ({} -> {})",
                    cue.index, cue.start_ms, cue.end_ms
                ));
            }
        }
        for pair in self.cues.windows(2) {
            let curr = &pair[0];
            let nxt = &pair[1];
            if nxt.start_ms < curr.end_ms {
                warnings.push(format!(
                    "Cue {} -> {}: overlapping ({} > {})",
                    curr.index, nxt.index, curr.end_ms, nxt.start_ms
                ));
            }
        }
        let mut expected: u32 = 1;
        for cue in &self.cues {
            if cue.index != expected {
                warnings.push(format!(
                    "Non-sequential index: expected {}, got {}",
                    expected, cue.index
                ));
                expected = cue.index + 1;
            } else {
                expected += 1;
            }
        }
        warnings
    }
}

/// Validate raw SRT content. Empty list means valid.
pub fn validate_srt(content: &str) -> Vec<String> {
    match parse_srt(content, None) {
        Err(err) => vec![err],
        Ok(file) => file.validate(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE_SRT: &str = "1\n00:00:01,000 --> 00:00:04,500\nHello world\n\n2\n00:00:05,000 --> 00:00:08,200\nThis is a test\nwith two lines\n";

    #[test]
    fn parses_basic_srt() {
        let srt_file = parse_srt(SIMPLE_SRT, None).unwrap();
        assert_eq!(srt_file.cues.len(), 2);
        assert_eq!(srt_file.cues[0].index, 1);
        assert_eq!(srt_file.cues[0].start_ms, 1000);
        assert_eq!(srt_file.cues[0].end_ms, 4500);
        assert_eq!(srt_file.cues[0].text, "Hello world");
        assert_eq!(srt_file.cues[1].text, "This is a test\nwith two lines");
    }

    #[test]
    fn parses_with_path() {
        let srt_file = parse_srt(SIMPLE_SRT, Some("/tmp/test.srt")).unwrap();
        assert_eq!(srt_file.path.as_deref(), Some("/tmp/test.srt"));
    }

    #[test]
    fn preserves_dot_separator() {
        let srt = "1\n00:00:01.000 --> 00:00:02.500\nTest dot\n";
        let srt_file = parse_srt(srt, None).unwrap();
        assert_eq!(srt_file.cues[0].start_ms, 1000);
        assert_eq!(srt_file.cues[0].end_ms, 2500);
    }

    #[test]
    fn raises_on_empty_content() {
        let err = parse_srt("", None).unwrap_err();
        assert!(err.to_lowercase().contains("no cues"), "got: {err}");
    }

    #[test]
    fn raises_on_garbage() {
        let err = parse_srt("this is not an SRT file\n", None).unwrap_err();
        assert!(err.to_lowercase().contains("no cues"), "got: {err}");
    }

    #[test]
    fn roundtrip() {
        let original = "1\n00:00:01,000 --> 00:00:04,500\nHello world\n\n2\n00:00:05,000 --> 00:00:08,200\nThis is a test\n\n";
        let srt_file = parse_srt(original, None).unwrap();
        let serialized = serialize_srt(&srt_file);
        assert_eq!(serialized, original);
    }

    #[test]
    fn serialize_manual_cues() {
        let srt_file = SrtFile {
            cues: vec![
                SrtCue::new(1, 1000, 3000, "First"),
                SrtCue::new(2, 3500, 5000, "Second"),
            ],
            path: None,
        };
        let result = serialize_srt(&srt_file);
        assert!(result.contains("00:00:01,000 --> 00:00:03,000"));
        assert!(result.contains("00:00:03,500 --> 00:00:05,000"));
        assert!(result.contains("First"));
        assert!(result.contains("Second"));
    }

    const VALID_SRT: &str =
        "1\n00:00:01,000 --> 00:00:04,500\nHello world\n\n2\n00:00:05,000 --> 00:00:08,200\nTest\n";

    #[test]
    fn valid_srt_returns_no_warnings() {
        assert_eq!(validate_srt(VALID_SRT), Vec::<String>::new());
    }

    #[test]
    fn overlapping_cues_detected() {
        let overlapping =
            "1\n00:00:01,000 --> 00:00:05,000\nFirst\n\n2\n00:00:04,000 --> 00:00:08,000\nSecond\n";
        let warnings = validate_srt(overlapping);
        assert!(
            warnings
                .iter()
                .any(|w| w.to_lowercase().contains("overlapping"))
        );
    }

    #[test]
    fn negative_duration_detected() {
        let bad = "1\n00:00:05,000 --> 00:00:03,000\nBackwards\n";
        let warnings = validate_srt(bad);
        assert!(warnings
            .iter()
            .any(|w| w.to_lowercase().contains("negative") || w.to_lowercase().contains("zero")));
    }

    #[test]
    fn non_sequential_indexes_detected() {
        let bad =
            "1\n00:00:01,000 --> 00:00:02,000\nFirst\n\n3\n00:00:03,000 --> 00:00:04,000\nThird\n";
        let warnings = validate_srt(bad);
        assert!(
            warnings
                .iter()
                .any(|w| w.to_lowercase().contains("non-sequential"))
        );
    }
}
