//! WebVTT export.

use super::srt::{SrtFile, ms_to_timestamp};

fn vtt_timestamp(ms: i64) -> String {
    let mut s = ms_to_timestamp(ms);
    if let Some(i) = s.rfind(',') {
        s.replace_range(i..=i, ".");
    }
    s
}

/// Serialize an SRT file as WebVTT (`WEBVTT` header, dot millis, numbered cues).
pub fn serialize_vtt(file: &SrtFile) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in &file.cues {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            cue.index,
            vtt_timestamp(cue.start_ms),
            vtt_timestamp(cue.end_ms),
            cue.text.replace("\r\n", "\n")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::srt::SrtCue;

    #[test]
    fn serializes_webvtt_with_dot_millis() {
        let file = SrtFile {
            cues: vec![
                SrtCue::new(1, 1000, 4500, "Hola mundo"),
                SrtCue::new(2, 5000, 8200, "Dos\nlíneas"),
            ],
            path: None,
        };
        let vtt = serialize_vtt(&file);
        assert_eq!(
            vtt,
            "WEBVTT\n\n1\n00:00:01.000 --> 00:00:04.500\nHola mundo\n\n2\n00:00:05.000 --> 00:00:08.200\nDos\nlíneas\n\n"
        );
    }

    #[test]
    fn empty_file_still_has_header() {
        let vtt = serialize_vtt(&SrtFile::default());
        assert_eq!(vtt, "WEBVTT\n\n");
    }
}
