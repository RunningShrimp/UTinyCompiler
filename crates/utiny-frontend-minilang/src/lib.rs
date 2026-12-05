//! Reference third language `minilang/0.1` implementing `LanguageFrontend` SPI
//! with zero modifications to `utiny-core`, `utiny-ir`, `utiny-driver`, or `utiny-cli`
//! (`SPEC-SPI-001`, `ADR-014`).

mod ast;
mod check_lower;
mod lexer;
mod parser;

use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticSuggestion, SourceSpan, SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2};
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendUnitOutput,
    LanguageFrontend, UnitCacheInput, UnitCompileContext, UnitGranularity,
};

mod is_minilang_numeric_fn;
mod mini_lang_frontend;
mod minilang_profile;

use is_minilang_numeric_fn::is_minilang_numeric;
pub use minilang_profile::{MINILANG_PROFILE, MiniLangFrontend};
