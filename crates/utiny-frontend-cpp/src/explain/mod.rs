//! 100% `--explain` rules for ISO C++20/23 (`cpp20/0.1`) diagnostics (`SPEC-CPP-001 §3`).

use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::CPP20_PROFILE;

mod cpp20_explain_rules_fn;
mod rule_fn;

pub use cpp20_explain_rules_fn::cpp20_explain_rules;
use rule_fn::rule;
