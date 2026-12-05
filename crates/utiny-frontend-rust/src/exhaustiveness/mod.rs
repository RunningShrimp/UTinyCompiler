//! Maranget-style Static Exhaustiveness Matrix & Unreachable Pattern Checker (`SPEC-RUST-001` AC-RUST-03).

use super::ast::{LitExpr, MatchArm, Pattern, PatternKind};
use super::types::{CheckedCrate, EnumId, IntKind, StructId, Ty, make_subst};
use std::collections::BTreeSet;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod ctor;
mod is_useful_fn;
mod lower_lit_pat_fn;
mod lower_pattern_fn;
mod range_fully_covered_fn;

pub use ctor::check_match_exhaustiveness;
use ctor::{Ctor, MatrixRow, Pat, peel_refs};
use is_useful_fn::{find_missing_witnesses, is_useful};
use lower_lit_pat_fn::{
    all_ctors_for_type, cartesian_append, default_matrix, lower_lit_pat, lower_range_pat,
    specialize_matrix,
};
use lower_pattern_fn::lower_pattern;
use range_fully_covered_fn::range_fully_covered;
