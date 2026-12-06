use crate::source::Snapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

mod default_max_diagnostics;
mod diagnostic_2;
mod pure_json_expansion;
mod suggestion;

pub use default_max_diagnostics::{
    Applicability, DEFAULT_MAX_DIAGNOSTICS, DEFAULT_MAX_RECOVERY_STEPS, Diagnostic,
    DiagnosticFingerprint, DiagnosticLimits, DiagnosticLocation, DiagnosticResult,
    DiagnosticSuggestion, LineIndex, MAX_DIAGNOSTICS_CAP, RelatedSpan, SourceSpan, TruncationMeta,
    stage_order,
};
pub use pure_json_expansion::{PureDiagnosticJson, PureJsonExpansion, PureJsonSpan};
use pure_json_expansion::{compact_value_str, resolve_span_loc_and_text};
pub use suggestion::{SuggestionBuilder, find_similar_name, levenshtein_distance};
