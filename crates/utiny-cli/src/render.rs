//! Pure-ASCII deterministic `rustc`-style diagnostic renderer (`short`, `human`, `json`).

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use utiny_driver::diagnostics::{
    Diagnostic, DiagnosticLocation, DiagnosticSuggestion, LineIndex, RelatedSpan,
};

mod error_format;
mod json_fn;
mod render_primary_snippet_fn;

use error_format::TAB_WIDTH;
pub use error_format::{ErrorFormat, render_by_format};
#[cfg(test)]
use error_format::{render_human, render_short};
use json_fn::render_json;
use render_primary_snippet_fn::{
    compact_value, is_macro_related, primary_inline_label, render_primary_snippet,
    render_related_block, render_suggestion_line,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use utiny_driver::diagnostics::{Applicability, SourceSpan};

    #[test]
    fn renders_pure_rustc_human_short_and_json_formats() {
        let src = "package main\nfunc main() {\n    var a int32 = 1\n    var b float32 = a\n}\n";
        let mut sources = BTreeMap::new();
        sources.insert("main.go".to_owned(), src.to_owned());

        let a_start = src.find("a int32").unwrap();
        let rhs_a = src.rfind("a\n").unwrap();
        let mut diag = *Diagnostic::user_source_with_span(
            "E-TYPE-ASSIGN",
            "type_check",
            "mismatched types",
            SourceSpan {
                file: "main.go".to_owned(),
                start: rhs_a,
                end: rhs_a + 1,
            },
            "convert explicitly: `float32(a)`",
        );
        diag.expected = Some(Box::new(json!("float32")));
        diag.actual = Some(Box::new(json!("int32")));
        diag.related.push(RelatedSpan::new(
            "main.go",
            a_start,
            a_start + 1,
            "`a` has type `int32`",
        ));
        diag.suggestion = Some(Box::new(DiagnosticSuggestion {
            message: "convert explicitly: `float32(a)`".to_owned(),
            file: "main.go".to_owned(),
            byte_start: rhs_a,
            byte_end: rhs_a + 1,
            replacement: "float32(a)".to_owned(),
            applicability: Applicability::MachineApplicable,
        }));

        let human = render_human(&[diag.clone()], &sources, 0, None);
        assert!(human.starts_with("error[E-TYPE-ASSIGN]: mismatched types\n"));
        assert!(human.contains("--> main.go:4:21"));
        assert!(human.contains("^ expected `float32`, found `int32`"));
        assert!(human.contains("- `a` has type `int32`"));
        assert!(human.contains("error: aborting due to 1 previous error"));
        assert!(human.contains("utiny --explain E-TYPE-ASSIGN"));
        assert!(!human.contains("[category="));
        assert!(!human.contains("fingerprint="));

        let short = render_short(&[diag.clone()], &sources);
        assert_eq!(
            short,
            "main.go:4:21: error[E-TYPE-ASSIGN]: mismatched types\n"
        );

        let json_out = render_json(&[diag], &sources, 0, None, false);
        let parsed: Value = serde_json::from_str(json_out.trim()).unwrap();
        assert_eq!(parsed["code"], "E-TYPE-ASSIGN");
        assert_eq!(parsed["level"], "error");
        assert_eq!(parsed["stage"], "type_check");
        assert_eq!(parsed["expected"], "float32");
        assert_eq!(parsed["actual"], "int32");
        assert!(parsed.get("request_id").is_none());
        assert!(parsed.get("action_plan").is_none());
    }
}
