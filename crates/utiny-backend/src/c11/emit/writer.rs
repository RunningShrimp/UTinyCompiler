//! Indented C text writer for the `c11-emit` backend.
//!
//! The emitted translation unit is a user-facing artifact (`--emit c11`), so
//! every operation lands on its own line at a stable indentation. The writer
//! is the only place that touches the output buffer, which keeps emission
//! order (and therefore byte-identical determinism) explicit at each call.

/// Indentation step of the generated C text.
const INDENT_UNIT: &str = "    ";

pub struct Writer {
    out: String,
    depth: usize,
}

impl Writer {
    pub fn new() -> Self {
        Self {
            out: String::new(),
            depth: 0,
        }
    }

    /// Appends one indented line followed by a newline.
    pub fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str(INDENT_UNIT);
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// Appends an unindented line (file-level declarations, blank separators).
    pub fn raw(&mut self, text: &str) {
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// Emits a line that opens a block and descends one indent level.
    pub fn open(&mut self, text: &str) {
        self.line(text);
        self.depth += 1;
    }

    /// Ascends one indent level and emits the closing line.
    pub fn close(&mut self, text: &str) {
        self.depth -= 1;
        self.line(text);
    }

    /// Emits a line that closes one block and opens another (`} else {`)
    /// without changing the body depth.
    pub fn mid(&mut self, text: &str) {
        self.depth -= 1;
        self.line(text);
        self.depth += 1;
    }

    /// Hands back the accumulated text.
    pub fn finish(self) -> String {
        self.out
    }
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}
