//! Consolidated diagnostic model, pure JSON payload, and suggestion helpers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::hash::sha256_write_field;
pub use crate::source::{LineIndex, Snapshot, SourceSpan};

/// Normalized diagnostic severity levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

/// Compiler pipeline stage identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    ProjectInput,
    Preprocess,
    Import,
    Parse,
    Bind,
    TypeCheck,
    StaticCheck,
    Link,
    IrVerify,
    Lower,
    Runtime,
    Execute,
    Other(String),
}

pub const DEFAULT_MAX_DIAGNOSTICS: usize = 64;

pub const MAX_DIAGNOSTICS_CAP: usize = 1024;

pub const DEFAULT_MAX_RECOVERY_STEPS: usize = 256;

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
        sha256_write_field(&mut hasher, "utiny.diag.fp.v1");
        sha256_write_field(&mut hasher, code);
        sha256_write_field(&mut hasher, logical_file.unwrap_or(""));
        sha256_write_field(&mut hasher, anchor.unwrap_or(""));
        sha256_write_field(&mut hasher, constraint_id.unwrap_or(""));
        let exp_s = expected
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .unwrap_or_default();
        let act_s = actual
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .unwrap_or_default();
        sha256_write_field(&mut hasher, &exp_s);
        sha256_write_field(&mut hasher, &act_s);
        sha256_write_field(&mut hasher, normalized_message);
        Self(format!("sha256:{:x}", hasher.finalize()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

impl Diagnostic {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    pub fn is_warning(&self) -> bool {
        self.severity == "warning"
    }

    /// Serializes this diagnostic into canonical JSON bytes for deterministic cache keys.
    pub fn to_canonical_json_bytes(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(self).ok()
    }

    pub fn promote_warning_to_error(&mut self) {
        if self.severity == "warning" {
            self.severity = "error".to_owned();
            let msg = "promoted from warning to error due to `--deny-warnings`".to_owned();
            if !self.note.iter().any(|n| n == &msg) {
                self.note.push(msg);
            }
        }
    }

    pub fn runtime_fault(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
        primary: Option<&SourceSpan>,
    ) -> Box<Self> {
        let mut diagnostic = Self::new(code, "runtime_fault", "runtime", message, help);
        diagnostic.primary = primary.map(|span| Box::new(span.clone()));
        Box::new(diagnostic)
    }

    pub fn user_source_with_span(
        code: &str,
        stage: &str,
        message: impl Into<String>,
        primary: SourceSpan,
        help: impl Into<String>,
    ) -> Box<Self> {
        let mut diagnostic = Self::new(code, "user_source", stage, message, help);
        diagnostic.primary = Some(Box::new(primary));
        Box::new(diagnostic)
    }

    pub fn warning_with_span(
        code: &str,
        stage: &str,
        message: impl Into<String>,
        primary: SourceSpan,
        help: impl Into<String>,
    ) -> Box<Self> {
        let mut diagnostic = Self::new(code, "user_source", stage, message, help);
        diagnostic.severity = "warning".to_owned();
        diagnostic.primary = Some(Box::new(primary));
        Box::new(diagnostic)
    }

    pub fn project_config(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self::new(
            code,
            "project_config",
            "project_input",
            message,
            help,
        ))
    }

    /// Diagnostic for an IR-structure violation found by a mid compilation
    /// stage: category `ir_invalid`, `stage` names the midend pass (e.g.
    /// `lower` for the HIR→LIR lowering and its SSA verification).
    pub fn ir_invalid(
        code: &str,
        stage: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self::new(code, "ir_invalid", stage, message, help))
    }

    pub fn target_limitation(
        code: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self::new(
            code,
            "target_limitation",
            "project_input",
            message,
            help,
        ))
    }

    pub fn compute_fingerprint(&self) -> DiagnosticFingerprint {
        let logical_file = self.primary.as_deref().map(|s| s.file.as_str());
        DiagnosticFingerprint::compute(
            &self.code,
            logical_file,
            self.anchor.as_deref(),
            self.constraint_id.as_deref(),
            self.expected.as_deref(),
            self.actual.as_deref(),
            &self.message,
        )
    }

    pub fn ensure_metadata(&mut self, files: &BTreeMap<String, String>) {
        if let Some(span) = &self.primary {
            if let Some(src) = files.get(&span.file) {
                let idx = LineIndex::from_str(src);
                self.location = Some(idx.location(src, span.start, span.end));
            }
        }
        for rel in self.related.iter_mut() {
            if rel.location.is_none() {
                if let Some(src) = files.get(&rel.file) {
                    let idx = LineIndex::from_str(src);
                    rel.location = Some(idx.location(src, rel.start, rel.end));
                }
            }
        }
        if self.fingerprint.is_none() {
            self.fingerprint = Some(self.compute_fingerprint().0);
        }
        if self.root_cause_rank.is_none() {
            self.root_cause_rank = Some(stage_order(&self.stage));
        }
        if self.explain_id.is_none() {
            self.explain_id = Some(self.code.clone());
        }
    }

    /// Converts this diagnostic into the pure `rustc`-style JSON object specified by
    /// `docs/design/api-contracts/diagnostic-json.schema.json`.
    pub fn to_pure_json(
        &self,
        sources: &BTreeMap<String, String>,
        rendered: String,
    ) -> PureDiagnosticJson {
        let mut spans = Vec::new();
        let mut macro_expansion: Option<PureJsonExpansion> = None;

        for rel in self.related.iter() {
            if rel.kind.as_deref() == Some("macro_expansion")
                || rel.label.contains("macro")
                || rel.label.contains("expanded from")
            {
                let loc = rel.location.clone().or_else(|| {
                    sources
                        .get(&rel.file)
                        .map(|s| LineIndex::from_str(s).location(s, rel.start, rel.end))
                });
                let macro_name = rel
                    .label
                    .split_whitespace()
                    .last()
                    .unwrap_or("macro")
                    .trim_matches(&['`', '\'', '"'][..])
                    .to_owned();
                if macro_expansion.is_none() {
                    macro_expansion = Some(PureJsonExpansion {
                        macro_name,
                        def_file: rel.file.clone(),
                        def_line: loc.as_ref().map_or(1, |l| l.line),
                        def_column: loc.as_ref().map_or(1, |l| l.column),
                    });
                }
            }
        }

        if let Some(primary) = &self.primary {
            let (loc, text) = resolve_span_loc_and_text(
                &primary.file,
                primary.start,
                primary.end,
                self.location.as_ref(),
                sources,
            );
            let label = match (&self.expected, &self.actual) {
                (Some(e), Some(a)) => Some(format!(
                    "expected `{}`, found `{}`",
                    compact_value_str(e),
                    compact_value_str(a)
                )),
                _ => None,
            };
            spans.push(PureJsonSpan {
                file: primary.file.clone(),
                line_start: loc.line,
                column_start: loc.column,
                line_end: loc.end_line,
                column_end: loc.end_column,
                byte_start: primary.start,
                byte_end: primary.end,
                is_primary: true,
                label,
                text,
                expansion: macro_expansion,
            });
        }

        for rel in self.related.iter() {
            let (loc, text) = resolve_span_loc_and_text(
                &rel.file,
                rel.start,
                rel.end,
                rel.location.as_ref(),
                sources,
            );
            spans.push(PureJsonSpan {
                file: rel.file.clone(),
                line_start: loc.line,
                column_start: loc.column,
                line_end: loc.end_line,
                column_end: loc.end_column,
                byte_start: rel.start,
                byte_end: rel.end,
                is_primary: false,
                label: Some(rel.label.clone()),
                text,
                expansion: None,
            });
        }

        let mut notes: Vec<String> = self
            .note
            .iter()
            .filter(|n| !n.is_empty())
            .cloned()
            .collect();
        if let Some(sup) = self.suppressed_cascade_count.filter(|&n| n > 0) {
            notes.push(format!(
                "suppressed {sup} cascade error(s) derived from this root cause"
            ));
        }

        PureDiagnosticJson {
            code: self.code.clone(),
            level: self.severity.clone(),
            stage: self.stage.clone(),
            message: self.message.clone(),
            spans,
            expected: self.expected.as_deref().map(compact_value_str),
            actual: self.actual.as_deref().map(compact_value_str),
            help: self
                .help
                .iter()
                .filter(|h| !h.is_empty())
                .cloned()
                .collect(),
            note: notes,
            suggestion: self.suggestion.as_deref().cloned(),
            rendered,
        }
    }

    fn new(
        code: &str,
        category: &str,
        stage: &str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        let help_str = help.into();
        let help_vec = if help_str.is_empty() {
            Vec::new()
        } else {
            vec![help_str]
        };
        Self {
            code: code.to_owned(),
            category: category.to_owned(),
            severity: "error".to_owned(),
            stage: stage.to_owned(),
            message: message.into(),
            primary: None,
            location: None,
            fingerprint: None,
            anchor: None,
            root_cause_rank: None,
            suppressed_cascade_count: None,
            related: Box::new(Vec::new()),
            expected: None,
            actual: None,
            constraint_id: None,
            help: Box::new(help_vec),
            note: Box::new(Vec::new()),
            suggestion: None,
            explain_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PureJsonExpansion {
    pub macro_name: String,
    pub def_file: String,
    pub def_line: usize,
    pub def_column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PureJsonSpan {
    pub file: String,
    pub line_start: usize,
    pub column_start: usize,
    pub line_end: usize,
    pub column_end: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub is_primary: bool,
    pub label: Option<String>,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expansion: Option<PureJsonExpansion>,
}

/// Pure `rustc`-style NDJSON diagnostic payload (`diagnostic-json.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PureDiagnosticJson {
    pub code: String,
    pub level: String,
    pub stage: String,
    pub message: String,
    pub spans: Vec<PureJsonSpan>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub help: Vec<String>,
    pub note: Vec<String>,
    pub suggestion: Option<DiagnosticSuggestion>,
    pub rendered: String,
}

fn resolve_span_loc_and_text(
    file: &str,
    start: usize,
    end: usize,
    existing_loc: Option<&DiagnosticLocation>,
    sources: &BTreeMap<String, String>,
) -> (DiagnosticLocation, Option<String>) {
    if let Some(src) = sources.get(file) {
        let idx = LineIndex::from_str(src);
        let loc = existing_loc
            .cloned()
            .unwrap_or_else(|| idx.location(src, start, end));
        let text = idx.line_text(src, loc.line).map(str::to_owned);
        (loc, text)
    } else {
        let loc = existing_loc.cloned().unwrap_or(DiagnosticLocation {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
        });
        (loc, None)
    }
}

fn compact_value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub struct SuggestionBuilder;

impl SuggestionBuilder {
    pub fn single_edit(
        snapshot: &Snapshot,
        file: &str,
        start: usize,
        end: usize,
        replacement: impl Into<String>,
        applicability: Applicability,
        message: impl Into<String>,
    ) -> Option<DiagnosticSuggestion> {
        if start > end {
            return None;
        }
        let captured = snapshot.files.iter().find(|f| f.logical_path == file)?;
        captured.bytes.get(start..end)?;
        if let Ok(text) = std::str::from_utf8(&captured.bytes) {
            if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                return None;
            }
        }
        Some(DiagnosticSuggestion {
            message: message.into(),
            file: file.to_owned(),
            byte_start: start,
            byte_end: end,
            replacement: replacement.into(),
            applicability,
        })
    }
}

/// Computes deterministic Levenshtein edit distance between two identifier strings.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.is_empty() {
        return bc.len();
    }
    if bc.is_empty() {
        return ac.len();
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}

