//! Go bridge diagnostic catalog, `go/parser` + `go/types` JSON converter,
//! `go build -json` / `go vet -json` parser, and numeric conversion suggestions.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use utiny_base::diagnostic::{
    Applicability, Diagnostic, DiagnosticLimits, DiagnosticSuggestion, RelatedSpan, SourceSpan,
    SuggestionBuilder, levenshtein_distance,
};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::source::Snapshot;
use utiny_frontend_spi::profiles::LANG_GO;

#[allow(clippy::too_many_arguments)]
fn make_rule(
    code: &str,
    category: &str,
    stage: &str,
    summary: &str,
    rule: &str,
    bad: &str,
    good: &str,
    note: &str,
) -> ExplainRule {
    ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: category.to_owned(),
        stage: stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: vec![LANG_GO.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}

/// Go-bridge-only explain rules (zero overlap with `utiny-driver::diagnostics::catalog`).
pub fn go_bridge_explain_rules() -> Vec<ExplainRule> {
    vec![
        make_rule(
            "E-GO-COMPILE",
            "user_source",
            "codegen",
            "Go upstream toolchain compilation or link error",
            "Source packages must compile and link cleanly with the configured Go toolchain.",
            "package main\nfunc main() { invalid }",
            "package main\nfunc main() {}",
            "Inspect the accompanying Go compiler message for exact file, line, and column details.",
        ),
        make_rule(
            "E-GO-TOOLCHAIN",
            "project_config",
            "project_input",
            "Go toolchain missing, invalid, or failed to invoke",
            "Native Go bridge builds require a working `go` toolchain on `PATH` or via `UTINY_GO`.",
            "UTINY_GO=/nonexistent/go utiny check --manifest project.json",
            "utiny check --manifest project.json",
            "Install Go 1.22+ or set `UTINY_GO` to a valid `go` executable.",
        ),
        make_rule(
            "W-GO-VET",
            "user_source",
            "type_check",
            "Warning reported by `go vet` static analysis",
            "Fix suspicious constructs reported by `go vet` (for example mismatched printf verbs or unreachable code).",
            "package main\nimport \"fmt\"\nfunc main() { fmt.Printf(\"%d\", \"hi\") }",
            "package main\nimport \"fmt\"\nfunc main() { fmt.Printf(\"%s\", \"hi\") }",
            "With `--deny-warnings`, `W-GO-VET` warnings block artifact publication.",
        ),
    ]
}

pub fn is_go_convertible_numeric(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "uint"
            | "uintptr"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "byte"
            | "rune"
            | "float32"
            | "float64"
    )
}

/// Builds a machine-applicable `T(expr)` suggestion for Go `E-TYPE-ASSIGN` diagnostics.
pub fn build_go_bridge_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    if diagnostic.code != "E-TYPE-ASSIGN" {
        return None;
    }
    let expected = diagnostic.expected.as_deref().and_then(Value::as_str)?;
    let actual = diagnostic.actual.as_deref().and_then(Value::as_str)?;
    if expected == actual
        || !is_go_convertible_numeric(expected)
        || !is_go_convertible_numeric(actual)
    {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let file = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)?;
    let expr_bytes = file.bytes.get(span.start..span.end)?;
    let expr_text = std::str::from_utf8(expr_bytes).ok()?;
    if expr_text.trim().is_empty() || expr_text.contains('\n') {
        return None;
    }
    let replacement = format!("{expected}({expr_text})");
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        replacement.clone(),
        Applicability::MachineApplicable,
        format!("convert explicitly: `{replacement}`"),
    )
}

