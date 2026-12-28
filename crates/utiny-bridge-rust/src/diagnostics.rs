//! `rustc` / `cargo` JSON diagnostic parser, canonical `E-RUST-*`/`W-RUST-*`
//! mapper, and `--explain` catalog for `utiny-bridge-rust`.

use std::path::Path;

use serde_json::Value;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_frontend_spi::profiles::LANG_RUST;

/// Parsed `"compiler-artifact"` summary record emitted by `cargo --message-format=json`.
#[derive(Debug, Clone)]
pub struct CargoArtifactRecord {
    pub target_name: String,
    pub crate_types: Vec<String>,
    pub target_kinds: Vec<String>,
    pub executable: Option<String>,
    pub filenames: Vec<String>,
}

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
        applicable_profiles: vec![LANG_RUST.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}

/// Complete explanation catalog for every mapped `E-RUST-*` / `W-RUST-*` code.
pub fn rust_bridge_explain_rules() -> Vec<ExplainRule> {
    vec![
        make_rule(
            "E-RUST-SYNTAX",
            "user_source",
            "parse",
            "Rust lexical or syntax error reported by rustc",
            "Source files must conform to Rust grammar with balanced delimiters, valid tokens, and properly terminated statements.",
            "fn main() { let x = ; }",
            "fn main() { let x = 1; let _ = x; }",
            "Check rustc[syntax] note for the exact unexpected token or delimiter.",
        ),
        make_rule(
            "E-RUST-MACRO-DEPTH",
            "user_source",
            "preprocess",
            "Macro or trait recursion limit exceeded in rustc",
            "Recursive macro expansions and trait resolution must terminate within rustc's recursion limit.",
            "macro_rules! inf { ($x:expr) => { inf!($x) }; }\nfn main() { inf!(1); }",
            "macro_rules! base { ($x:expr) => { $x }; }\nfn main() { let _ = base!(1); }",
            "Add a non-recursive base case or increase `#![recursion_limit]` only if bounded.",
        ),
        make_rule(
            "E-RUST-BIND",
            "user_source",
            "type_check",
            "Unresolved variable, function, type, crate, or module path",
            "Every identifier, struct, or imported path must be declared in scope or brought in with `use`.",
            "fn main() { let count = 1; let _ = cont; }",
            "fn main() { let count = 1; let _ = count; }",
            "Check spelling, module visibility, or `use` imports.",
        ),
        make_rule(
            "E-RUST-TYPE",
            "user_source",
            "type_check",
            "Mismatched types in expression, binding, call, or return",
            "Rust enforces strict static typing with no implicit numeric or reference coercions.",
            "fn main() { let x: i64 = 1_i32; let _ = x; }",
            "fn main() { let x: i64 = 1_i32 as i64; let _ = x; }",
            "Align concrete types or insert an explicit conversion.",
        ),
        make_rule(
            "E-RUST-USE-AFTER-MOVE",
            "user_source",
            "borrow_check",
            "Use of a non-Copy value after ownership was moved",
            "Non-Copy values transfer ownership when moved and cannot be read again unless borrowed or cloned.",
            "fn main() { let v = vec![1]; let w = v; let _ = (v.len(), w.len()); }",
            "fn main() { let v = vec![1]; let w = v.clone(); let _ = (v.len(), w.len()); }",
            "Borrow with `&v` or call `.clone()` if two owners are required.",
        ),
        make_rule(
            "E-RUST-BORROW-CONFLICT",
            "user_source",
            "borrow_check",
            "Conflicting overlapping shared and mutable borrows",
            "Rust forbids mutating or mutably borrowing a value while another borrow of it remains active.",
            "fn main() { let mut v = vec![1]; let r = &v; v.push(2); let _ = r.len(); }",
            "fn main() { let mut v = vec![1]; let n = v.len(); v.push(2); let _ = n; }",
            "Shorten the lifetime of the first borrow before creating a conflicting borrow.",
        ),
        make_rule(
            "E-RUST-BORROW-MUT-REQUIRED",
            "user_source",
            "borrow_check",
            "Attempted mutation or mutable borrow of an immutable binding",
            "Bindings are immutable unless declared with `mut` or accessed via `&mut T`.",
            "fn main() { let x = 1; x = 2; }",
            "fn main() { let mut x = 1; x = 2; let _ = x; }",
            "Add `mut` to the binding or accept `&mut T`.",
        ),
        make_rule(
            "E-RUST-DANGLING-BORROW",
            "user_source",
            "borrow_check",
            "Reference outlives the local value it borrows",
            "A reference to stack-local storage cannot escape past the scope that owns that storage.",
            "fn bad<'a>() -> &'a i32 { let x = 1; &x }",
            "fn good() -> i32 { let x = 1; x }",
            "Return an owned value or borrow from a caller-provided lifetime.",
        ),
        make_rule(
            "E-RUST-LIFETIME",
            "user_source",
            "borrow_check",
            "Missing, mismatched, or ambiguous lifetime requirement",
            "Returned references must be tied to a valid input or `'static` lifetime.",
            "fn pick<'a, 'b>(x: &'a str, y: &'b str) -> &'a str { let _ = x; y }",
            "fn pick<'a>(x: &'a str, y: &'a str) -> &'a str { let _ = x; y }",
            "Unify lifetime parameters or add explicit outlives bounds.",
        ),
        make_rule(
            "E-RUST-NON-EXHAUSTIVE-MATCH",
            "user_source",
            "type_check",
            "Non-exhaustive `match` expression missing one or more patterns",
            "Every `match` must cover all possible values of its scrutinee.",
            "enum E { A, B } fn f(e: E) -> i32 { match e { E::A => 1 } }",
            "enum E { A, B } fn f(e: E) -> i32 { match e { E::A => 1, E::B => 2 } }",
            "Add arms for the uncovered variants or a wildcard `_ => ...` arm.",
        ),
        make_rule(
            "E-RUST-TRAIT-BOUND",
            "user_source",
            "type_check",
            "Concrete type does not satisfy a required trait bound",
            "Generic bounds, operators, and `dyn Trait` coercions require the type to implement the specified trait.",
            "trait T { fn f(&self); } struct S; fn go<X: T>(x: &X) { x.f(); } fn main() { go(&S); }",
            "trait T { fn f(&self); } struct S; impl T for S { fn f(&self) {} } fn go<X: T>(x: &X) { x.f(); } fn main() { go(&S); }",
            "Implement the missing trait for the concrete type or derive it.",
        ),
        make_rule(
            "E-RUST-TRAIT-MISSING-METHOD",
            "user_source",
            "type_check",
            "Trait implementation is missing required items or has mismatched signatures",
            "An `impl Trait for Type` block must implement all required methods/items with matching signatures.",
            "trait Speak { fn say(&self) -> i32; } struct Dog; impl Speak for Dog {}",
            "trait Speak { fn say(&self) -> i32; } struct Dog; impl Speak for Dog { fn say(&self) -> i32 { 1 } }",
            "Provide the missing trait item with the exact signature required by the trait.",
        ),
        make_rule(
            "E-RUST-VISIBILITY",
            "user_source",
            "type_check",
            "Access to a private item or field outside its defining module",
            "Items and fields are private unless marked `pub`, `pub(crate)`, or `pub(super)`.",
            "mod m { fn hidden() -> i32 { 1 } } fn main() { let _ = m::hidden(); }",
            "mod m { pub fn hidden() -> i32 { 1 } } fn main() { let _ = m::hidden(); }",
            "Widen visibility only on the intended module boundary.",
        ),
        make_rule(
            "E-RUST-TRY-TYPE",
            "user_source",
            "type_check",
            "The `?` operator cannot convert error into the enclosing return type",
            "The `?` operator requires the enclosing function to return a compatible `Option`, `Result`, or `Try` type.",
            "fn f() -> i32 { let x: Option<i32> = Some(1); x? }",
            "fn f() -> Option<i32> { let x: Option<i32> = Some(1); Some(x?) }",
            "Adjust the return type or map the error via `.map_err(...)` / `From`.",
        ),
        make_rule(
            "E-RUST-MISSING-RETURN",
            "user_source",
            "type_check",
            "Control-flow branch fails to return the declared non-unit value",
            "Every branch of a function returning a non-`()` type must produce a value or diverge.",
            "fn f(c: bool) -> i32 { if c { return 1; } }",
            "fn f(c: bool) -> i32 { if c { return 1; } 0 }",
            "Add an `else` branch or trailing return expression.",
        ),
        make_rule(
            "E-RUST-CONST-DIV-ZERO",
            "user_source",
            "type_check",
            "Compile-time division or remainder by zero",
            "Dividing or taking remainder by a statically known zero triggers a compile error in Rust.",
            "fn main() { let _ = 10 / 0; }",
            "fn main() { let _ = 10 / 2; }",
            "Ensure constant divisors are non-zero.",
        ),
        make_rule(
            "E-RUST-CONST-BOUNDS",
            "user_source",
            "type_check",
            "Compile-time out-of-bounds array index",
            "Indexing a fixed-size array `[T; N]` with a constant index `>= N` fails compilation.",
            "fn main() { let a = [1, 2, 3]; let _ = a[5]; }",
            "fn main() { let a = [1, 2, 3]; let _ = a[2]; }",
            "Keep constant indices strictly within `0..N`.",
        ),
        make_rule(
            "E-RUST-COMPILE",
            "user_source",
            "compile",
            "General Rust compilation error reported by rustc/cargo",
            "The upstream `rustc` compiler rejected the crate or source unit.",
            "fn bad() {} // missing main in binary crate",
            "fn main() {}",
            "Inspect the preserved `rustc[...]` note and primary span for exact details.",
        ),
        make_rule(
            "W-RUST-UNUSED-VAR",
            "user_source",
            "type_check",
            "Local variable is assigned but never read",
            "Prefix intentional unused bindings with `_` or remove dead bindings.",
            "fn main() { let x = 1; }",
            "fn main() { let _x = 1; }",
            "Use the variable or rename it with a leading underscore.",
        ),
        make_rule(
            "W-RUST-UNUSED-MUT",
            "user_source",
            "type_check",
            "Binding is marked `mut` but never mutated",
            "Remove redundant `mut` qualifiers to keep mutability explicit.",
            "fn main() { let mut x = 1; println!(\"{x}\"); }",
            "fn main() { let x = 1; println!(\"{x}\"); }",
            "Remove `mut` unless the variable is mutated.",
        ),
        make_rule(
            "W-RUST-DEAD-CODE",
            "user_source",
            "type_check",
            "Private item is never constructed or called",
            "Remove unused private items, call them, or make intentional library items `pub`.",
            "fn helper() -> i32 { 1 } fn main() {}",
            "fn main() {}",
            "Prefix with `_` or delete dead private code.",
        ),
        make_rule(
            "W-RUST-UNREACHABLE",
            "user_source",
            "type_check",
            "Statement or expression is unreachable after diverging control flow",
            "Remove code following unconditional `return`, `break`, `continue`, or panic macros.",
            "fn f() -> i32 { return 1; 2 }",
            "fn f() -> i32 { 1 }",
            "Restructure control flow so no statements follow a guaranteed return.",
        ),
        make_rule(
            "W-RUST-UNREACHABLE-PATTERN",
            "user_source",
            "type_check",
            "Match arm pattern is shadowed by an earlier unguarded arm",
            "Place specific patterns before catch-all patterns or remove redundant arms.",
            "fn f(x: i32) -> i32 { match x { _ => 0, 1 => 1 } }",
            "fn f(x: i32) -> i32 { match x { 1 => 1, _ => 0 } }",
            "Reorder match arms from most specific to most general.",
        ),
        make_rule(
            "W-RUST-UNUSED-IMPORT",
            "user_source",
            "type_check",
            "Imported symbol from `use` declaration is never referenced",
            "Remove unused `use` imports to keep module dependencies minimal.",
            "use std::collections::BTreeMap; fn main() {}",
            "fn main() {}",
            "Delete the unused import or reference the imported item.",
        ),
        make_rule(
            "W-RUST-LINT",
            "user_source",
            "compile",
            "Warning lint emitted by rustc/cargo",
            "Review upstream rustc lint warnings; `--deny-warnings` treats them as build failures.",
            "#[allow(unused)] fn main() { let x = 1; }",
            "fn main() { let _x = 1; }",
            "Inspect the preserved `rustc[...]` note for the original lint name.",
        ),
    ]
}

