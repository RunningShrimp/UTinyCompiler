use super::*;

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

pub(super) fn resolve_span_loc_and_text(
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

pub(super) fn compact_value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