/// Converts a logical path from Go tool output to a workspace-relative slash path.
pub fn normalize_reported_file(raw: &str, stage_root: &Path) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    if let Ok(rel) = path.strip_prefix(stage_root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    if let Ok(canon_stage) = std::fs::canonicalize(stage_root) {
        if let Ok(canon_file) = std::fs::canonicalize(path) {
            if let Ok(rel) = canon_file.strip_prefix(&canon_stage) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
    }
    trimmed.trim_start_matches("./").replace('\\', "/")
}

fn read_span_text(sources: &BTreeMap<String, String>, span: &SourceSpan) -> Option<String> {
    let src = sources.get(&span.file)?;
    let slice = src.as_bytes().get(span.start..span.end)?;
    std::str::from_utf8(slice).ok().map(str::to_owned)
}

fn floor_char_boundary(src: &str, mut idx: usize) -> usize {
    idx = idx.min(src.len());
    while idx > 0 && !src.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(src: &str, mut idx: usize) -> usize {
    idx = idx.min(src.len());
    while idx < src.len() && !src.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn clamp_span(
    file: String,
    start: usize,
    end: usize,
    sources: &BTreeMap<String, String>,
) -> SourceSpan {
    if let Some(src) = sources.get(&file) {
        let len = src.len();
        let s = floor_char_boundary(src, start);
        let mut e = ceil_char_boundary(src, end.max(s));
        if e == s && s < len {
            let ch_len = src[s..].chars().next().map_or(1, char::len_utf8);
            e = (s + ch_len).min(len);
        }
        SourceSpan {
            file,
            start: s,
            end: e,
        }
    } else {
        SourceSpan {
            file,
            start,
            end: end.max(start),
        }
    }
}

fn normalize_go_type_name(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("untyped ") {
        s = rest.trim();
    }
    if let Some(rest) = s.strip_suffix(" constant") {
        s = rest.trim();
    }
    match s {
        "float" => "float64".to_owned(),
        other => other.to_owned(),
    }
}

fn parse_cannot_use_types(msg: &str) -> Option<(String, String, &'static str)> {
    let rest = msg.strip_prefix("cannot use ")?;
    let paren_open = rest.find(" (")?;
    let after_open = &rest[paren_open + 2..];
    let paren_close = after_open.find(") as ")?;
    let actual_desc = &after_open[..paren_close];
    let after_as = &after_open[paren_close + 5..];
    let (expected_raw, ctx) = after_as.split_once(" value in ")?;
    let actual_raw = actual_desc
        .strip_prefix("variable of type ")
        .or_else(|| actual_desc.strip_prefix("value of struct type "))
        .or_else(|| actual_desc.strip_prefix("value of type "))
        .or_else(|| actual_desc.strip_prefix("constant of type "))
        .or_else(|| actual_desc.strip_suffix(" constant"))
        .unwrap_or(actual_desc);
    let ctx_kind = if ctx.starts_with("argument to ") {
        "arg"
    } else if ctx.starts_with("return statement") {
        "ret"
    } else {
        "assign"
    };
    Some((
        normalize_go_type_name(expected_raw),
        normalize_go_type_name(actual_raw),
        ctx_kind,
    ))
}

fn parse_undefined_name(msg: &str) -> Option<&str> {
    let rest = msg.strip_prefix("undefined: ")?;
    let name = rest.split_whitespace().next()?;
    (!name.is_empty()).then_some(name)
}

fn pick_similar_candidate<'a>(
    missing: &str,
    candidates: &'a [Value],
) -> Option<(&'a str, Option<RelatedSpan>)> {
    let mut best: Option<(usize, &'a str, Option<RelatedSpan>)> = None;
    for cand in candidates {
        let Some(name) = cand.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name == missing || name == "_" {
            continue;
        }
        let dist = levenshtein_distance(missing, name);
        let max_len = missing.len().max(name.len());
        if dist == 0 || dist > 2 || dist * 2 > max_len {
            continue;
        }
        let rel = match (
            cand.get("file").and_then(Value::as_str),
            cand.get("start").and_then(Value::as_u64),
            cand.get("end").and_then(Value::as_u64),
        ) {
            (Some(file), Some(start), Some(end)) if !file.is_empty() => Some(RelatedSpan::new(
                file.to_owned(),
                start as usize,
                end as usize,
                format!("`{name}` declared here"),
            )),
            _ => None,
        };
        let replace = match &best {
            None => true,
            Some((best_dist, best_name, _)) => (dist, name) < (*best_dist, *best_name),
        };
        if replace {
            best = Some((dist, name, rel));
        }
    }
    best.map(|(_, name, rel)| (name, rel))
}

fn map_analyzer_diag(
    item: &Value,
    stage_root: &Path,
    sources: &BTreeMap<String, String>,
) -> Option<Box<Diagnostic>> {
    let kind = item.get("kind").and_then(Value::as_str).unwrap_or("type");
    let raw_msg = item.get("message").and_then(Value::as_str)?.trim();
    if raw_msg.is_empty() {
        return None;
    }
    let raw_file = item.get("file").and_then(Value::as_str).unwrap_or("");
    let file = normalize_reported_file(raw_file, stage_root);
    let start = item.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
    let end = item
        .get("end")
        .and_then(Value::as_u64)
        .unwrap_or(start as u64) as usize;
    let span = clamp_span(file.clone(), start, end, sources);

    let level = item.get("level").and_then(Value::as_str).unwrap_or("error");
    let mut diag = match kind {
        "syntax" => Diagnostic::user_source_with_span(
            "E-GO1-SYNTAX",
            "parse",
            raw_msg.to_owned(),
            span,
            "fix the Go syntax error reported at this location",
        ),
        "package_mismatch" => Diagnostic::user_source_with_span(
            "E-GO1-PACKAGE",
            "bind",
            raw_msg.to_owned(),
            span,
            "all Go files in the same package directory must share one package clause",
        ),
        "dep_cycle" => Diagnostic::user_source_with_span(
            "E-DEP-CYCLE",
            "import",
            raw_msg.to_owned(),
            span,
            "break the cycle between local Go packages",
        ),
        "iface_impl" => Diagnostic::user_source_with_span(
            "E-TYPE-INTERFACE-IMPL",
            "type_check",
            raw_msg.to_owned(),
            span,
            "implement every missing or mismatched interface method with exact signature",
        ),
        "missing_return" => Diagnostic::user_source_with_span(
            "E-CHECK-MISSING-RETURN",
            "type_check",
            raw_msg.to_owned(),
            span,
            "ensure every reachable control-flow path returns a value",
        ),
        "unreachable" => Diagnostic::warning_with_span(
            "W-UNREACHABLE-CODE",
            "type_check",
            raw_msg.to_owned(),
            span,
            "remove unreachable statements after terminating control flow",
        ),
        "const_cond" => Diagnostic::warning_with_span(
            "W-CONST-CONDITION",
            "type_check",
            raw_msg.to_owned(),
            span,
            "replace the constant condition with a runtime predicate or remove the dead branch",
        ),
        "nil_deref" => Diagnostic::user_source_with_span(
            "E-CHECK-NULL-DEREF",
            "type_check",
            raw_msg.to_owned(),
            span,
            "initialize the pointer to a non-nil value before dereferencing it",
        ),
        "chan_closed_send" => Diagnostic::user_source_with_span(
            "E-CHECK-CHAN-CLOSED-SEND",
            "type_check",
            raw_msg.to_owned(),
            span,
            "do not send on a channel after calling `close(ch)`",
        ),
        "unused_import" => Diagnostic::user_source_with_span(
            "E-GO1-UNUSED-IMPORT",
            "import",
            raw_msg.to_owned(),
            span,
            "remove the unused import or use a blank import `_`",
        ),
        "unused_local" => Diagnostic::user_source_with_span(
            "E-GO1-UNUSED-LOCAL",
            "type_check",
            raw_msg.to_owned(),
            span,
            "use the declared variable or assign it to `_`",
        ),
        _ => classify_go_types_message(raw_msg, span, level, sources),
    };

    if diag.code == "E-TYPE-ASSIGN" {
        if let (Some(expected), Some(actual)) = (
            diag.expected.as_deref().and_then(Value::as_str),
            diag.actual.as_deref().and_then(Value::as_str),
        ) {
            if expected != actual
                && is_go_convertible_numeric(expected)
                && is_go_convertible_numeric(actual)
            {
                if let Some(expr) = diag
                    .primary
                    .as_deref()
                    .and_then(|s| read_span_text(sources, s))
                {
                    if !expr.trim().is_empty() && !expr.contains('\n') {
                        *diag.help = vec![format!("convert explicitly with {expected}({expr})")];
                    }
                }
            }
        }
    }

    if let Some(explicit_code) = item.get("code").and_then(Value::as_str) {
        if !explicit_code.is_empty() && kind != "type" {
            diag.code = explicit_code.to_owned();
        }
    }

    if let Some(exp) = item.get("expected").and_then(Value::as_str) {
        if !exp.is_empty() {
            diag.expected = Some(Box::new(Value::String(normalize_go_type_name(exp))));
        }
    }
    if let Some(act) = item.get("actual").and_then(Value::as_str) {
        if !act.is_empty() {
            diag.actual = Some(Box::new(Value::String(normalize_go_type_name(act))));
        }
    }

    if let Some(rels) = item.get("related").and_then(Value::as_array) {
        for r in rels {
            let rf = normalize_reported_file(
                r.get("file").and_then(Value::as_str).unwrap_or(""),
                stage_root,
            );
            let rs = r.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
            let re = r.get("end").and_then(Value::as_u64).unwrap_or(rs as u64) as usize;
            let lbl = r.get("label").and_then(Value::as_str).unwrap_or("");
            if !rf.is_empty() {
                let sp = clamp_span(rf, rs, re, sources);
                diag.related
                    .push(RelatedSpan::new(sp.file, sp.start, sp.end, lbl));
            }
        }
    }

    if diag.code == "E-GO1-BIND" {
        if let Some(missing) = parse_undefined_name(raw_msg) {
            if let Some(cands) = item.get("candidates").and_then(Value::as_array) {
                if let Some((best_name, rel)) = pick_similar_candidate(missing, cands) {
                    *diag.help = vec![format!("a similar name exists: '{best_name}'")];
                    if let Some(mut r) = rel {
                        r.file = normalize_reported_file(&r.file, stage_root);
                        diag.related.push(r);
                    }
                }
            }
        }
    }

    Some(diag)
}

fn classify_go_types_message(
    msg: &str,
    span: SourceSpan,
    level: &str,
    _sources: &BTreeMap<String, String>,
) -> Box<Diagnostic> {
    let lower = msg.to_ascii_lowercase();
    if level == "warning" {
        return Diagnostic::warning_with_span(
            "W-GO-VET",
            "type_check",
            msg.to_owned(),
            span,
            "address the warning reported by Go analysis",
        );
    }
    if lower.contains("imported and not used") {
        return Diagnostic::user_source_with_span(
            "E-GO1-UNUSED-IMPORT",
            "import",
            msg.to_owned(),
            span,
            "remove the unused import or use a blank import `_`",
        );
    }
    if lower.contains("could not import ") {
        return Diagnostic::user_source_with_span(
            "E-IMPORT-NOT-FOUND",
            "import",
            msg.to_owned(),
            span,
            "ensure the imported package exists in the workspace or Go standard library",
        );
    }
    if lower.contains("unexported") || lower.contains("not exported by package ") {
        return Diagnostic::user_source_with_span(
            "E-IMPORT-UNEXPORTED",
            "type_check",
            msg.to_owned(),
            span,
            "export the identifier by capitalizing its name in the defining package",
        );
    }
    if lower.contains("declared and not used") {
        return Diagnostic::user_source_with_span(
            "E-GO1-UNUSED-LOCAL",
            "type_check",
            msg.to_owned(),
            span,
            "use the declared variable or assign it to `_`",
        );
    }
    if lower.contains("overflows") {
        return Diagnostic::user_source_with_span(
            "E-CHECK-CONST-OVERFLOW",
            "type_check",
            msg.to_owned(),
            span,
            "use a wider numeric type or a constant within the target range",
        );
    }
    if lower.contains("division by zero") {
        return Diagnostic::user_source_with_span(
            "E-CHECK-DIV-ZERO",
            "type_check",
            msg.to_owned(),
            span,
            "ensure the divisor is non-zero",
        );
    }
    if lower.contains("is out of bounds (>=") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-ARRAY-INIT",
            "type_check",
            msg.to_owned(),
            span,
            "do not provide more elements or higher indices than the array length",
        );
    }
    if lower.contains("out of bounds") {
        return Diagnostic::user_source_with_span(
            "E-CHECK-ARRAY-BOUNDS",
            "type_check",
            msg.to_owned(),
            span,
            "use an index within the array bounds `[0, len)`",
        );
    }
    if lower.contains("non-boolean condition") || lower.contains("non-bool ") {
        let mut diag = Diagnostic::user_source_with_span(
            "E-TYPE-OPERATOR",
            "type_check",
            msg.to_owned(),
            span,
            "conditions in `if` and `for` statements must have type `bool`",
        );
        diag.expected = Some(Box::new(Value::String("bool".to_owned())));
        return diag;
    }
    if lower.contains("send-only channel")
        || lower.contains("receive-only channel")
        || lower.contains("cannot receive from send-only")
        || lower.contains("cannot send to receive-only")
        || lower.contains("cannot close receive-only")
    {
        return Diagnostic::user_source_with_span(
            "E-TYPE-CHAN-DIR",
            "type_check",
            msg.to_owned(),
            span,
            "respect channel directionality (`chan<- T` vs `<-chan T`)",
        );
    }
    if lower.contains("missing return") {
        return Diagnostic::user_source_with_span(
            "E-CHECK-MISSING-RETURN",
            "type_check",
            msg.to_owned(),
            span,
            "ensure every reachable control-flow path returns a value",
        );
    }
    if lower.contains("does not satisfy ") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-GENERIC-CONSTRAINT",
            "type_check",
            msg.to_owned(),
            span,
            "pass a type argument satisfying the declared generic constraint",
        );
    }
    if lower.contains("does not implement") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-INTERFACE-IMPL",
            "type_check",
            msg.to_owned(),
            span,
            "implement every missing or mismatched interface method with exact signature",
        );
    }
    if lower.contains("too many arguments") || lower.contains("not enough arguments") {
        return Diagnostic::user_source_with_span(
            "E-GO1-CALL-ARITY",
            "type_check",
            msg.to_owned(),
            span,
            "match the exact parameter count required by the callee",
        );
    }
    if msg.starts_with("undefined: ")
        || lower.contains("redeclared in this block")
        || lower.contains("undeclared name:")
    {
        return Diagnostic::user_source_with_span(
            "E-GO1-BIND",
            "bind",
            msg.to_owned(),
            span,
            "declare the identifier in scope or import the package defining it",
        );
    }
    if lower.contains("cannot assign to") && lower.contains("constant") {
        return Diagnostic::user_source_with_span(
            "E-GO1-CONST",
            "type_check",
            msg.to_owned(),
            span,
            "constants cannot be reassigned at runtime",
        );
    }
    if lower.contains("break is not in")
        || lower.contains("continue is not in")
        || lower.contains("break not in ")
        || lower.contains("continue not in ")
    {
        return Diagnostic::user_source_with_span(
            "E-GO1-LOOP-CONTROL",
            "bind",
            msg.to_owned(),
            span,
            "use `break`/`continue` only inside a valid enclosing loop, switch, or select",
        );
    }
    if lower.contains("found packages ") && lower.contains(" in ") {
        return Diagnostic::user_source_with_span(
            "E-GO1-PACKAGE",
            "bind",
            msg.to_owned(),
            span,
            "all Go files in the same package directory must share one package clause",
        );
    }
    if lower.contains("import cycle not allowed") {
        return Diagnostic::user_source_with_span(
            "E-DEP-CYCLE",
            "import",
            msg.to_owned(),
            span,
            "break the cycle between local Go packages",
        );
    }
    if let Some((expected, actual, ctx_kind)) = parse_cannot_use_types(msg) {
        let code = match ctx_kind {
            "arg" => "E-TYPE-ARGUMENT",
            "ret" => "E-TYPE-RETURN",
            _ => "E-TYPE-ASSIGN",
        };
        let mut diag = Diagnostic::user_source_with_span(
            code,
            "type_check",
            msg.to_owned(),
            span,
            "use an explicit conversion or match the expected Go type",
        );
        diag.expected = Some(Box::new(Value::String(expected)));
        diag.actual = Some(Box::new(Value::String(actual)));
        return diag;
    }
    if lower.contains("cannot convert ") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-CONVERSION",
            "type_check",
            msg.to_owned(),
            span,
            "use a valid explicit Go conversion between compatible types",
        );
    }
    if lower.contains("invalid map key type") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-MAP-KEY",
            "type_check",
            msg.to_owned(),
            span,
            "use a comparable Go type as the map key",
        );
    }
    if lower.contains("type arguments but want") || lower.contains("wrong number of type arguments")
    {
        return Diagnostic::user_source_with_span(
            "E-TYPE-GENERIC-ARITY",
            "type_check",
            msg.to_owned(),
            span,
            "pass the exact number of type arguments declared by the generic symbol",
        );
    }
    if lower.contains("ambiguous selector") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            msg.to_owned(),
            span,
            "qualify the embedded field explicitly to resolve ambiguity",
        );
    }
    if lower.contains("not defined on pointer")
        || (lower.contains("mismatched types *") && !lower.contains("cannot use"))
    {
        return Diagnostic::user_source_with_span(
            "E-TYPE-PTR-ARITH",
            "type_check",
            msg.to_owned(),
            span,
            "Go does not allow pointer arithmetic or ordering comparisons on pointers",
        );
    }
    if lower.contains("unknown field ") || lower.contains("has no field or method ") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-UNKNOWN-FIELD",
            "type_check",
            msg.to_owned(),
            span,
            "use a declared field or method on the target type",
        );
    }
    if lower.contains("cannot infer ") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-GENERIC-INFER",
            "type_check",
            msg.to_owned(),
            span,
            "specify explicit type arguments `[T]` at the call site",
        );
    }
    if lower.contains("can only be compared to nil") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-NOT-COMPARABLE",
            "type_check",
            msg.to_owned(),
            span,
            "slices, maps, and functions can only be compared to `nil`",
        );
    }
    if lower.contains("cannot indirect ") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-OPERATOR",
            "type_check",
            msg.to_owned(),
            span,
            "only pointer types can be dereferenced with `*`",
        );
    }
    if lower.contains("3-index slice of string") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-INDEX",
            "type_check",
            msg.to_owned(),
            span,
            "3-index slice expressions are only supported on arrays, pointers to arrays, and slices",
        );
    }
    if lower.contains("invalid argument:") || lower.contains("first argument to append must be") {
        return Diagnostic::user_source_with_span(
            "E-TYPE-ARGUMENT",
            "type_check",
            msg.to_owned(),
            span,
            "pass arguments matching the expected built-in or callee types",
        );
    }
    if lower.contains("mismatched types ") {
        return Diagnostic::user_source_with_span(
            "E-GO1-TYPE",
            "type_check",
            msg.to_owned(),
            span,
            "align operand types or insert an explicit conversion",
        );
    }
    Diagnostic::user_source_with_span(
        "E-GO-COMPILE",
        "type_check",
        msg.to_owned(),
        span,
        "fix the Go error reported at this location",
    )
}

