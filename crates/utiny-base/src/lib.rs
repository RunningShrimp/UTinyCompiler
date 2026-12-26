//! Pure zero-IO foundation crate for UTinyCompiler (`utiny-base`).
//!
//! Contains only deterministic domain primitives: hashing, string interning,
//! source spans & line indices, diagnostics, explain registry, arbitrary-precision
//! numerics, and pure workspace/manifest data models.

pub mod diagnostic;
pub mod diagnostic_bag;
pub mod diagnostic_explain;
pub mod hash;
pub mod intern;
pub mod numerics;
pub mod source;
pub mod workspace_model;

pub use diagnostic::{
    Applicability, DEFAULT_MAX_DIAGNOSTICS, DEFAULT_MAX_RECOVERY_STEPS, Diagnostic,
    DiagnosticFingerprint, DiagnosticLimits, DiagnosticLocation, DiagnosticResult,
    DiagnosticSuggestion, MAX_DIAGNOSTICS_CAP, PureDiagnosticJson, PureJsonExpansion, PureJsonSpan,
    RelatedSpan, Severity, Stage, SuggestionBuilder, TruncationMeta, find_similar_name,
    levenshtein_distance, stage_order,
};
pub use diagnostic_bag::{DiagnosticBag, FinalizedDiagnostics};
pub use diagnostic_explain::{ExplainExample, ExplainRegistry, ExplainRule};
pub use intern::{InternedStr, StringInterner};
pub use serde_json;
pub use source::{CapturedFile, LineIndex, Snapshot, SourceId, SourceSpan, Span, digest_bytes};
pub use workspace_model::{
    DiscoveryMode, EntrySignaturePolicy, IrVersion, Manifest, ModuleImportSpec, ModuleSnapshot,
    ModuleSpec, ProfileDescriptor, TARGET_NATIVE, WorkspaceConfig, WorkspaceSnapshot,
    validate_logical_path, validate_target,
};