/// Finds the closest deterministic identifier suggestion within edit distance <= 2
/// (and at most half the target length for short names).
pub fn find_similar_name<'a>(
    target: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    if target.len() < 2 {
        return None;
    }
    let max_dist = (target.len() / 2).clamp(1, 2);
    let mut best: Option<(usize, &'a str)> = None;
    for cand in candidates {
        if cand == target || cand.is_empty() || cand.starts_with("__ut") {
            continue;
        }
        if cand.len().abs_diff(target.len()) > max_dist {
            continue;
        }
        let d = levenshtein_distance(target, cand);
        if d <= max_dist {
            match best {
                None => best = Some((d, cand)),
                Some((bd, bc)) if d < bd || (d == bd && cand < bc) => best = Some((d, cand)),
                _ => {}
            }
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
    use std::collections::BTreeMap;

    // TEST-V2-W11-11D-COV-BASE-DIAG-01
    #[test]
    fn test_v2_w11_11d_cov_diagnostic_ensure_metadata_and_suggestions() {
        let mut d = Diagnostic::new("E-TEST", "user_source", "parse", "bad token", "fix it");
        d.primary = Some(Box::new(SourceSpan {
            file: "a.c".to_owned(),
            start: 4,
            end: 7,
        }));
        d.related.push(RelatedSpan {
            file: "a.c".to_owned(),
            start: 0,
            end: 3,
            label: "prior".to_owned(),
            location: None,
            kind: None,
        });
        d.fingerprint = None;
        d.root_cause_rank = None;
        d.explain_id = None;
        let mut files = BTreeMap::new();
        files.insert("a.c".to_owned(), "int foo = 1;\n".to_owned());
        d.ensure_metadata(&files);
        assert!(d.location.is_some());
        assert!(d.related[0].location.is_some());
        assert!(d.fingerprint.is_some());
        assert!(d.root_cause_rank.is_some());
        assert_eq!(d.explain_id.as_deref(), Some("E-TEST"));

        assert_eq!(find_similar_name("x", ["y", "xy"]), None);
        assert_eq!(
            find_similar_name("prntf", ["__ut_priv", "prntf", "printf", "scanf"]),
            Some("printf")
        );
    }
}