fn map_rustc_code(
    raw_code: Option<&str>,
    message: &str,
    primary_label: &str,
    is_warning: bool,
) -> (&'static str, &'static str) {
    let msg_lower = message.to_ascii_lowercase();
    let lbl_lower = primary_label.to_ascii_lowercase();
    let combined = format!("{msg_lower} {lbl_lower}");
    if let Some(code) = raw_code {
        match code {
            "E0382" | "E0381" | "E0507" | "E0383" => {
                return ("E-RUST-USE-AFTER-MOVE", "borrow_check");
            }
            "E0502" | "E0499" | "E0505" | "E0506" | "E0503" => {
                return ("E-RUST-BORROW-CONFLICT", "borrow_check");
            }
            "E0596" | "E0384" | "E0594" => {
                return ("E-RUST-BORROW-MUT-REQUIRED", "borrow_check");
            }
            "E0597" | "E0515" | "E0716" => {
                return ("E-RUST-DANGLING-BORROW", "borrow_check");
            }
            "E0106" | "E0621" | "E0623" | "E0495" => {
                return ("E-RUST-LIFETIME", "borrow_check");
            }
            "E0004" => return ("E-RUST-NON-EXHAUSTIVE-MATCH", "type_check"),
            "E0277" => {
                if combined.contains("the `?` operator")
                    || combined.contains("trait `try`")
                    || combined.contains("trait `fromresidual")
                {
                    return ("E-RUST-TRY-TYPE", "type_check");
                }
                return ("E-RUST-TRAIT-BOUND", "type_check");
            }
            "E0046" | "E0053" | "E0407" => {
                return ("E-RUST-TRAIT-MISSING-METHOD", "type_check");
            }
            "E0603" | "E0616" | "E0624" => return ("E-RUST-VISIBILITY", "type_check"),
            "E0425" | "E0412" | "E0433" | "E0432" | "E0422" => {
                return ("E-RUST-BIND", "type_check");
            }
            "E0317" => return ("E-RUST-MISSING-RETURN", "type_check"),
            "E0308" => {
                if combined.contains("implicitly returns `()`") {
                    return ("E-RUST-MISSING-RETURN", "type_check");
                }
                return ("E-RUST-TYPE", "type_check");
            }
            "E0275" => return ("E-RUST-MACRO-DEPTH", "preprocess"),
            "E0080" | "unconditional_panic" | "arithmetic_overflow" => {
                if (combined.contains("divide") && combined.contains("zero"))
                    || (combined.contains("remainder") && combined.contains("zero"))
                {
                    return ("E-RUST-CONST-DIV-ZERO", "type_check");
                }
                if combined.contains("index out of bounds") {
                    return ("E-RUST-CONST-BOUNDS", "type_check");
                }
                return if is_warning {
                    ("W-RUST-LINT", "compile")
                } else {
                    ("E-RUST-COMPILE", "compile")
                };
            }
            "unused_variables" => return ("W-RUST-UNUSED-VAR", "type_check"),
            "unused_mut" => return ("W-RUST-UNUSED-MUT", "type_check"),
            "dead_code" => return ("W-RUST-DEAD-CODE", "type_check"),
            "unreachable_code" => return ("W-RUST-UNREACHABLE", "type_check"),
            "unreachable_patterns" => return ("W-RUST-UNREACHABLE-PATTERN", "type_check"),
            "unused_imports" => return ("W-RUST-UNUSED-IMPORT", "type_check"),
            _ => {}
        }
    }
    if msg_lower.contains("recursion limit") {
        return ("E-RUST-MACRO-DEPTH", "preprocess");
    }
    if msg_lower.contains("lifetime may not live long enough") {
        return ("E-RUST-LIFETIME", "borrow_check");
    }
    if msg_lower.contains("does not live long enough") {
        return ("E-RUST-DANGLING-BORROW", "borrow_check");
    }
    if !is_warning
        && raw_code.is_none()
        && (msg_lower.contains("expected ")
            || msg_lower.contains("unexpected ")
            || msg_lower.contains("unclosed delimiter")
            || msg_lower.contains("unterminated")
            || msg_lower.contains("unknown start of token")
            || msg_lower.contains("invalid suffix")
            || msg_lower.contains("cannot parse"))
    {
        return ("E-RUST-SYNTAX", "parse");
    }
    if is_warning {
        ("W-RUST-LINT", "compile")
    } else {
        ("E-RUST-COMPILE", "compile")
    }
}

