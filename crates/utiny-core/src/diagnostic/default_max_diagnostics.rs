use super::*;

pub const DEFAULT_MAX_DIAGNOSTICS: usize = 64;

pub const MAX_DIAGNOSTICS_CAP: usize = 1024;

pub const DEFAULT_MAX_RECOVERY_STEPS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DiagnosticLocation {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<DiagnosticLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl RelatedSpan {
    pub fn new(
        file: impl Into<String>,
        start: usize,
        end: usize,
        label: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            start,
            end,
            label: label.into(),
            location: None,
            kind: None,
        }
    }

    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeApplicable,
    ManualOnly,
}

/// Concise single-span source replacement suggestion (pure compiler contract; no Agent envelope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticSuggestion {
    pub message: String,
    pub file: String,
    pub byte_start: usize,
    pub byte_end: usize,
    pub replacement: String,
    pub applicability: Applicability,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DiagnosticFingerprint(pub String);

impl DiagnosticFingerprint {
    pub fn compute(
        code: &str,
        logical_file: Option<&str>,
        anchor: Option<&str>,
        constraint_id: Option<&str>,
        expected: Option<&Value>,
        actual: Option<&Value>,
        normalized_message: &str,
    ) -> Self {
        let mut hasher = Sha256::new();
        hash_field(&mut hasher, "utiny.diag.fp.v1");
        hash_field(&mut hasher, code);
        hash_field(&mut hasher, logical_file.unwrap_or(""));
        hash_field(&mut hasher, anchor.unwrap_or(""));
        hash_field(&mut hasher, constraint_id.unwrap_or(""));
        let exp_s = expected
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .unwrap_or_default();
        let act_s = actual
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .unwrap_or_default();
        hash_field(&mut hasher, &exp_s);
        hash_field(&mut hasher, &act_s);
        hash_field(&mut hasher, normalized_message);
        Self(format!("sha256:{:x}", hasher.finalize()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub(super) fn hash_field(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<usize>,
    source_len: usize,
}

impl LineIndex {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, b) in source.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self {
            line_starts,
            source_len: source.len(),
        }
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line_col(&self, source: &str, byte_offset: usize) -> (usize, usize) {
        let clamped = clamp_to_char_boundary(source, byte_offset.min(self.source_len));
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let col = source
            .get(line_start..clamped)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        (line_idx + 1, col + 1)
    }

    pub fn location(&self, source: &str, start: usize, end: usize) -> DiagnosticLocation {
        let end_norm = end.max(start);
        let (line, column) = self.line_col(source, start);
        let (end_line, end_column) = self.line_col(source, end_norm);
        DiagnosticLocation {
            line,
            column,
            end_line,
            end_column,
        }
    }

    pub fn line_text<'a>(&self, source: &'a str, line_1based: usize) -> Option<&'a str> {
        if line_1based == 0 || line_1based > self.line_starts.len() {
            return None;
        }
        let start = self.line_starts[line_1based - 1];
        let end = if line_1based < self.line_starts.len() {
            self.line_starts[line_1based]
        } else {
            source.len()
        };
        let slice = source.get(start..end)?;
        Some(slice.trim_end_matches(&['\r', '\n'][..]))
    }
}

pub(super) fn clamp_to_char_boundary(source: &str, mut offset: usize) -> usize {
    if offset > source.len() {
        offset = source.len();
    }
    while offset > 0 && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticLimits {
    pub max_diagnostics: usize,
    pub max_recovery_steps: usize,
}

impl Default for DiagnosticLimits {
    fn default() -> Self {
        Self {
            max_diagnostics: DEFAULT_MAX_DIAGNOSTICS,
            max_recovery_steps: DEFAULT_MAX_RECOVERY_STEPS,
        }
    }
}

impl DiagnosticLimits {
    pub fn clamped(max_diagnostics: usize, max_recovery_steps: usize) -> Self {
        Self {
            max_diagnostics: max_diagnostics.clamp(1, MAX_DIAGNOSTICS_CAP),
            max_recovery_steps: max_recovery_steps.max(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruncationMeta {
    pub truncated: bool,
    pub returned_count: usize,
    pub total_count: usize,
    pub max_diagnostics: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub category: String,
    pub severity: String,
    pub stage: String,
    pub message: String,
    pub primary: Option<Box<SourceSpan>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<DiagnosticLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_cause_rank: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressed_cascade_count: Option<usize>,
    pub related: Box<Vec<RelatedSpan>>,
    pub expected: Option<Box<Value>>,
    pub actual: Option<Box<Value>>,
    pub constraint_id: Option<String>,
    pub help: Box<Vec<String>>,
    pub note: Box<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Box<DiagnosticSuggestion>>,
    pub explain_id: Option<String>,
}

pub type DiagnosticResult<T> = Result<T, Box<Diagnostic>>;

pub fn stage_order(stage: &str) -> u32 {
    match stage {
        "project_input" => 0,
        "preprocess" => 10,
        "import" => 15,
        "parse" => 20,
        "bind" => 30,
        "type_check" => 40,
        "static_check" => 45,
        "link" => 50,
        "ir_verify" => 60,
        "lower" => 70,
        "runtime" => 80,
        _ => 90,
    }
}