/// Converts structured analyzer diagnostics JSON into `DiagnosticBag`, filtering to `module_files`
/// (and assigning workspace-wide/unowned diagnostics to `owns_unassigned`).
pub fn ingest_analyzer_diagnostics(
    items: &[Value],
    stage_root: &Path,
    sources: &BTreeMap<String, String>,
    module_files: &[String],
    owns_unassigned: bool,
    all_ws_go_files: &[String],
    bag: &mut DiagnosticBag,
) {
    for item in items {
        let Some(diag) = map_analyzer_diag(item, stage_root, sources) else {
            continue;
        };
        let file = diag
            .primary
            .as_deref()
            .map(|s| s.file.as_str())
            .unwrap_or("");
        let belongs_to_mod = if module_files.iter().any(|f| f == file) {
            true
        } else if !file.is_empty() && all_ws_go_files.iter().any(|f| f == file) {
            false
        } else {
            owns_unassigned
        };
        if belongs_to_mod {
            bag.push_boxed(diag);
        }
    }
}

/// Converts `line` (1-based) and `col` (1-based UTF-8 byte column, matching Go `token.Position`)
/// into a UTF-8 byte offset clamped to a char boundary.
fn line_col_to_byte(src: &str, line: usize, col: usize) -> usize {
    let mut cur_line = 1usize;
    let mut line_start = 0usize;
    for (idx, b) in src.bytes().enumerate() {
        if cur_line == line {
            line_start = idx;
            break;
        }
        if b == b'\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    if cur_line < line {
        return src.len();
    }
    let tail = &src[line_start..];
    let line_end = tail.find('\n').map_or(src.len(), |off| line_start + off);
    if col <= 1 {
        return line_start;
    }
    let raw = line_start + (col - 1).min(line_end - line_start);
    let mut pos = floor_char_boundary(src, raw);
    if pos < line_start {
        pos = line_start;
    }
    pos
}

