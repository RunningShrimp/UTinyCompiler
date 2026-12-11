use super::*;

impl Diagnostic {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    pub fn is_warning(&self) -> bool {
        self.severity == "warning"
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
    /// `docs/detailed-design/api-contracts/diagnostic-json.schema.json`.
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