fn normalize_span_file(raw: &str, strip_root: Option<&Path>) -> String {
    let cleaned = raw.strip_prefix("./").unwrap_or(raw);
    if let Some(root) = strip_root {
        let p = Path::new(cleaned);
        if let Ok(rel) = p.strip_prefix(root) {
            let s = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if !s.is_empty() {
                return s;
            }
        }
    }
    cleaned.replace('\\', "/")
}

fn is_summary_pseudo_diag(msg: &str, has_spans: bool) -> bool {
    if has_spans {
        return false;
    }
    let lower = msg.to_ascii_lowercase();
    lower.starts_with("aborting due to")
        || lower.ends_with("warning emitted")
        || lower.ends_with("warnings emitted")
        || lower.starts_with("for more information about this error")
        || lower.starts_with("some errors have detailed explanations")
        || lower.starts_with("generated ")
        || lower.contains(" generated ")
}

fn trim_nsl_trailing(tok: &str) -> &str {
    tok.trim_end_matches(['.', ';', ','])
}

fn is_safe_lib_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

fn is_safe_framework_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_valid_nsl_pair(tok: &str, next: Option<&str>) -> Option<usize> {
    if tok == "-pthread" {
        return Some(1);
    }
    if tok == "-framework" {
        if next.is_some_and(is_safe_framework_name) {
            return Some(2);
        }
        return None;
    }
    if let Some(lib) = tok.strip_prefix("-l") {
        if is_safe_lib_name(lib) {
            return Some(1);
        }
    }
    None
}