fn parse_go_line_diagnostic(
    line: &str,
    is_warning: bool,
    stage_root: &Path,
    sources: &BTreeMap<String, String>,
) -> Option<Box<Diagnostic>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut parts = trimmed.splitn(4, ':');
    let raw_file = parts.next()?;
    let line_str = parts.next()?;
    let line_no = line_str.trim().parse::<usize>().ok()?;
    let col_or_msg = parts.next()?;
    let (col_no, msg): (usize, String) = if let Ok(c) = col_or_msg.trim().parse::<usize>() {
        (c, parts.next().unwrap_or("").trim().to_owned())
    } else {
        let rest = parts
            .next()
            .map(|p| format!("{col_or_msg}:{p}"))
            .unwrap_or_else(|| col_or_msg.to_owned());
        (1, rest.trim().to_owned())
    };
    let file = normalize_reported_file(raw_file, stage_root);
    let byte_pos = sources
        .get(&file)
        .map_or(0, |src| line_col_to_byte(src, line_no, col_no));
    let span = clamp_span(file, byte_pos, byte_pos, sources);
    let level = if is_warning { "warning" } else { "error" };
    Some(classify_go_types_message(&msg, span, level, sources))
}

/// Parses `go build -json` / `go test -json` / plain stderr compiler diagnostics.
pub fn parse_go_build_output(
    stdout: &str,
    stderr: &str,
    stage_root: &Path,
    sources: &BTreeMap<String, String>,
    is_warning: bool,
    limits: DiagnosticLimits,
) -> DiagnosticBag {
    let mut bag = DiagnosticBag::new(limits);
    let mut saw_any = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if val.get("Action").and_then(Value::as_str) == Some("build-output") {
                if let Some(out_line) = val.get("Output").and_then(Value::as_str) {
                    if let Some(d) =
                        parse_go_line_diagnostic(out_line, is_warning, stage_root, sources)
                    {
                        saw_any = true;
                        bag.push_boxed(d);
                    }
                }
            }
        }
    }
    for line in stderr.lines() {
        if let Some(d) = parse_go_line_diagnostic(line, is_warning, stage_root, sources) {
            saw_any = true;
            bag.push_boxed(d);
        }
    }
    if !saw_any && !stderr.trim().is_empty() && !is_warning {
        let clean = stderr
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let msg = if clean.is_empty() {
            stderr.trim().to_owned()
        } else {
            clean
        };
        bag.push_boxed(Diagnostic::user_source_with_span(
            "E-GO-COMPILE",
            "codegen",
            msg,
            SourceSpan {
                file: String::new(),
                start: 0,
                end: 0,
            },
            "check Go source files and toolchain output",
        ));
    }
    bag
}

