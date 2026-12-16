//! Shared alignment data models (port of backend/models/alignment.py).

/// A single word with its aligned timestamp and confidence.
#[derive(Debug, Clone, PartialEq)]
pub struct AlignedWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub confidence: f64,
}

impl AlignedWord {
    pub fn new(text: impl Into<String>, start: f64, end: f64, confidence: f64) -> Self {
        Self {
            text: text.into(),
            start,
            end,
            confidence,
        }
    }

    pub fn duration(&self) -> f64 {
        self.end - self.start
    }
}
