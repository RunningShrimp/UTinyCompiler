use std::collections::{BTreeMap, BTreeSet};

use crate::diagnostic::{Diagnostic, DiagnosticLimits, LineIndex, TruncationMeta, stage_order};

#[derive(Debug, Clone)]
pub struct FinalizedDiagnostics {
    pub diagnostics: Vec<Diagnostic>,
    pub total_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub suppressed_cascade_count: usize,
    pub truncation: TruncationMeta,
}

impl FinalizedDiagnostics {
    pub fn has_errors(&self) -> bool {
        self.error_count > 0 || self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

#[derive(Debug, Clone)]
pub struct DiagnosticBag {
    items: Vec<Diagnostic>,
    poisoned_symbols: BTreeMap<String, String>,
    suppressed_by_root: BTreeMap<String, usize>,
    suppressed_cascade_count: usize,
    limits: DiagnosticLimits,
}

impl Default for DiagnosticBag {
    fn default() -> Self {
        Self::new(DiagnosticLimits::default())
    }
}

impl DiagnosticBag {
    pub fn new(limits: DiagnosticLimits) -> Self {
        Self {
            items: Vec::new(),
            poisoned_symbols: BTreeMap::new(),
            suppressed_by_root: BTreeMap::new(),
            suppressed_cascade_count: 0,
            limits: DiagnosticLimits::clamped(limits.max_diagnostics, limits.max_recovery_steps),
        }
    }

    pub fn with_max_diagnostics(max_diagnostics: usize) -> Self {
        Self::new(DiagnosticLimits::clamped(
            max_diagnostics,
            DiagnosticLimits::default().max_recovery_steps,
        ))
    }

    pub fn from_single(diagnostic: Diagnostic) -> Self {
        let mut bag = Self::default();
        bag.push(diagnostic);
        bag
    }

    pub fn limits(&self) -> DiagnosticLimits {
        self.limits
    }

    pub fn push(&mut self, mut diagnostic: Diagnostic) {
        if diagnostic.fingerprint.is_none() {
            diagnostic.fingerprint = Some(diagnostic.compute_fingerprint().0);
        }
        if diagnostic.root_cause_rank.is_none() {
            diagnostic.root_cause_rank = Some(stage_order(&diagnostic.stage));
        }
        let hard_cap = self.limits.max_diagnostics.saturating_mul(8).max(64);
        if self.items.len() < hard_cap {
            self.items.push(diagnostic);
        } else if diagnostic.is_error() {
            // Warnings must never starve or drop an error (e.g. a linker error after many TU warnings).
            if let Some(pos) = self.items.iter().rposition(|d| !d.is_error()) {
                self.items.remove(pos);
                self.items.push(diagnostic);
            }
        }
    }

    pub fn push_boxed(&mut self, diagnostic: Box<Diagnostic>) {
        self.push(*diagnostic);
    }

    pub fn poison_symbol(
        &mut self,
        symbol_key: impl Into<String>,
        root_fingerprint: impl Into<String>,
    ) {
        self.poisoned_symbols
            .entry(symbol_key.into())
            .or_insert_with(|| root_fingerprint.into());
    }

    pub fn is_poisoned(&self, symbol_key: &str) -> bool {
        self.poisoned_symbols.contains_key(symbol_key)
    }

    pub fn poisoned_root(&self, symbol_key: &str) -> Option<&str> {
        self.poisoned_symbols.get(symbol_key).map(String::as_str)
    }

    pub fn record_suppressed_cascade(&mut self, root_fingerprint: Option<&str>) {
        self.suppressed_cascade_count += 1;
        if let Some(fp) = root_fingerprint {
            *self.suppressed_by_root.entry(fp.to_owned()).or_insert(0) += 1;
        }
    }

    pub fn suppressed_cascade_count(&self) -> usize {
        self.suppressed_cascade_count
    }

    pub fn error_count(&self) -> usize {
        self.items.iter().filter(|d| d.is_error()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(Diagnostic::is_error)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn items(&self) -> &[Diagnostic] {
        &self.items
    }

    /// Drop diagnostics pushed after `len` (used by speculative fallbacks
    /// that retry a failed resolution and succeed on the second attempt).
    pub fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }

    pub fn merge(&mut self, other: DiagnosticBag) {
        self.suppressed_cascade_count += other.suppressed_cascade_count;
        for (sym, root) in other.poisoned_symbols {
            self.poisoned_symbols.entry(sym).or_insert(root);
        }
        for (fp, cnt) in other.suppressed_by_root {
            *self.suppressed_by_root.entry(fp).or_insert(0) += cnt;
        }
        for item in other.items {
            self.push(item);
        }
    }

    pub fn into_raw(self) -> Vec<Diagnostic> {
        self.items
    }

    pub fn map_diagnostics(&mut self, mut f: impl FnMut(&mut Diagnostic)) {
        for diag in &mut self.items {
            f(diag);
        }
    }

    pub fn finalize(self, files: &BTreeMap<String, String>) -> FinalizedDiagnostics {
        self.finalize_with_options(files, false)
    }

    pub fn finalize_with_options(
        self,
        files: &BTreeMap<String, String>,
        deny_warnings: bool,
    ) -> FinalizedDiagnostics {
        let mut line_indices: BTreeMap<&str, (&str, LineIndex)> = BTreeMap::new();
        for (path, src) in files {
            line_indices.insert(path.as_str(), (src.as_str(), LineIndex::from_str(src)));
        }

        let mut enriched = self.items;
        for diag in &mut enriched {
            if deny_warnings && diag.is_warning() {
                diag.promote_warning_to_error();
            }
            if let Some(span) = &diag.primary {
                if let Some((src, idx)) = line_indices.get(span.file.as_str()) {
                    diag.location = Some(idx.location(src, span.start, span.end));
                }
            }
            for rel in diag.related.iter_mut() {
                if let Some((src, idx)) = line_indices.get(rel.file.as_str()) {
                    rel.location = Some(idx.location(src, rel.start, rel.end));
                }
            }
            let fp = diag
                .fingerprint
                .clone()
                .unwrap_or_else(|| diag.compute_fingerprint().0);
            diag.fingerprint = Some(fp.clone());
            if diag.root_cause_rank.is_none() {
                diag.root_cause_rank = Some(stage_order(&diag.stage));
            }
            if let Some(&sup) = self.suppressed_by_root.get(&fp) {
                let existing = diag.suppressed_cascade_count.unwrap_or(0);
                diag.suppressed_cascade_count = Some(existing + sup);
            }
            if diag.explain_id.is_none() {
                diag.explain_id = Some(diag.code.clone());
            }
        }

        enriched.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));

        let mut seen = BTreeSet::new();
        let mut deduped = Vec::with_capacity(enriched.len());
        for diag in enriched {
            let key = (
                diag.code.clone(),
                diag.primary
                    .as_deref()
                    .map(|s| (s.file.clone(), s.start, s.end)),
                diag.fingerprint.clone(),
                diag.message.clone(),
            );
            if seen.insert(key) {
                deduped.push(diag);
            }
        }

        let total_count = deduped.len();
        let error_count = deduped.iter().filter(|d| d.is_error()).count();
        let warning_count = deduped.iter().filter(|d| d.is_warning()).count();
        let max_diag = self.limits.max_diagnostics;
        let truncated = total_count > max_diag;
        if truncated {
            deduped.truncate(max_diag);
        }
        let returned_count = deduped.len();

        FinalizedDiagnostics {
            diagnostics: deduped,
            total_count,
            error_count,
            warning_count,
            suppressed_cascade_count: self.suppressed_cascade_count,
            truncation: TruncationMeta {
                truncated,
                returned_count,
                total_count,
                max_diagnostics: max_diag,
                truncated_reason: truncated.then(|| "max_diagnostics".to_owned()),
            },
        }
    }
}

fn severity_order(sev: &str) -> u8 {
    match sev {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    }
}

fn sort_key(d: &Diagnostic) -> (u8, u32, u32, &str, usize, usize, &str, &str) {
    let sev = severity_order(&d.severity);
    let st = stage_order(&d.stage);
    let rank = d.root_cause_rank.unwrap_or(st);
    let (file, start, end) = d
        .primary
        .as_deref()
        .map(|s| (s.file.as_str(), s.start, s.end))
        .unwrap_or(("", 0, 0));
    let fp = d.fingerprint.as_deref().unwrap_or("");
    (sev, st, rank, file, start, end, d.code.as_str(), fp)
}