/// Parses `go vet -json` output into `W-GO-VET` warnings.
pub fn parse_go_vet_json(
    stdout: &str,
    stage_root: &Path,
    sources: &BTreeMap<String, String>,
    bag: &mut DiagnosticBag,
) {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return;
    };
    let Some(pkgs) = val.as_object() else {
        return;
    };
    for checks in pkgs.values() {
        let Some(check_map) = checks.as_object() else {
            continue;
        };
        for entries in check_map.values() {
            let Some(arr) = entries.as_array() else {
                continue;
            };
            for entry in arr {
                let posn = entry.get("posn").and_then(Value::as_str).unwrap_or("");
                let msg = entry.get("message").and_then(Value::as_str).unwrap_or("");
                if msg.is_empty() {
                    continue;
                }
                let combined = if posn.is_empty() {
                    continue;
                } else {
                    format!("{posn}: {msg}")
                };
                if let Some(d) = parse_go_line_diagnostic(&combined, true, stage_root, sources) {
                    bag.push_boxed(d);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::diagnostics::{clamp_span, line_col_to_byte};

    #[test]
    fn line_col_to_byte_uses_utf8_byte_columns() {
        let src = "// 中文注释\nvar x = 1\n";
        // Line 1: "// " (3 bytes) + 4 CJK chars (12 bytes) = 15 bytes; col 16 is newline/end.
        // Byte col 4 is the start of '中' (byte index 3).
        assert_eq!(line_col_to_byte(src, 1, 4), 3);
        // Byte col 7 is the start of '文' (byte index 6).
        assert_eq!(line_col_to_byte(src, 1, 7), 6);
        // Mid-character byte col 5 backs up cleanly to char boundary 3.
        assert_eq!(line_col_to_byte(src, 1, 5), 3);
        // Line 2 starts right after '\n' at byte 16.
        assert_eq!(line_col_to_byte(src, 2, 1), 16);
        assert_eq!(line_col_to_byte(src, 2, 5), 20);
    }

    #[test]
    fn clamp_span_handles_mid_utf8_without_panic() {
        let mut sources = BTreeMap::new();
        sources.insert("a.go".to_owned(), "// 中文\n".to_owned());
        // Byte 4 is inside '中' (bytes 3..6).
        let sp = clamp_span("a.go".to_owned(), 4, 4, &sources);
        assert!(sources["a.go"].is_char_boundary(sp.start));
        assert!(sources["a.go"].is_char_boundary(sp.end));
        assert!(sp.end > sp.start);
    }
}
