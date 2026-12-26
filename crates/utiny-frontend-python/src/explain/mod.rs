//! 100% `--explain` rule registry for Python 3.12+ (`py3/0.1`) diagnostics (`SPEC-PY-001 §3`).

use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};

mod py3_explain_lex_rules_fn;
mod py3_explain_rules_fn;

use py3_explain_lex_rules_fn::py3_explain_lex_rules;
pub use py3_explain_rules_fn::py3_explain_rules;
