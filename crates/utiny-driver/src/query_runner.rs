//! TEST-SEMANTIC-INDEX (OPT-09 · Wave 3 · T22): the `utiny query` entry
//! point. Runs the exact check pipeline (so cold and warm cache runs observe
//! identical programs) and answers one read-only semantic query with a
//! deterministic JSON-serializable envelope.

use serde::Serialize;

use crate::semantic_index::{CallEdge, SymbolEntry};
use utiny_core::project::ProjectInput;

use crate::cache::CacheAccess;
use crate::compile::compile_any_with_session;
use crate::outcomes::CheckOutcome;
use crate::semantic_index::build_index;
use crate::session::Session;

/// One item of a query answer; shape depends on the query kind.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum QueryItem {
    Symbol(SymbolEntry),
    Edge(CallEdge),
    Caller(String),
}

/// Deterministic JSON answer for one `utiny query` invocation. The key set is
/// the whole user-facing envelope: no command, session or orchestration field.
#[derive(Debug, Serialize)]
pub struct SemanticQueryOutput {
    pub query: &'static str,
    pub profile: String,
    pub target: String,
    pub total: usize,
    /// Present only when `--limit` truncated `items` below `total`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_total: Option<usize>,
    /// Present only for `refs` and `impact` queries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub items: Vec<QueryItem>,
}

/// The four read-only query kinds exposed by `utiny query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticQueryKind {
    Symbols,
    Refs,
    Calls,
    Impact,
}

impl SemanticQueryKind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "symbols" => Some(Self::Symbols),
            "refs" => Some(Self::Refs),
            "calls" => Some(Self::Calls),
            "impact" => Some(Self::Impact),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Symbols => "symbols",
            Self::Refs => "refs",
            Self::Calls => "calls",
            Self::Impact => "impact",
        }
    }
}

/// Runs the exact check pipeline (cold or warm cache) and answers one
/// read-only semantic query over the resulting program. Compilation failures
/// surface as the same `CheckOutcome` the `check` command renders.
pub fn run_semantic_query(
    session: &Session,
    input: &ProjectInput,
    kind: SemanticQueryKind,
    name: Option<&str>,
    limit: usize,
) -> Result<SemanticQueryOutput, Box<CheckOutcome>> {
    let mut cache = CacheAccess::with_jobs(
        &session.cache,
        input,
        session.cache_mode,
        session.jobs,
        Some(&session.queries),
    );
    let (program, _warnings, _sources) = compile_any_with_session(session, input, &mut cache)
        .map_err(|failure| {
            let error_count = failure
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == "error")
                .count();
            let warning_count = failure
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == "warning")
                .count();
            CheckOutcome {
                ok: false,
                snapshot_id: failure.snapshot_id.clone(),
                diagnostics: failure.diagnostics.clone(),
                sources: failure.sources.clone(),
                error_count,
                warning_count,
                suppressed_cascade_count: failure.suppressed_cascade_count,
                truncation: failure.truncation.clone(),
                reuse: crate::cache::Reuse::default(),
            }
        })?;
    let index = build_index(&program);
    let (query, total, items, answer_name) = match kind {
        SemanticQueryKind::Symbols => {
            let items: Vec<QueryItem> = index
                .symbols
                .iter()
                .take(limit)
                .map(|symbol| QueryItem::Symbol(symbol.clone()))
                .collect();
            ("symbols", index.symbols.len(), items, None)
        }
        SemanticQueryKind::Calls => {
            let items: Vec<QueryItem> = index
                .calls
                .iter()
                .take(limit)
                .map(|edge| QueryItem::Edge(edge.clone()))
                .collect();
            ("calls", index.calls.len(), items, None)
        }
        SemanticQueryKind::Refs => {
            let target = name.expect("refs queries carry a target name");
            let edges = index.refs.get(target).cloned().unwrap_or_default();
            let items: Vec<QueryItem> = edges
                .iter()
                .take(limit)
                .map(|edge| QueryItem::Edge(edge.clone()))
                .collect();
            ("refs", edges.len(), items, Some(target.to_owned()))
        }
        SemanticQueryKind::Impact => {
            let target = name.expect("impact queries carry a target name");
            let impacted = index.impact(target);
            let items: Vec<QueryItem> = impacted
                .iter()
                .take(limit)
                .map(|symbol| QueryItem::Caller(symbol.clone()))
                .collect();
            ("impact", impacted.len(), items, Some(target.to_owned()))
        }
    };
    let truncated_total = if total > limit { Some(total) } else { None };
    Ok(SemanticQueryOutput {
        query,
        profile: input.manifest.language_profile.clone(),
        target: input.manifest.target.clone(),
        total,
        truncated_total,
        name: answer_name,
        items,
    })
}
