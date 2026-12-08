use crate::stamp::InputStamp;

/// Collects the input stamps one query read, in first-read order.
/// Identical (input_id, fingerprint) reads are deduplicated.
#[derive(Default)]
pub struct Tracker {
    reads: Vec<InputStamp>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(&mut self, input_id: &str, fingerprint: u64) {
        let duplicate = self
            .reads
            .iter()
            .any(|stamp| stamp.input_id == input_id && stamp.fingerprint == fingerprint);
        if !duplicate {
            self.reads.push(InputStamp::new(input_id, fingerprint));
        }
    }

    pub fn stamps(&self) -> &[InputStamp] {
        &self.reads
    }
}
