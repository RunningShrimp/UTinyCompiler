//! The frontend SPI: the `LanguageFrontend` contract, the analysis facts,
//! the caches and the dependency-graph helpers every frontend shares
//! (`SPEC-SPI-001`, `ADR-014`, `ADR-015`, `ADR-019`).

use std::ops::Range;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_ir::MAX_LOCAL_SLOTS;

pub mod facts;
pub mod graph;
pub mod spi;
use utiny_core::source::CapturedFile;
use utiny_ir::FunctionIr;
use utiny_ir::v2::FunctionIrV2;

use facts::AnalysisFacts;

/// File-local lexer output. Empty ranges represent inserted Go0 semicolons.
pub type TokenSpans = Vec<(usize, usize)>;

pub trait LexCache {
    fn load(&mut self, file: &CapturedFile) -> Option<TokenSpans>;
    fn store(&mut self, file: &CapturedFile, spans: TokenSpans);
}

#[derive(Debug, Clone)]
pub struct CachedBody {
    pub ir: Option<FunctionIr>,
    pub facts: AnalysisFacts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedBodyV2 {
    pub ir: Option<FunctionIrV2>,
    pub facts: AnalysisFacts,
    #[serde(default)]
    pub warnings: Vec<Diagnostic>,
}

pub trait BodyCache {
    fn prepare(&mut self, declaration_environment: &[u8]);
    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBody>;
    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBody,
    );
}

pub trait BodyCacheV2 {
    fn prepare(&mut self, declaration_environment: &[u8]);
    fn register_synthetic_files(&mut self, _files: &[CapturedFile]) {}
    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBodyV2>;
    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBodyV2,
    );
}

/// Builds the `E-UNSUPPORTED-FEATURE` diagnostic that names `feature` at `range` of `file`.
pub fn unsupported_feature(
    file: &str,
    range: Range<usize>,
    feature: &str,
    message: &str,
    help: &str,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config("E-UNSUPPORTED-FEATURE", message, help);
    diagnostic.category = "unsupported_feature".to_owned();
    diagnostic.stage = "parse".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: range.start,
        end: range.end,
    }));
    diagnostic.constraint_id = Some(feature.to_owned());
    diagnostic
}

/// Returns `Err` with `E-LOCAL-SLOT-LIMIT` when `slot` is at or beyond `MAX_LOCAL_SLOTS`.
pub fn local_slot_limit(
    file: &str,
    range: Range<usize>,
    slot: usize,
) -> Result<(), Box<Diagnostic>> {
    if slot < MAX_LOCAL_SLOTS {
        return Ok(());
    }
    let mut diagnostic = Diagnostic::project_config(
        "E-LOCAL-SLOT-LIMIT",
        format!("function exceeds the target limit of {MAX_LOCAL_SLOTS} local slots"),
        "reduce local bindings or split the function",
    );
    diagnostic.category = "compiler_limitation".to_owned();
    diagnostic.stage = "lower".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: range.start,
        end: range.end,
    }));
    diagnostic.expected = Some(Box::new(MAX_LOCAL_SLOTS.into()));
    diagnostic.actual = Some(Box::new((slot + 1).into()));
    diagnostic.constraint_id = Some("target.local_slots".to_owned());
    Err(diagnostic)
}