fn extract_native_static_libs(msg: &str, out: &mut Vec<String>) {
    let trimmed = msg.trim();
    let Some(list) = trimmed
        .strip_prefix("note: native-static-libs:")
        .or_else(|| trimmed.strip_prefix("native-static-libs:"))
    else {
        return;
    };
    let raw: Vec<&str> = list.split_whitespace().collect();
    let mut i = 0;
    while i < raw.len() {
        let tok = trim_nsl_trailing(raw[i]);
        let next = raw.get(i + 1).map(|s| trim_nsl_trailing(s));
        match is_valid_nsl_pair(tok, next) {
            Some(2) => {
                out.push("-framework".to_owned());
                out.push(next.expect("validated framework").to_owned());
                i += 2;
            }
            Some(1) => {
                out.push(tok.to_owned());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

fn push_non_json_fallback_diag(
    line: &str,
    pending_errors: &mut Vec<String>,
    pending_warnings: &mut Vec<String>,
) {
    let trimmed = line.trim();
    if let Some(rest) = trimmed
        .strip_prefix("error:")
        .or_else(|| trimmed.strip_prefix("error["))
    {
        let msg = if trimmed.starts_with("error[") {
            trimmed
        } else {
            rest.trim()
        };
        if !msg.is_empty() && !is_summary_pseudo_diag(msg, false) {
            pending_errors.push(msg.to_owned());
        }
    } else if let Some(rest) = trimmed.strip_prefix("warning:") {
        let msg = rest.trim();
        if !msg.is_empty() && !is_summary_pseudo_diag(msg, false) {
            pending_warnings.push(msg.to_owned());
        }
    }
}

fn flush_non_json_diags(
    bag: &mut DiagnosticBag,
    pending_errors: Vec<String>,
    pending_warnings: Vec<String>,
) {
    if !bag.has_errors() {
        for msg in pending_errors {
            let mut diag = Diagnostic::project_config(
                "E-RUST-COMPILE",
                msg,
                "run `utiny --explain E-RUST-COMPILE` for details",
            );
            diag.category = "user_source".to_owned();
            diag.stage = "compile".to_owned();
            bag.push(*diag);
        }
    }
    if bag.items().iter().all(|d| !d.is_warning()) && bag.has_errors() {
        for msg in pending_warnings {
            let mut diag = Diagnostic::project_config(
                "W-RUST-LINT",
                msg,
                "run `utiny --explain W-RUST-LINT` for details",
            );
            diag.category = "user_source".to_owned();
            diag.severity = "warning".to_owned();
            diag.stage = "compile".to_owned();
            bag.push(*diag);
        }
    }
}

fn convert_rustc_message(
    v: &Value,
    strip_root: Option<&Path>,
    nsl_tokens: &mut Vec<String>,
) -> Option<Diagnostic> {
    let level = v.get("level").and_then(Value::as_str).unwrap_or("");
    let message = v.get("message").and_then(Value::as_str).unwrap_or("");
    if message.is_empty() {
        return None;
    }
    if level == "note" {
        if v.get("code").is_none_or(Value::is_null) {
            extract_native_static_libs(message, nsl_tokens);
        }
        return None;
    }
    if level == "failure-note" || level == "help" {
        return None;
    }
    let is_warning = level == "warning";
    if !is_warning && !matches!(level, "error" | "error: internal compiler error") {
        return None;
    }
    let spans = v
        .get("spans")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if is_summary_pseudo_diag(message, !spans.is_empty()) {
        return None;
    }

    let raw_code = v
        .get("code")
        .and_then(|c| c.get("code"))
        .and_then(Value::as_str);

    let mut primary: Option<SourceSpan> = None;
    let mut primary_label = String::new();
    let mut related: Vec<RelatedSpan> = Vec::new();
    for sp in spans {
        let Some(file_raw) = sp.get("file_name").and_then(Value::as_str) else {
            continue;
        };
        let file = normalize_span_file(file_raw, strip_root);
        let start = sp.get("byte_start").and_then(Value::as_u64).unwrap_or(0) as usize;
        let end = sp
            .get("byte_end")
            .and_then(Value::as_u64)
            .unwrap_or(start as u64) as usize;
        let end = end.max(start);
        let is_primary = sp
            .get("is_primary")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let label = sp
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if is_primary && primary.is_none() {
            primary = Some(SourceSpan { file, start, end });
            primary_label = label;
        } else {
            let lbl = if label.is_empty() {
                "related span".to_owned()
            } else {
                label
            };
            related.push(RelatedSpan::new(file, start, end, lbl));
        }
    }
    let (mapped_code, stage) = map_rustc_code(raw_code, message, &primary_label, is_warning);

    let mut help = Vec::new();
    let mut note = Vec::new();
    if let Some(rc) = raw_code {
        note.push(format!("rustc[{rc}]"));
    }
    if let Some(children) = v.get("children").and_then(Value::as_array) {
        for ch in children {
            let clevel = ch.get("level").and_then(Value::as_str).unwrap_or("");
            let cmsg = ch.get("message").and_then(Value::as_str).unwrap_or("");
            match clevel {
                "help" => {
                    if !cmsg.is_empty() {
                        help.push(cmsg.to_owned());
                    }
                    if let Some(cspans) = ch.get("spans").and_then(Value::as_array) {
                        for csp in cspans {
                            if let Some(rep) = csp
                                .get("suggested_replacement")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                            {
                                help.push(format!("suggestion: `{rep}`"));
                            }
                        }
                    }
                }
                "note" if !cmsg.is_empty() => {
                    note.push(cmsg.to_owned());
                }
                _ => {}
            }
        }
    }

    let mut diag = Diagnostic {
        code: mapped_code.to_owned(),
        category: "user_source".to_owned(),
        severity: if is_warning { "warning" } else { "error" }.to_owned(),
        stage: stage.to_owned(),
        message: message.to_owned(),
        primary: primary.map(Box::new),
        location: None,
        fingerprint: None,
        anchor: None,
        root_cause_rank: None,
        suppressed_cascade_count: None,
        related: Box::new(related),
        expected: None,
        actual: None,
        constraint_id: None,
        help: Box::new(help),
        note: Box::new(note),
        suggestion: None,
        explain_id: Some(mapped_code.to_owned()),
    };
    if diag.help.is_empty() {
        diag.help
            .push(format!("run `utiny --explain {mapped_code}` for details"));
    }
    Some(diag)
}

/// Parses `rustc --error-format=json` stderr output into diagnostics and `native-static-libs` tokens.
pub fn parse_rustc_ndjson(
    stderr: &str,
    strip_root: Option<&Path>,
    limits: DiagnosticLimits,
) -> (DiagnosticBag, Vec<String>) {
    let mut bag = DiagnosticBag::new(limits);
    let mut nsl_tokens = Vec::new();
    let mut pending_errors = Vec::new();
    let mut pending_warnings = Vec::new();
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(diag) = convert_rustc_message(&v, strip_root, &mut nsl_tokens) {
                bag.push(diag);
            }
        } else {
            push_non_json_fallback_diag(trimmed, &mut pending_errors, &mut pending_warnings);
        }
    }
    flush_non_json_diags(&mut bag, pending_errors, pending_warnings);
    (bag, nsl_tokens)
}

/// Parses `cargo --message-format=json` stdout (and stderr for fallback diagnostics)
/// into diagnostics, emitted artifact records, and `native-static-libs` tokens.
pub fn parse_cargo_ndjson(
    stdout: &str,
    stderr: &str,
    strip_root: Option<&Path>,
    limits: DiagnosticLimits,
) -> (DiagnosticBag, Vec<CargoArtifactRecord>, Vec<String>) {
    let mut bag = DiagnosticBag::new(limits);
    let mut artifacts = Vec::new();
    let mut nsl_tokens = Vec::new();
    let mut pending_errors = Vec::new();
    let mut pending_warnings = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            push_non_json_fallback_diag(trimmed, &mut pending_errors, &mut pending_warnings);
            continue;
        };
        match v.get("reason").and_then(Value::as_str).unwrap_or("") {
            "compiler-message" => {
                if let Some(msg) = v.get("message") {
                    if let Some(diag) = convert_rustc_message(msg, strip_root, &mut nsl_tokens) {
                        bag.push(diag);
                    }
                }
            }
            "compiler-artifact" => {
                let target = v.get("target");
                let target_name = target
                    .and_then(|t| t.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let crate_types = target
                    .and_then(|t| t.get("crate_types"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let target_kinds = target
                    .and_then(|t| t.get("kind"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let executable = v
                    .get("executable")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let filenames = v
                    .get("filenames")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                artifacts.push(CargoArtifactRecord {
                    target_name,
                    crate_types,
                    target_kinds,
                    executable,
                    filenames,
                });
            }
            _ => {}
        }
    }

    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(diag) = convert_rustc_message(&v, strip_root, &mut nsl_tokens) {
                bag.push(diag);
            }
        } else {
            push_non_json_fallback_diag(trimmed, &mut pending_errors, &mut pending_warnings);
        }
    }

    flush_non_json_diags(&mut bag, pending_errors, pending_warnings);
    (bag, artifacts, nsl_tokens)
}

/// Validates allowlisted `native-static-libs` tokens and emits them verbatim in
/// exact preserved relative order inside `extra_link_args` (leaving `extra_link_libs` empty).
pub fn split_native_static_libs(tokens: &[String]) -> (Vec<String>, Vec<String>) {
    let mut args = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let tok = trim_nsl_trailing(&tokens[i]);
        let next = tokens.get(i + 1).map(|s| trim_nsl_trailing(s));
        match is_valid_nsl_pair(tok, next) {
            Some(2) => {
                args.push("-framework".to_owned());
                args.push(next.expect("validated framework").to_owned());
                i += 2;
            }
            Some(1) => {
                args.push(tok.to_owned());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (Vec::new(), args)
}

#[cfg(test)]
mod tests {
    use crate::diagnostics::{
        is_safe_framework_name, is_safe_lib_name, parse_cargo_ndjson, parse_rustc_ndjson,
        rust_bridge_explain_rules, split_native_static_libs,
    };
    use std::collections::BTreeSet;
    use std::path::Path;
    use utiny_base::diagnostic::DiagnosticLimits;

    #[test]
    fn explain_rules_have_unique_ids_and_examples() {
        let rules = rust_bridge_explain_rules();
        let mut seen = BTreeSet::new();
        for r in rules {
            assert!(seen.insert(r.explain_id.clone()), "dup {}", r.explain_id);
            assert!(!r.summary.trim().is_empty());
            assert!(!r.rule.trim().is_empty());
            assert!(!r.examples.is_empty());
            assert!(!r.examples[0].bad.trim().is_empty());
            assert!(!r.examples[0].good.trim().is_empty());
            assert!(r.examples[0].note.is_some());
        }
    }

    #[test]
    fn maps_rustc_and_cargo_json_records() {
        let raw = concat!(
            r#"{"message":"borrow of moved value: `v`","code":{"code":"E0382"},"level":"error","spans":[{"file_name":"/tmp/s/src/main.rs","byte_start":10,"byte_end":11,"is_primary":true,"label":"value borrowed here"}],"children":[{"level":"help","message":"consider cloning","spans":[{"suggested_replacement":"v.clone()"}]},{"level":"note","message":"move occurs because `v` has type `Vec<i32>`"}]}"#,
            "\n",
            r#"{"message":"native-static-libs: -lgcc_s -lpthread -lc","code":null,"level":"note","spans":[],"children":[]}"#,
            "\n",
            r#"{"message":"aborting due to 1 previous error","code":null,"level":"error","spans":[],"children":[]}"#,
            "\n"
        );
        let (bag, nsl) =
            parse_rustc_ndjson(raw, Some(Path::new("/tmp/s")), DiagnosticLimits::default());
        assert_eq!(bag.items().len(), 1);
        let d = &bag.items()[0];
        assert_eq!(d.code, "E-RUST-USE-AFTER-MOVE");
        assert_eq!(d.primary.as_ref().unwrap().file, "src/main.rs");
        assert!(d.note.iter().any(|n| n == "rustc[E0382]"));
        assert!(d.help.iter().any(|h| h.contains("v.clone()")));
        let (libs, args) = split_native_static_libs(&nsl);
        assert!(libs.is_empty());
        assert_eq!(args, vec!["-lgcc_s", "-lpthread", "-lc"]);

        let cargo_line = r#"{"reason":"compiler-artifact","target":{"name":"demo","crate_types":["bin"],"kind":["bin"]},"executable":"/tmp/t/demo","filenames":["/tmp/t/demo"]}"#;
        let (_cbag, arts, _) =
            parse_cargo_ndjson(cargo_line, "", None, DiagnosticLimits::default());
        assert_eq!(arts.len(), 1);
        assert_eq!(arts[0].executable.as_deref(), Some("/tmp/t/demo"));
    }

    #[test]
    fn p2_5_captures_non_json_cargo_error_and_warning_when_json_omitted() {
        let stderr =
            "warning: unused manifest key: foo\nerror: failed to select a version for `bar`\n";
        let (bag, _arts, _nsl) = parse_cargo_ndjson("", stderr, None, DiagnosticLimits::default());
        assert!(
            bag.items()
                .iter()
                .any(|d| d.code == "E-RUST-COMPILE" && d.message.contains("failed to select"))
        );
        assert!(
            bag.items()
                .iter()
                .any(|d| d.code == "W-RUST-LINT" && d.message.contains("unused manifest key"))
        );
    }

    #[test]
    fn p1_3_nsl_strict_json_note_allowlist_and_order() {
        let raw = concat!(
            r#"{"message":"native-static-libs: -framework CoreFoundation -liconv -pthread -Wl,--evil -L/tmp/bad @/tmp/rsp -l-bad -lfoo; -lbar. -lbaz,","code":null,"level":"note","spans":[],"children":[]}"#,
            "\n",
            r#"{"message":"native-static-libs: -lcoded_note","code":{"code":"N001"},"level":"note","spans":[],"children":[]}"#,
            "\n",
            r#"{"message":"some warning","code":{"code":"dead_code"},"level":"warning","spans":[],"children":[{"level":"note","message":"native-static-libs: -lchild_hack"}]}"#,
            "\n",
            "cargo:warning=native-static-libs: -lhack\n",
            "native-static-libs: -lraw_hack\n",
        );
        let (_bag, nsl) = parse_rustc_ndjson(raw, None, DiagnosticLimits::default());
        let (libs, args) = split_native_static_libs(&nsl);
        assert!(libs.is_empty(), "extra_link_libs must be empty: {libs:?}");
        assert_eq!(
            args,
            vec![
                "-framework",
                "CoreFoundation",
                "-liconv",
                "-pthread",
                "-lfoo",
                "-lbar",
                "-lbaz",
            ]
        );
        assert!(!is_safe_lib_name("."));
        assert!(!is_safe_lib_name(".."));
        assert!(!is_safe_framework_name("."));
        assert!(!is_safe_framework_name(".."));
        assert!(is_safe_lib_name("stdc++"));
        assert!(is_safe_framework_name("CoreFoundation"));
    }

    #[test]
    fn p2_5_summary_generated_warning_ignored() {
        let raw = r#"{"reason":"compiler-message","message":{"message":"`pkg` (lib) generated 1 warning","code":null,"level":"warning","spans":[],"children":[]}}"#;
        let (bag, _arts, _nsl) = parse_cargo_ndjson(raw, "", None, DiagnosticLimits::default());
        assert!(
            bag.items().is_empty(),
            "summary pseudo-diag must be dropped: {:?}",
            bag.items()
        );
    }
}
