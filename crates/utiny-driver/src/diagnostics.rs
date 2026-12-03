use std::collections::BTreeMap;

use serde_json::Value;
use utiny_core::source::Snapshot;

pub use utiny_core::diagnostic::{
    Applicability, DEFAULT_MAX_DIAGNOSTICS, DEFAULT_MAX_RECOVERY_STEPS, Diagnostic,
    DiagnosticFingerprint, DiagnosticLimits, DiagnosticLocation, DiagnosticSuggestion, LineIndex,
    MAX_DIAGNOSTICS_CAP, PureDiagnosticJson, PureJsonExpansion, PureJsonSpan, RelatedSpan,
    SourceSpan, SuggestionBuilder, TruncationMeta, find_similar_name, levenshtein_distance,
    stage_order,
};
pub use utiny_core::diagnostic_bag::{DiagnosticBag, FinalizedDiagnostics};
pub use utiny_core::diagnostic_explain::{ExplainExample, ExplainRegistry, ExplainRule};

pub fn lookup_explain_rule(
    id: &str,
    language_profile: Option<&str>,
    extra_rules: &[ExplainRule],
) -> Option<ExplainRule> {
    let registry = build_explain_registry(extra_rules);
    registry.lookup(id, language_profile)
}

pub fn build_explain_registry(extra_rules: &[ExplainRule]) -> ExplainRegistry {
    let mut registry = core_explain_registry();
    for rule in extra_rules {
        let code_differs = rule.code != rule.explain_id;
        let code = rule.code.clone();
        let explain_id = rule.explain_id.clone();
        registry.merge_rule(rule.clone());
        if code_differs && registry.lookup(&code, None).is_none() {
            registry.register_alias(code, explain_id);
        }
    }
    registry
}

pub fn enrich_diagnostic(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    extra_suggestion: Option<DiagnosticSuggestion>,
) {
    let files = utf8_file_map(snapshot);
    let indices = build_line_indices(&files);
    enrich_single(diagnostic, snapshot, &indices, extra_suggestion, true);
}

pub fn enrich_diagnostics(
    diagnostics: &mut [Diagnostic],
    snapshot: &Snapshot,
    provider: impl Fn(&Diagnostic, &Snapshot) -> Option<DiagnosticSuggestion>,
) {
    enrich_diagnostics_for_profile(diagnostics, snapshot, None, provider);
}

pub fn enrich_diagnostics_for_profile(
    diagnostics: &mut [Diagnostic],
    snapshot: &Snapshot,
    profile: Option<&str>,
    provider: impl Fn(&Diagnostic, &Snapshot) -> Option<DiagnosticSuggestion>,
) {
    let files = utf8_file_map(snapshot);
    let indices = build_line_indices(&files);
    let allow_builtin_type_assign = profile != Some("go1/0.2");
    for diagnostic in diagnostics.iter_mut() {
        let extra = provider(diagnostic, snapshot);
        enrich_single(
            diagnostic,
            snapshot,
            &indices,
            extra,
            allow_builtin_type_assign,
        );
    }
}

fn utf8_file_map(snapshot: &Snapshot) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for file in &snapshot.files {
        if let Ok(text) = std::str::from_utf8(&file.bytes) {
            files.insert(file.logical_path.clone(), text.to_owned());
        }
    }
    files
}

fn build_line_indices(files: &BTreeMap<String, String>) -> BTreeMap<&str, (&str, LineIndex)> {
    files
        .iter()
        .map(|(path, src)| (path.as_str(), (src.as_str(), LineIndex::from_str(src))))
        .collect()
}

fn enrich_single(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    indices: &BTreeMap<&str, (&str, LineIndex)>,
    extra_suggestion: Option<DiagnosticSuggestion>,
    allow_builtin_type_assign: bool,
) {
    ensure_metadata_with_indices(diagnostic, indices);
    let chosen = extra_suggestion
        .or_else(|| suggest_builtin(diagnostic, snapshot, allow_builtin_type_assign));
    if diagnostic.suggestion.is_none() {
        if let Some(s) = chosen {
            if s.applicability == Applicability::MachineApplicable {
                diagnostic
                    .note
                    .retain(|n| !n.starts_with("no machine-applicable edit is offered"));
            }
            diagnostic.suggestion = Some(Box::new(s));
        }
    }
}

fn ensure_metadata_with_indices(
    diagnostic: &mut Diagnostic,
    indices: &BTreeMap<&str, (&str, LineIndex)>,
) {
    if let Some(loc) = diagnostic.primary.as_deref().and_then(|span| {
        indices
            .get(span.file.as_str())
            .map(|(src, idx)| idx.location(src, span.start, span.end))
    }) {
        diagnostic.location = Some(loc);
    }
    for rel in diagnostic.related.iter_mut() {
        if rel.location.is_none() {
            rel.location = indices
                .get(rel.file.as_str())
                .map(|(src, idx)| idx.location(src, rel.start, rel.end));
        }
    }
    if diagnostic.fingerprint.is_none() {
        diagnostic.fingerprint = Some(diagnostic.compute_fingerprint().0);
    }
    if diagnostic.root_cause_rank.is_none() {
        diagnostic.root_cause_rank = Some(stage_order(&diagnostic.stage));
    }
    if diagnostic.explain_id.is_none() {
        diagnostic.explain_id = Some(diagnostic.code.clone());
    }
}

fn snapshot_span_bytes<'a>(snapshot: &'a Snapshot, span: &SourceSpan) -> Option<&'a [u8]> {
    snapshot
        .files
        .iter()
        .find(|file| file.logical_path == span.file)
        .and_then(|file| file.bytes.get(span.start..span.end))
}

fn snapshot_span_str<'a>(snapshot: &'a Snapshot, span: &SourceSpan) -> Option<&'a str> {
    std::str::from_utf8(snapshot_span_bytes(snapshot, span)?).ok()
}

fn is_go_scalar_numeric(ty: &str) -> bool {
    matches!(
        ty,
        "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "byte"
            | "rune"
            | "float32"
            | "float64"
    )
}

fn is_ascii_ident(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn capitalize_first_ascii(s: &str) -> Option<String> {
    let first = *s.as_bytes().first()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    out.push(first.to_ascii_uppercase() as char);
    out.push_str(&s[1..]);
    Some(out)
}

fn push_help_once(diagnostic: &mut Diagnostic, message: String) {
    if !diagnostic.help.iter().any(|existing| existing == &message) {
        diagnostic.help.push(message);
    }
}

fn suggest_return_semicolon(
    snapshot: &Snapshot,
    span: &SourceSpan,
) -> Option<DiagnosticSuggestion> {
    if snapshot_span_bytes(snapshot, span) != Some(b"}") {
        return None;
    }
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.start,
        ";",
        Applicability::MachineApplicable,
        "insert missing `;`",
    )
}

fn suggest_numeric_conversion(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    span: &SourceSpan,
    applicability: Applicability,
    title_prefix: &str,
) -> Option<DiagnosticSuggestion> {
    let expected = diagnostic.expected.as_deref().and_then(Value::as_str)?;
    let actual = diagnostic.actual.as_deref().and_then(Value::as_str)?;
    if expected == actual || !is_go_scalar_numeric(expected) || !is_go_scalar_numeric(actual) {
        return None;
    }
    let expr = snapshot_span_str(snapshot, span)?;
    if expr.trim().is_empty() || expr.contains('\n') {
        return None;
    }
    let replacement = format!("{expected}({expr})");
    let suggestion = SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        replacement.clone(),
        applicability,
        format!("{title_prefix}: `{replacement}`"),
    )?;
    push_help_once(diagnostic, format!("convert explicitly: `{replacement}`"));
    Some(suggestion)
}

fn suggest_unexported_import(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    span: &SourceSpan,
) -> Option<DiagnosticSuggestion> {
    let slice = snapshot_span_str(snapshot, span)?;
    if let Some((prefix, member)) = slice.rsplit_once('.') {
        if !is_ascii_ident(member) {
            return None;
        }
        let capitalized = capitalize_first_ascii(member)?;
        let member_start = span.start + prefix.len() + 1;
        let suggestion = SuggestionBuilder::single_edit(
            snapshot,
            &span.file,
            member_start,
            span.end,
            capitalized.clone(),
            Applicability::MaybeApplicable,
            format!("capitalize `{member}` to `{capitalized}`"),
        )?;
        push_help_once(
            diagnostic,
            format!(
                "exported identifiers start with an uppercase letter (try `{prefix}.{capitalized}`)"
            ),
        );
        return Some(suggestion);
    }
    if !is_ascii_ident(slice) {
        return None;
    }
    let capitalized = capitalize_first_ascii(slice)?;
    let suggestion = SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        capitalized.clone(),
        Applicability::MaybeApplicable,
        format!("capitalize `{slice}` to `{capitalized}`"),
    )?;
    push_help_once(
        diagnostic,
        format!("exported identifiers start with an uppercase letter (try `{capitalized}`)"),
    );
    Some(suggestion)
}

fn suggest_builtin(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    allow_builtin_type_assign: bool,
) -> Option<DiagnosticSuggestion> {
    let span = diagnostic.primary.clone()?;

    if diagnostic.constraint_id.as_deref() == Some("syntax.return_semicolon")
        || diagnostic.explain_id.as_deref() == Some("syntax.return_semicolon")
    {
        return suggest_return_semicolon(snapshot, &span);
    }

    if allow_builtin_type_assign
        && (diagnostic.code == "E-TYPE-ASSIGN"
            || diagnostic.explain_id.as_deref() == Some("type.assign.exact")
            || diagnostic.constraint_id.as_deref() == Some("go1/0.2.assign.exact-type"))
    {
        return suggest_numeric_conversion(
            diagnostic,
            snapshot,
            &span,
            Applicability::MachineApplicable,
            "convert explicitly",
        );
    }

    if diagnostic.code == "E-TYPE-ARGUMENT"
        || diagnostic.explain_id.as_deref() == Some("type.argument.exact")
    {
        return suggest_numeric_conversion(
            diagnostic,
            snapshot,
            &span,
            Applicability::MaybeApplicable,
            "convert argument explicitly",
        );
    }

    if diagnostic.code == "E-IMPORT-UNEXPORTED" {
        return suggest_unexported_import(diagnostic, snapshot, &span);
    }

    None
}

const ALL_PROFILES: &[&str] = &["*"];
const C0_PROFILES: &[&str] = &["c0-safe/0.1"];
const GO0_PROFILES: &[&str] = &["go0/0.1"];
const C11_PROFILES: &[&str] = &["c11/0.2", "c11/0.3", "c23/0.4"];
const C11_V3_PROFILES: &[&str] = &["c11/0.3", "c11/0.2", "c23/0.4"];
const C23_PROFILES: &[&str] = &["c23/0.4"];
const GO1_PROFILES: &[&str] = &["go1/0.2", "go1/0.3", "go1.27/0.4"];
const GO1_V3_PROFILES: &[&str] = &["go1/0.3", "go1/0.2", "go1.27/0.4"];
const GO127_PROFILES: &[&str] = &["go1.27/0.4"];
const V2_ALL_PROFILES: &[&str] = &[
    "c11/0.2",
    "c11/0.3",
    "c23/0.4",
    "go1/0.2",
    "go1/0.3",
    "go1.27/0.4",
];
const GO1_C11_ARG_PROFILES: &[&str] = &[
    "go1/0.2",
    "c11/0.2",
    "go1/0.3",
    "c11/0.3",
    "c23/0.4",
    "go1.27/0.4",
];

#[allow(dead_code)]
struct RuleMeta<'a> {
    category: &'a str,
    stage: &'a str,
    profiles: &'a [&'a str],
    action_kind: &'a str,
    action_target: &'a str,
}

fn default_example_for_code(code: &str, stage: &str, summary: &str, rule: &str) -> ExplainExample {
    match code {
        c if c.starts_with("E-ARTIFACT-") => ExplainExample {
            bad: format!("utiny run --artifact corrupted.utir   // triggers {c}"),
            good: "utiny build --manifest project.json --out app.utir && utiny run --artifact app.utir".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-PROJECT-") || c.starts_with("E-MANIFEST-") || c.starts_with("E-INPUT-") => {
            ExplainExample {
                bad: format!("// invalid project.json / workspace input triggering {c}"),
                good: "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}".to_owned(),
                note: Some(rule.to_owned()),
            }
        }
        c if c.starts_with("E-IR-") || c.starts_with("E-MOD-") => ExplainExample {
            bad: format!("// malformed IR or module payload failing verifier ({c})"),
            good: "// emit verified IR via `utiny build` before passing to `utiny run`".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-VM-") => ExplainExample {
            bad: format!("// runtime operation violating deterministic VM safety ({c}: {summary})"),
            good: "// guard operands/bounds/budgets before executing the operation".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-LINK-") => ExplainExample {
            bad: format!("// mismatched, duplicate, or missing symbol across linked modules ({c})"),
            good: "// align declarations and definitions across translation units before linking".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-PP-") => ExplainExample {
            bad: format!("#include \"missing.h\"   // preprocessor error ({c})"),
            good: "#include \"valid.h\"     // valid directive within configured include_dirs".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-IMPORT-") || c == "E-DEP-CYCLE" => ExplainExample {
            bad: format!("import \"invalid/or/cyclic/pkg\"   // {c}"),
            good: "import \"example.com/app/util\"   // acyclic local or virtual stdlib package".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-GO0-") || c.starts_with("E-GO1-") => ExplainExample {
            bad: format!("// Go source violating {stage} rule ({c}: {summary})"),
            good: "package main\nfunc main() {} // conforms to Go language profile rules".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-C0-") || c.starts_with("E-C11-") || c.starts_with("E-C23-") || c.starts_with("W-C23-") => {
            ExplainExample {
                bad: format!("// C source violating {stage} rule ({c}: {summary})"),
                good: "int main(void) { return 0; } // conforms to C language profile rules".to_owned(),
                note: Some(rule.to_owned()),
            }
        }
        c => ExplainExample {
            bad: format!("// source or invocation triggering {c}: {summary}"),
            good: format!("// satisfy rule: {rule}"),
            note: None,
        },
    }
}

fn register_rule(
    registry: &mut ExplainRegistry,
    code: &str,
    summary: &str,
    rule: &str,
    meta: &RuleMeta<'_>,
) {
    registry.register(ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: meta.category.to_owned(),
        stage: meta.stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: meta.profiles.iter().map(|p| (*p).to_owned()).collect(),
        examples: vec![default_example_for_code(code, meta.stage, summary, rule)],
    });
}

/// Registers a uniform family of `(code, summary, rule)` entries sharing category/stage/profiles/action.
fn register_uniform_family(
    registry: &mut ExplainRegistry,
    meta: RuleMeta<'_>,
    entries: &[(&str, &str, &str)],
) {
    for &(code, summary, rule) in entries {
        register_rule(registry, code, summary, rule, &meta);
    }
}

/// Registers a language family of `(code, stage, summary, rule, action_target)` entries.
fn register_lang_family(
    registry: &mut ExplainRegistry,
    profiles: &[&str],
    entries: &[(&str, &str, &str, &str, &str)],
) {
    for &(code, stage, summary, rule, target) in entries {
        let meta = RuleMeta {
            category: "user_source",
            stage,
            profiles,
            action_kind: "inspect",
            action_target: target,
        };
        register_rule(registry, code, summary, rule, &meta);
    }
}

/// Registers general entries of `(code, category, stage, summary, rule, profiles, action_kind, action_target)`.
type GeneralRuleRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
);

fn register_general(registry: &mut ExplainRegistry, entries: &[GeneralRuleRow]) {
    for &(code, category, stage, summary, rule, profiles, action_kind, action_target) in entries {
        let meta = RuleMeta {
            category,
            stage,
            profiles,
            action_kind,
            action_target,
        };
        register_rule(registry, code, summary, rule, &meta);
    }
}

pub fn core_explain_registry() -> ExplainRegistry {
    let mut reg = ExplainRegistry::new();

    // 1. Artifact I/O & Integrity
    register_general(
        &mut reg,
        &[
            (
                "E-ARTIFACT-CONTEXT",
                "artifact_invalid",
                "project_input",
                "artifact metadata mismatches compilation context",
                "artifact target, language profile, and data model context must match the runtime request",
                ALL_PROFILES,
                "build",
                "artifact",
            ),
            (
                "E-ARTIFACT-DECODE",
                "artifact_invalid",
                "project_input",
                "artifact payload failed JSON decoding",
                "artifact files must be valid UTF-8 JSON conforming to the UTiny artifact schema",
                ALL_PROFILES,
                "build",
                "artifact",
            ),
            (
                "E-ARTIFACT-DIGEST",
                "artifact_invalid",
                "project_input",
                "artifact digest verification failed",
                "the stored artifact digest must equal the canonical SHA-256 hash of its payload",
                ALL_PROFILES,
                "build",
                "artifact",
            ),
            (
                "E-ARTIFACT-ENCODE",
                "internal_error",
                "lower",
                "artifact serialization failed",
                "verified IR programs must serialize deterministically into the artifact envelope",
                ALL_PROFILES,
                "check",
                "manifest",
            ),
            (
                "E-ARTIFACT-FORMAT",
                "artifact_invalid",
                "project_input",
                "unsupported artifact format version",
                "artifact format must be a supported version such as utiny.ir.v1 or utiny.ir.v2",
                ALL_PROFILES,
                "capabilities",
                "artifact_format",
            ),
            (
                "E-ARTIFACT-IDENTITY",
                "artifact_invalid",
                "project_input",
                "artifact snapshot or digest identity mismatch",
                "the artifact snapshot_id and artifact_digest must match --expect-snapshot and --expect-digest",
                ALL_PROFILES,
                "build",
                "new_snapshot",
            ),
            (
                "E-ARTIFACT-PROFILE",
                "artifact_invalid",
                "project_input",
                "unrecognized or incompatible artifact profile",
                "artifact language_profile must match a registered profile supported by the target VM",
                ALL_PROFILES,
                "capabilities",
                "language_profile",
            ),
            (
                "E-ARTIFACT-PROVENANCE",
                "artifact_invalid",
                "project_input",
                "artifact provenance or type-table digest is invalid",
                "artifact provenance metadata must be intact and consistent with the verified module set",
                ALL_PROFILES,
                "build",
                "artifact",
            ),
            (
                "E-ARTIFACT-READ",
                "project_config",
                "project_input",
                "unable to read artifact file from disk",
                "the path passed to --artifact must point to a readable regular artifact file",
                ALL_PROFILES,
                "inspect",
                "artifact_path",
            ),
            (
                "E-ARTIFACT-SIZE",
                "artifact_invalid",
                "project_input",
                "artifact or module exceeds maximum byte size limit",
                "encoded artifacts and modules must remain within the deterministic size limit",
                ALL_PROFILES,
                "inspect",
                "artifact",
            ),
            (
                "E-ARTIFACT-WRITE",
                "project_config",
                "project_input",
                "unable to publish artifact atomically",
                "the --out path must be writable and must not point to an existing directory",
                ALL_PROFILES,
                "inspect",
                "output_path",
            ),
        ],
    );

    // 2. C0 (0.1)
    register_lang_family(
        &mut reg,
        C0_PROFILES,
        &[
            (
                "E-C0-CALL-TYPE",
                "type_check",
                "C0 call argument count or type mismatch",
                "argument count and types must match the function declaration",
                "declaration",
            ),
            (
                "E-C0-DECLARATION",
                "bind",
                "undeclared or duplicate C0 symbol",
                "a function call must use a declaration visible in the current translation unit",
                "declaration",
            ),
            (
                "E-C0-DUPLICATE-DEFINITION",
                "bind",
                "duplicate C0 function definition",
                "each C0 function may have at most one definition across the project",
                "declaration",
            ),
            (
                "E-C0-DUPLICATE-PARAMETER",
                "bind",
                "duplicate parameter name in C0 function",
                "parameter names in a C0 function definition must be unique",
                "parameter",
            ),
            (
                "E-C0-ENTRY",
                "bind",
                "missing or invalid C0 entry point",
                "executable C0 builds require `int main(void)`",
                "entry",
            ),
            (
                "E-C0-LOOP-CONTROL",
                "bind",
                "break or continue outside a C0 loop",
                "`break` and `continue` statements are only valid inside an enclosing loop",
                "statement",
            ),
            (
                "E-C0-RETURN",
                "type_check",
                "invalid or missing C0 return path",
                "every control-flow path of a non-void C0 function must return a value of the declared type",
                "return_paths",
            ),
            (
                "E-C0-SIGNATURE",
                "bind",
                "conflicting C0 prototype and definition signatures",
                "all declarations and the definition of a C0 function must agree on return and parameter types",
                "declaration",
            ),
            (
                "E-C0-SYNTAX",
                "parse",
                "C0 syntax or lexical error",
                "source code must conform to the c0-safe/0.1 grammar",
                "source",
            ),
            (
                "E-C0-TYPE",
                "type_check",
                "C0 expression or statement type mismatch",
                "expressions and operators in C0 must satisfy c0-safe/0.1 type rules",
                "type",
            ),
            (
                "E-C0-UNDEFINED-FUNCTION",
                "bind",
                "declared C0 function has no definition",
                "every called C0 function must have a matching definition in the project",
                "declaration",
            ),
            (
                "E-C0-UNINITIALIZED",
                "type_check",
                "use of potentially uninitialized C0 local variable",
                "c0-safe/0.1 requires local variables to be definitely initialized before read",
                "declaration",
            ),
        ],
    );

    // 3. C11 (0.2 / 0.3)
    register_lang_family(
        &mut reg,
        C11_PROFILES,
        &[
            (
                "E-C11-CALL-TYPE",
                "type_check",
                "C11 call argument count or type mismatch",
                "call arguments must match the function prototype arity and convertible parameter types",
                "declaration",
            ),
            (
                "E-C11-CONFLICT",
                "bind",
                "conflicting C11 type, global, or tag declaration",
                "declarations sharing the same identifier in a scope must have compatible types",
                "declaration",
            ),
            (
                "E-C11-DECLARATION",
                "bind",
                "undeclared identifier or conflicting local declaration in C11",
                "every variable, function, or typedef referenced in C11 must be declared before use",
                "declaration",
            ),
            (
                "E-C11-DUPLICATE-DEFINITION",
                "bind",
                "duplicate external definition in C11",
                "a function or global variable with external linkage may only be defined once",
                "declaration",
            ),
            (
                "E-C11-DUPLICATE-PARAMETER",
                "bind",
                "duplicate parameter name in C11 function",
                "function parameter names in a C11 definition must be distinct",
                "parameter",
            ),
            (
                "E-C11-ENTRY",
                "bind",
                "missing or invalid C11 main entry point",
                "executable C11 programs must define a valid `int main(void)` or `int main(int, char**)` entry",
                "entry",
            ),
            (
                "E-C11-LOOP-CONTROL",
                "bind",
                "invalid break or continue target in C11",
                "`break` requires an enclosing loop or switch, and `continue` requires an enclosing loop",
                "statement",
            ),
            (
                "E-C11-LVALUE",
                "type_check",
                "expression is not a modifiable lvalue",
                "assignment targets, increment/decrement operands, and `&` operands require a valid lvalue",
                "expression",
            ),
            (
                "E-C11-RETURN",
                "type_check",
                "missing return statement on a C11 path",
                "non-void C11 functions must return a value along all reachable paths",
                "return_paths",
            ),
            (
                "E-C11-SIGNATURE",
                "bind",
                "mismatched C11 function declarations",
                "redeclarations of a C11 function must agree on return type, parameter count, and parameter types",
                "declaration",
            ),
            (
                "E-C11-SYNTAX",
                "parse",
                "C11 syntax or lexical error",
                "source code must conform to the supported ISO C11 grammar",
                "source",
            ),
            (
                "E-C11-TYPE",
                "type_check",
                "invalid C11 type specifier or combination",
                "type specifiers, qualifiers, and derived declarators must form a valid C11 type",
                "type",
            ),
            (
                "E-C11-UNDEFINED-FUNCTION",
                "bind",
                "called C11 function is declared but undefined",
                "every non-stdlib function called in a C11 build must be defined in a compiled translation unit",
                "declaration",
            ),
        ],
    );

    // 4. Go0 (0.1)
    register_lang_family(
        &mut reg,
        GO0_PROFILES,
        &[
            (
                "E-GO0-BIND",
                "bind",
                "undefined or redeclared Go0 identifier",
                "identifiers in Go0 must be declared before use and may not be redeclared in the same scope",
                "declaration",
            ),
            (
                "E-GO0-CALL-ARITY",
                "type_check",
                "Go0 call argument count mismatch",
                "a Go0 call must provide the exact number of arguments declared by the callee",
                "parameter",
            ),
            (
                "E-GO0-CALL-TYPE",
                "type_check",
                "Go0 call argument type mismatch",
                "argument types must match the parameter type",
                "parameter",
            ),
            (
                "E-GO0-CONST-RANGE",
                "type_check",
                "Go0 integer constant out of 32-bit int range",
                "Go0 integer constants must fit within signed 32-bit int bounds",
                "constant",
            ),
            (
                "E-GO0-DIV-ZERO",
                "type_check",
                "compile-time division or modulo by zero in Go0",
                "integer division and remainder by constant zero are statically rejected",
                "expression",
            ),
            (
                "E-GO0-ENTRY",
                "bind",
                "missing or invalid Go0 main entry point",
                "executable Go0 programs must declare `package main` with `func main()`",
                "entry",
            ),
            (
                "E-GO0-LOOP-CONTROL",
                "bind",
                "break or continue outside a Go0 for loop",
                "`break` and `continue` in Go0 must appear inside an enclosing `for` loop",
                "statement",
            ),
            (
                "E-GO0-PACKAGE",
                "bind",
                "mismatched package declaration across Go0 files",
                "all translation units in a go0/0.1 project must declare the same package name",
                "package",
            ),
            (
                "E-GO0-RETURN",
                "type_check",
                "missing or invalid Go0 return path",
                "every control-flow path of a Go0 function with a return type must terminate with a matching return",
                "return_paths",
            ),
            (
                "E-GO0-SYNTAX",
                "parse",
                "Go0 syntax or lexical error",
                "source code must conform to the go0/0.1 grammar",
                "source",
            ),
            (
                "E-GO0-TYPE",
                "type_check",
                "Go0 type mismatch",
                "Go0 expressions, conditions, assignments, and call arguments must match their expected types without implicit conversion",
                "type",
            ),
        ],
    );

    // 5. Go1 (0.2 / 0.3)
    register_lang_family(
        &mut reg,
        GO1_PROFILES,
        &[
            (
                "E-GO1-BIND",
                "bind",
                "undefined or redeclared Go1 symbol",
                "Go1 identifiers, package symbols, and type names must be uniquely declared and visible in scope",
                "declaration",
            ),
            (
                "E-GO1-CALL-ARITY",
                "type_check",
                "Go1 call argument count mismatch",
                "Go1 calls must pass the exact number of arguments required by the callee signature",
                "parameter",
            ),
            (
                "E-GO1-CONST",
                "type_check",
                "invalid Go1 constant expression or reassignment",
                "Go1 `const` declarations require compile-time constant expressions and cannot be assigned at runtime",
                "constant",
            ),
            (
                "E-GO1-DIV-ZERO",
                "type_check",
                "compile-time division or modulo by zero in Go1",
                "constant integer division or remainder by zero is rejected at compile time",
                "expression",
            ),
            (
                "E-GO1-ENTRY",
                "bind",
                "missing or invalid Go1 main entry point",
                "executable Go1 builds require `package main` defining `func main()` with no parameters or results",
                "entry",
            ),
            (
                "E-GO1-LOOP-CONTROL",
                "bind",
                "invalid break or continue in Go1",
                "`break` requires an enclosing loop, switch, or select; `continue` requires an enclosing `for` loop",
                "statement",
            ),
            (
                "E-GO1-PACKAGE",
                "bind",
                "inconsistent Go1 package declaration",
                "all Go files belonging to the same package unit must share a single package clause",
                "package",
            ),
            (
                "E-GO1-RETURN",
                "type_check",
                "missing return statement on a Go1 path",
                "a Go1 function declaring result values must end every control-flow path with a return",
                "return_paths",
            ),
            (
                "E-GO1-SYNTAX",
                "parse",
                "Go1 syntax or lexical error",
                "source code must conform to the supported Go 1.22+ grammar",
                "source",
            ),
            (
                "E-GO1-TYPE",
                "type_check",
                "invalid Go1 type expression or declaration",
                "Go1 type declarations and expressions must refer to well-formed types",
                "type",
            ),
        ],
    );

    // 6. Driver / CLI / Imports / Preproc / Modules / Linker / Project / Limits / SPI
    register_general(
        &mut reg,
        &[
            (
                "E-CLI-USAGE",
                "project_config",
                "project_input",
                "malformed or invalid CLI arguments",
                "CLI invocations must supply valid subcommands, required flags, and well-formed values",
                ALL_PROFILES,
                "inspect",
                "cli_usage",
            ),
            (
                "E-DEP-CYCLE",
                "user_source",
                "import",
                "cyclic module or package dependency detected",
                "import and module dependency graphs must be acyclic",
                ALL_PROFILES,
                "inspect",
                "cycles",
            ),
            (
                "E-DIAGNOSTIC-UNKNOWN",
                "project_config",
                "project_input",
                "requested explanation ID is not registered",
                "utiny --explain requires a registered diagnostic code, constraint ID, or rule ID",
                ALL_PROFILES,
                "inspect",
                "diagnostic_code",
            ),
            // Imports (0.3)
            (
                "E-IMPORT-EXTERNAL-UNSUPPORTED",
                "unsupported_feature",
                "import",
                "external or host-OS package import is unsupported",
                "only workspace-local packages and deterministic virtual stdlib packages may be imported",
                GO1_V3_PROFILES,
                "capabilities",
                "stdlib.virtual_go1",
            ),
            (
                "E-IMPORT-NOT-FOUND",
                "user_source",
                "import",
                "imported package not found",
                "every import path must resolve to a discovered workspace package or supported virtual stdlib package",
                GO1_V3_PROFILES,
                "query_graph",
                "imports",
            ),
            (
                "E-IMPORT-UNEXPORTED",
                "user_source",
                "type_check",
                "reference to unexported identifier in another Go package",
                "only identifiers starting with an uppercase letter are exported across Go package boundaries",
                GO1_V3_PROFILES,
                "inspect",
                "suggestion",
            ),
            // Preprocessor (0.3)
            (
                "E-PP-BUDGET",
                "compiler_limitation",
                "preprocess",
                "C11 preprocessor token or expansion budget exceeded",
                "macro expansion and preprocessing output must remain within the deterministic preprocessor budget",
                C11_V3_PROFILES,
                "inspect",
                "macro",
            ),
            (
                "E-PP-DEPTH",
                "compiler_limitation",
                "preprocess",
                "C11 preprocessor include or macro depth exceeded",
                "`#include` nesting and recursive macro expansion must stay within the maximum depth limit",
                C11_V3_PROFILES,
                "inspect",
                "macro",
            ),
            (
                "E-PP-DIRECTIVE",
                "user_source",
                "preprocess",
                "malformed or unsupported C11 preprocessor directive",
                "preprocessor directives must be syntactically balanced and valid",
                C11_V3_PROFILES,
                "inspect",
                "directive",
            ),
            (
                "E-PP-EXPR",
                "user_source",
                "preprocess",
                "invalid `#if` / `#elif` constant integer expression",
                "conditional compilation directives require valid constant integer expressions",
                C11_V3_PROFILES,
                "inspect",
                "directive",
            ),
            (
                "E-PP-INCLUDE-NOT-FOUND",
                "user_source",
                "preprocess",
                "included C11 header file not found",
                "`#include` targets must exist in configured include_dirs, workspace headers, or virtual C11 stdlib headers",
                C11_V3_PROFILES,
                "project.inspect",
                "include_dirs",
            ),
            // ISO C11/C23 & Go 1.22–1.27 Standard Alignment (SPEC-STD-001)
            (
                "E-C11-STATIC-ASSERT",
                "user_source",
                "type_check",
                "compile-time static assertion failed",
                "`_Static_assert` / C23 `static_assert` constant condition evaluated to 0",
                C11_V3_PROFILES,
                "edit",
                "static_assert",
            ),
            (
                "E-C11-GENERIC-NO-MATCH",
                "user_source",
                "type_check",
                "no matching association in `_Generic` selection",
                "`_Generic` controlling expression type must match a unique association type or provide a `default:` association",
                C11_V3_PROFILES,
                "edit",
                "generic",
            ),
            (
                "E-C23-CONSTEXPR",
                "user_source",
                "type_check",
                "invalid C23 `constexpr` object declaration or mutation",
                "C23 `constexpr` objects require compile-time constant initializers and cannot be mutated",
                C23_PROFILES,
                "edit",
                "constexpr",
            ),
            (
                "E-C23-BITINT",
                "user_source",
                "type_check",
                "invalid C23 `_BitInt(N)` bit width",
                "signed `_BitInt(N)` requires 2 <= N <= 64 and `unsigned _BitInt(N)` requires 1 <= N <= 64",
                C23_PROFILES,
                "edit",
                "bitint",
            ),
            (
                "W-C23-NODISCARD",
                "user_source",
                "type_check",
                "ignoring return value of function declared `[[nodiscard]]`",
                "assign or explicitly cast `(void)` the result of a `[[nodiscard]]` call",
                C23_PROFILES,
                "edit",
                "call",
            ),
            (
                "W-C23-DEPRECATED",
                "user_source",
                "type_check",
                "use of symbol marked `[[deprecated]]`",
                "migrate away from deprecated functions or symbols",
                C23_PROFILES,
                "edit",
                "call",
            ),
            (
                "E-TYPE-GENERIC-METHOD-IFACE",
                "user_source",
                "type_check",
                "generic methods are prohibited on interfaces per Go 1.27 specification",
                "interface methods cannot declare type parameters and generic methods cannot satisfy interface methods",
                GO127_PROFILES,
                "edit",
                "method",
            ),
            (
                "E-TYPE-STRUCT-LIT-KEY",
                "user_source",
                "type_check",
                "invalid or ambiguous struct literal field key",
                "struct literal keys must resolve unambiguously to a direct or promoted struct field without duplicate initialization",
                GO1_V3_PROFILES,
                "edit",
                "struct_literal",
            ),
            (
                "E-VM-PANIC",
                "runtime_fault",
                "execute",
                "unrecovered Go panic during deterministic execution",
                "a `panic(...)` call unwound the call stack without being caught by `recover()` inside a deferred function",
                GO1_V3_PROFILES,
                "inspect",
                "panic",
            ),
            // ADR-017: Generic Polyglot IR v2 & VM64-v2 Core Primitives (language-agnostic)
            (
                "E-IR-TAGGED-ENUM",
                "artifact_invalid",
                "ir_verify",
                "invalid TaggedEnum definition or instruction in IR v2",
                "tagged enums must declare non-empty unique variant names and tags, and instructions must reference valid variant/field indices",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-DYN",
                "artifact_invalid",
                "ir_verify",
                "invalid DynValue instruction or literal in IR v2",
                "DynValue instructions require a valid TypeKind::DynValue entry, non-unit boxed types, valid BigInt literals, and matching stack arity",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-CLEANUP",
                "artifact_invalid",
                "ir_verify",
                "invalid CleanupPush signature in IR v2",
                "CleanupPush requires a zero-parameter, zero-result function or closure TypeId",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-EXCEPTION",
                "artifact_invalid",
                "ir_verify",
                "invalid structured exception handler or instruction in IR v2",
                "TryPush requires an in-bounds catch_block, non-unit exc_ty, and empty operand stack; CatchValue must be reachable from TryPush",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-RC",
                "artifact_invalid",
                "ir_verify",
                "invalid Rc type or instruction in IR v2",
                "Rc requires a non-unit element type and matching target pointer types for RcAsPtrAt",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-REFCELL",
                "artifact_invalid",
                "ir_verify",
                "invalid RefCell type or borrow instruction in IR v2",
                "RefCell requires a non-unit element type, matching borrow pointer target type, and non-const pointer for mutable borrows",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-VM-ENUM-TAG",
                "runtime_fault",
                "execute",
                "runtime tagged enum variant tag mismatch",
                "TaggedEnumPayloadAt attempted to extract payload fields from an inactive enum variant",
                ALL_PROFILES,
                "inspect",
                "enum",
            ),
            (
                "E-VM-DYN-TYPE",
                "runtime_fault",
                "execute",
                "dynamic runtime type or key/attribute error",
                "a dynamic value operation, unbox, indexing, or call received an incompatible runtime value",
                ALL_PROFILES,
                "inspect",
                "dyn",
            ),
            (
                "E-VM-UNCAUGHT-EXCEPTION",
                "runtime_fault",
                "execute",
                "uncaught exception unwound past program entry",
                "a thrown exception propagated through all call frames without matching any exception handler",
                ALL_PROFILES,
                "inspect",
                "exception",
            ),
            (
                "E-VM-DOUBLE-THROW",
                "runtime_fault",
                "execute",
                "exception thrown during active stack-unwind cleanup/destructor",
                "throwing a second uncaught exception while executing a scope destructor or Drop cleanup during stack unwinding terminates execution",
                ALL_PROFILES,
                "inspect",
                "exception",
            ),
            (
                "E-VM-TRY-UNDERFLOW",
                "runtime_fault",
                "execute",
                "exception handler stack underflow on TryPop",
                "TryPop was executed when no TryPush handler was active in the current frame",
                ALL_PROFILES,
                "inspect",
                "exception",
            ),
            (
                "E-VM-EXCEPTION-TYPE",
                "runtime_fault",
                "execute",
                "invalid or mismatched active exception state on CatchValue/RethrowAt",
                "CatchValue and RethrowAt require a live caught exception with matching TypeId",
                ALL_PROFILES,
                "inspect",
                "exception",
            ),
            (
                "E-VM-REFCELL-BORROW",
                "runtime_fault",
                "execute",
                "runtime RefCell borrow rule violation",
                "RefCell cannot be mutably borrowed while any borrow is active, nor immutably borrowed while mutably borrowed",
                ALL_PROFILES,
                "inspect",
                "refcell",
            ),
            // Modules & Linker (0.3)
            (
                "E-MOD-DECODE",
                "artifact_invalid",
                "link",
                "failed to decode `.utmod` / `.utlib` artifact",
                "module and library archives must be valid JSON conforming to the utiny.mod.v1 / utiny.lib.v1 schema",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-MOD-DIGEST",
                "artifact_invalid",
                "link",
                "module artifact digest mismatch",
                "each `.utmod` / `.utlib` digest must match the canonical SHA-256 of its contents",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-MOD-FORMAT",
                "artifact_invalid",
                "link",
                "unsupported `.utmod` or `.utlib` format version",
                "module artifacts must declare a supported format identifier",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-LINK-DUPLICATE-SYMBOL",
                "user_source",
                "link",
                "duplicate exported symbol across linked modules",
                "external symbols must have at most one strong definition across all linked modules",
                ALL_PROFILES,
                "query_graph",
                "symbols",
            ),
            (
                "E-LINK-ENTRY",
                "user_source",
                "link",
                "missing or invalid entry point during linking",
                "linked executables must export the required entry symbol (`main`) with a valid signature",
                ALL_PROFILES,
                "inspect",
                "entry",
            ),
            (
                "E-LINK-SIGNATURE-MISMATCH",
                "user_source",
                "link",
                "imported symbol signature mismatches export",
                "an imported function or global must match the canonical type signature of its exporting module",
                ALL_PROFILES,
                "inspect",
                "declaration",
            ),
            (
                "E-LINK-UNRESOLVED-SYMBOL",
                "user_source",
                "link",
                "imported external symbol has no definition",
                "every imported external symbol must be satisfied by a workspace module or virtual stdlib archive",
                ALL_PROFILES,
                "query_graph",
                "modules",
            ),
            // Input / Manifest / Target / Limits
            (
                "E-INPUT-UNSTABLE",
                "project_config",
                "project_input",
                "source file mutated during snapshot capture",
                "source inputs must remain stable during deterministic snapshot capture",
                ALL_PROFILES,
                "check",
                "new_snapshot",
            ),
            (
                "E-INPUT-UTF8",
                "project_config",
                "project_input",
                "source file contains invalid UTF-8 bytes",
                "all source and header files must be encoded as valid UTF-8",
                ALL_PROFILES,
                "inspect",
                "encoding",
            ),
            (
                "E-LOCAL-SLOT-LIMIT",
                "compiler_limitation",
                "lower",
                "function exceeds target 1024 local-slot limit",
                "each compiled function may use at most 1024 local slots including compiler temporaries",
                ALL_PROFILES,
                "capabilities",
                "limits",
            ),
            (
                "E-MANIFEST-DECODE",
                "project_config",
                "project_input",
                "project manifest JSON failed to parse",
                "project manifests must be valid JSON conforming to the UTiny manifest schema",
                ALL_PROFILES,
                "project.inspect",
                "manifest",
            ),
            (
                "E-MANIFEST-ENCODE",
                "internal_error",
                "project_input",
                "project manifest encoding failed",
                "manifest metadata must serialize deterministically",
                ALL_PROFILES,
                "project.inspect",
                "manifest",
            ),
            (
                "E-MANIFEST-READ",
                "project_config",
                "project_input",
                "project manifest file could not be read",
                "the path passed to --manifest must point to an existing readable file",
                ALL_PROFILES,
                "inspect",
                "manifest_path",
            ),
            (
                "E-TARGET-PROFILE-MISMATCH",
                "project_config",
                "project_input",
                "target incompatible with language profile",
                "0.1 profiles require `utiny-vm32-v1`; 0.2/0.3/SPI v2 profiles require `utiny-vm64-v2`",
                ALL_PROFILES,
                "capabilities",
                "targets",
            ),
            (
                "E-TARGET-UNSUPPORTED",
                "project_config",
                "project_input",
                "unsupported compilation target",
                "target must be one of the supported deterministic VM targets (`utiny-vm32-v1`, `utiny-vm64-v2`)",
                ALL_PROFILES,
                "capabilities",
                "targets",
            ),
            (
                "E-UNSUPPORTED-FEATURE",
                "unsupported_feature",
                "parse",
                "construct is outside the active language profile",
                "use a language profile that supports the construct or rewrite using constructs inside the active profile",
                ALL_PROFILES,
                "capabilities",
                "language_profile",
            ),
            // SPI
            (
                "E-SPI-DUPLICATE-PROFILE",
                "project_config",
                "project_input",
                "duplicate language profile registered in SPI",
                "each `LanguageFrontend` registered in `FrontendRegistry` must declare a unique `profile` identifier",
                ALL_PROFILES,
                "inspect",
                "language_profiles",
            ),
            (
                "E-SPI-MODE",
                "compiler_limitation",
                "project_input",
                "frontend does not support requested compilation mode",
                "verify `ProfileDescriptor` capabilities before invoking workspace or modular compilation modes",
                ALL_PROFILES,
                "capabilities",
                "language_profile",
            ),
        ],
    );

    // 7. Project configuration family
    register_uniform_family(
        &mut reg,
        RuleMeta {
            category: "project_config",
            stage: "project_input",
            profiles: ALL_PROFILES,
            action_kind: "project.inspect",
            action_target: "manifest",
        },
        &[
            (
                "E-PROJECT-DISCOVERY",
                "automatic workspace discovery failed",
                "auto-discovery requires a valid `go.mod`, `compile_commands.json`, or discoverable source layout",
            ),
            (
                "E-PROJECT-DUPLICATE-FILE",
                "duplicate logical file listed in manifest",
                "each logical source path may appear at most once in a project manifest",
            ),
            (
                "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
                "two manifest entries resolve to the same physical file",
                "manifest entries must not alias the same canonical file via symlinks or relative paths",
            ),
            (
                "E-PROJECT-EMPTY-MANIFEST",
                "project manifest declares no source files",
                "a manifest must list at least one source file or module",
            ),
            (
                "E-PROJECT-FILE-REALPATH",
                "failed to canonicalize listed source file path",
                "every listed source file must have a resolvable canonical path under the project root",
            ),
            (
                "E-PROJECT-INVALID-PATH",
                "invalid relative path in project manifest",
                "manifest file paths must be clean relative paths without absolute prefixes or `..` traversal",
            ),
            (
                "E-PROJECT-MANIFEST",
                "invalid workspace manifest configuration",
                "workspace manifest fields (`modules`, `include_dirs`, `defines`, `stdlib`) must be well-formed for the profile",
            ),
            (
                "E-PROJECT-MISSING-FILE",
                "source file listed in manifest does not exist",
                "every file listed in the manifest must exist on disk at capture time",
            ),
            (
                "E-PROJECT-MODULE-DUP",
                "duplicate module ID declared in workspace manifest",
                "each module in a workspace manifest must have a unique `module_id`",
            ),
            (
                "E-PROJECT-NONREGULAR-FILE",
                "manifest entry is a directory or non-regular file",
                "only regular files may be captured as project inputs",
            ),
            (
                "E-PROJECT-PATH-ESCAPE",
                "source file resolves outside project root",
                "all project source and header files must reside within the canonical project root",
            ),
            (
                "E-PROJECT-READ-FILE",
                "failed to read listed source file bytes",
                "all listed source files must be readable during snapshot capture",
            ),
            (
                "E-PROJECT-ROOT",
                "project root directory does not exist",
                "the project root directory must exist and be accessible",
            ),
            (
                "E-PROJECT-UNKNOWN-PROFILE",
                "unrecognized language_profile in manifest or query",
                "language_profile must match a built-in or SPI-registered profile ID",
            ),
        ],
    );

    // 8. IR v1 & v2 verifier family
    register_uniform_family(
        &mut reg,
        RuleMeta {
            category: "ir_invalid",
            stage: "ir_verify",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "ir",
        },
        &[
            (
                "E-IR-AGGREGATE-SIZE",
                "by-value aggregate exceeds 65536-byte limit",
                "by-value structs, unions, and fixed arrays in IR v2 must not exceed 65536 bytes",
            ),
            (
                "E-IR-BITFIELD",
                "invalid bitfield layout metadata in IR v2",
                "IR bitfield widths and offsets must fit inside their backing integer storage unit",
            ),
            (
                "E-IR-CALL",
                "IR call references unknown function or mismatched signature",
                "every IR call instruction must target a defined function with matching parameter and return types",
            ),
            (
                "E-IR-CAST",
                "illegal IR v2 cast or conversion instruction",
                "IR cast operands and destination types must form a valid verified conversion pair",
            ),
            (
                "E-IR-CHAN-DIR",
                "channel operation violates IR channel direction",
                "IR channel operations must respect send-only, receive-only, or bidirectional channel types",
            ),
            (
                "E-IR-DIGEST",
                "IR module or type-table digest mismatch",
                "verified IR digests must equal the SHA-256 of their canonical representation",
            ),
            (
                "E-IR-ENTRY",
                "IR entry function name is missing or not found",
                "an executable IR program must designate an existing entry function",
            ),
            (
                "E-IR-ENTRY-BLOCK",
                "IR function is missing its entry basic block",
                "every IR function must contain a valid entry block",
            ),
            (
                "E-IR-ENTRY-SIGNATURE",
                "IR entry function signature violates profile entry policy",
                "the entry function signature must satisfy the profile's EntrySignaturePolicy",
            ),
            (
                "E-IR-FIELD",
                "IR aggregate field index out of bounds or invalid",
                "field load/store instructions must reference a valid field index in the target struct or union type",
            ),
            (
                "E-IR-FLEX-ARRAY",
                "invalid flexible array member in IR v2 struct",
                "a flexible array member must be the final field of a struct with at least one prior named field",
            ),
            (
                "E-IR-FUNCTIONS",
                "duplicate or empty function table in IR program",
                "IR function names must be unique and non-empty",
            ),
            (
                "E-IR-ITABLE",
                "invalid interface dispatch table entry in IR v2",
                "all interface itable method slots must reference valid defined functions with compatible signatures",
            ),
            (
                "E-IR-JUMP",
                "IR jump targets an invalid basic block",
                "all branch and jump targets must refer to valid basic block indices in the same function",
            ),
            (
                "E-IR-LOCAL",
                "IR instruction references out-of-bounds local slot",
                "local slot indices must lie within the declared local table of the function",
            ),
            (
                "E-IR-MAP-KEY",
                "IR v2 map key type is not comparable",
                "map key types in IR v2 must satisfy deterministic comparability constraints",
            ),
            (
                "E-IR-NO-ENTRY",
                "IR program defines no entry point",
                "executable IR programs must specify a non-empty entry function",
            ),
            (
                "E-IR-OVERFLOW",
                "IR overflow policy violates profile rules",
                "checked vs wrapping arithmetic opcodes must match the language profile's overflow contract",
            ),
            (
                "E-IR-PARAMETERS",
                "IR function parameter count exceeds local slots",
                "a function's parameter slots must form a valid prefix of its local table",
            ),
            (
                "E-IR-PROFILE",
                "IR language profile unsupported or mismatched",
                "IR verification requires a registered profile compatible with the IR version",
            ),
            (
                "E-IR-PTR-ARITH",
                "invalid pointer arithmetic instruction in IR v2",
                "pointer arithmetic requires a typed pointer operand to a sized element type",
            ),
            (
                "E-IR-SHAPE",
                "IR operand stack height or block join mismatch",
                "every basic block join point and terminator must maintain a consistent verified stack shape",
            ),
            (
                "E-IR-SOURCE-SPAN",
                "fault-capable IR instruction has invalid source span",
                "trapping IR instructions must attach well-formed source spans (`start <= end`, non-empty file)",
            ),
            (
                "E-IR-TARGET",
                "IR target identifier is unsupported",
                "IR v1 targets `utiny-vm32-v1` and IR v2 targets `utiny-vm64-v2`",
            ),
            (
                "E-IR-TYPE",
                "IR instruction operand type mismatch",
                "every IR instruction must receive stack operands matching its exact expected types",
            ),
            (
                "E-IR-TYPE-CYCLE",
                "illegal by-value recursive type cycle in IR v2",
                "recursive types must pass through an indirection (pointer, slice, map, chan, func, or interface)",
            ),
            (
                "E-IR-TYPE-DEPTH",
                "type nesting depth exceeds maximum limit (64)",
                "composite type nesting in IR v2 must not exceed 64 levels",
            ),
            (
                "E-IR-TYPE-ID",
                "IR references an out-of-bounds TypeId",
                "all TypeId handles must refer to valid entries in the program or module TypeTable",
            ),
            (
                "E-IR-UNINITIALIZED",
                "IR loads a local slot that is not definitely initialized",
                "profiles requiring definite initialization must write every local slot before reading it",
            ),
        ],
    );

    // 9. Type system family (0.2 / 0.3)
    register_general(
        &mut reg,
        &[
            (
                "E-TYPE-ARGUMENT",
                "user_source",
                "type_check",
                "call argument type mismatches parameter type",
                "argument types must exactly match parameter types in go1/0.2",
                GO1_C11_ARG_PROFILES,
                "inspect",
                "parameter",
            ),
            (
                "E-TYPE-ARRAY-BOUNDS",
                "user_source",
                "type_check",
                "constant array index out of bounds",
                "constant indices into fixed-size arrays must satisfy `0 <= index < length`",
                V2_ALL_PROFILES,
                "inspect",
                "index",
            ),
            (
                "E-TYPE-ARRAY-INIT",
                "user_source",
                "type_check",
                "invalid array or slice initializer",
                "array initializers must match the element type and stay within fixed array bounds",
                V2_ALL_PROFILES,
                "inspect",
                "initializer",
            ),
            (
                "E-TYPE-ARRAY-LENGTH",
                "user_source",
                "type_check",
                "invalid array length expression",
                "fixed array lengths must be non-negative compile-time integer constants within size limits",
                V2_ALL_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-ASSIGN",
                "user_source",
                "type_check",
                "incompatible types in assignment or initialization",
                "go1/0.2 requires exact type equality on assignment and performs no implicit numeric conversion",
                &["go1/0.2", "go1/0.3", "c11/0.2", "c11/0.3"],
                "capabilities",
                "type.conversion.go_explicit",
            ),
            (
                "E-TYPE-ATOMIC-INVALID",
                "user_source",
                "type_check",
                "invalid `_Atomic` qualifier in C11",
                "`_Atomic` may not be applied to array, function, or incomplete types in C11",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-BITFIELD",
                "user_source",
                "type_check",
                "invalid C11 bitfield declaration or address-of",
                "bitfields must have integer type, valid width within backing integer bits, and cannot have their address taken",
                C11_PROFILES,
                "inspect",
                "struct_field",
            ),
            (
                "E-TYPE-CALL",
                "user_source",
                "type_check",
                "attempted to call a non-function value",
                "call expressions require a function, method, or callable function value",
                GO1_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-CHAN-DIR",
                "user_source",
                "type_check",
                "channel operation violates direction constraint",
                "send (`ch <- v`) and `close(ch)` require send capability; receive (`<-ch`) requires receive capability",
                GO1_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-CONST-ASSIGN",
                "user_source",
                "type_check",
                "assignment to const-qualified lvalue",
                "objects declared `const` or accessed through pointers to `const` cannot be modified",
                V2_ALL_PROFILES,
                "inspect",
                "declaration",
            ),
            (
                "E-TYPE-CONST-OVERFLOW",
                "user_source",
                "type_check",
                "constant value overflows target type",
                "untyped and compile-time constants must be representable in the target numeric type",
                V2_ALL_PROFILES,
                "inspect",
                "constant",
            ),
            (
                "E-TYPE-CONVERSION",
                "user_source",
                "type_check",
                "invalid explicit type cast or conversion",
                "explicit conversions are only permitted between compatible type categories defined by the language profile",
                V2_ALL_PROFILES,
                "capabilities",
                "type.conversion.go_explicit",
            ),
            (
                "E-TYPE-EMPTY-STRUCT",
                "user_source",
                "type_check",
                "empty C11 struct or union definition",
                "ISO C11 requires struct and union definitions to declare at least one named member",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-ENUM",
                "user_source",
                "type_check",
                "invalid C11 enum definition or enumerator",
                "C11 enum definitions must be non-empty and enumerator values must be integer constant expressions",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-FLEX-ARRAY",
                "user_source",
                "type_check",
                "misplaced or invalid C11 flexible array member",
                "flexible array members (`T arr[]`) are only permitted as the last field of a struct with at least one prior member",
                C11_PROFILES,
                "inspect",
                "struct_field",
            ),
            (
                "E-TYPE-GENERIC-ARITY",
                "user_source",
                "type_check",
                "wrong number of generic type arguments",
                "generic instantiations must supply type arguments matching the declared type parameter count",
                GO1_PROFILES,
                "inspect",
                "declaration",
            ),
            (
                "E-TYPE-GENERIC-CONSTRAINT",
                "user_source",
                "type_check",
                "type argument violates generic constraint",
                "every generic type argument must satisfy its constraint (`any`, `comparable`, interface methods, or type-set union)",
                GO1_PROFILES,
                "inspect",
                "type_constraint",
            ),
            (
                "E-TYPE-GENERIC-INFER",
                "user_source",
                "type_check",
                "unable to infer generic type arguments",
                "when type arguments cannot be inferred unambiguously, provide explicit `[T1, T2]` type arguments",
                GO1_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-INCOMPLETE",
                "user_source",
                "type_check",
                "use of incomplete type where complete type is required",
                "objects, parameters, `sizeof`, and pointer arithmetic require a complete type definition",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-INDEX",
                "user_source",
                "type_check",
                "invalid index expression or non-indexable base",
                "indexing requires an array, pointer, slice, string, or map and an index of the appropriate type",
                V2_ALL_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-INTERFACE-MISSING-METHOD",
                "user_source",
                "type_check",
                "type does not implement required interface method",
                "a value satisfies an interface only if its method set implements every method with exact signature",
                GO1_PROFILES,
                "inspect",
                "interface",
            ),
            (
                "E-TYPE-MAP-KEY",
                "user_source",
                "type_check",
                "Go map key type is not comparable",
                "map keys must be comparable types (slices, maps, and functions are not comparable)",
                GO1_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-NOT-COMPARABLE",
                "user_source",
                "type_check",
                "equality comparison on non-comparable Go type",
                "`==` and `!=` cannot compare slices, maps, or functions except against `nil`",
                GO1_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-OPERATOR",
                "user_source",
                "type_check",
                "operator operands have incompatible types",
                "unary, binary, and condition operators require operands satisfying the language profile's operator type rules",
                V2_ALL_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-PTR-ARITH",
                "user_source",
                "type_check",
                "disallowed pointer arithmetic",
                "Go forbids pointer arithmetic; C11 allows pointer arithmetic only on pointers to complete object types",
                V2_ALL_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-QUALIFIER-DISCARD",
                "user_source",
                "type_check",
                "implicit pointer conversion discards qualifier",
                "C11 pointer assignment and calls must not implicitly drop `const` or `volatile` qualifiers from pointee types",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-RANGE",
                "user_source",
                "type_check",
                "invalid `for ... range` target or variables in Go1",
                "`for range` requires an array, slice, string, map, channel, or integer with compatible iteration variables",
                GO1_PROFILES,
                "inspect",
                "statement",
            ),
            (
                "E-TYPE-RECEIVER",
                "user_source",
                "type_check",
                "invalid Go method receiver type",
                "method receivers must be a defined local type `T` or pointer `*T`",
                GO1_PROFILES,
                "inspect",
                "declaration",
            ),
            (
                "E-TYPE-RESTRICT-NON-PTR",
                "user_source",
                "type_check",
                "`restrict` applied to non-pointer type in C11",
                "ISO C11 allows `restrict` only on object pointer types",
                C11_PROFILES,
                "inspect",
                "type",
            ),
            (
                "E-TYPE-RETURN",
                "user_source",
                "type_check",
                "return values mismatch function signature",
                "returned values must match the function's declared return type(s) and arity",
                V2_ALL_PROFILES,
                "inspect",
                "return_paths",
            ),
            (
                "E-TYPE-STRUCT-FIELD",
                "user_source",
                "type_check",
                "duplicate or invalid field in C11 struct or union",
                "struct and union field names must be unique and have complete non-function types",
                C11_PROFILES,
                "inspect",
                "struct_field",
            ),
            (
                "E-TYPE-STRUCT-INIT",
                "user_source",
                "type_check",
                "invalid struct composite literal or initializer",
                "struct initializers must use consistent keyed or positional fields with compatible field types",
                V2_ALL_PROFILES,
                "inspect",
                "initializer",
            ),
            (
                "E-TYPE-TYPE-ASSERT",
                "user_source",
                "type_check",
                "invalid Go type assertion or type switch operand",
                "type assertions `x.(T)` require `x` to have an interface type",
                GO1_PROFILES,
                "inspect",
                "expression",
            ),
            (
                "E-TYPE-UNION-INIT",
                "user_source",
                "type_check",
                "invalid C11 union initializer",
                "a C11 union initializer may initialize at most one member with a compatible value",
                C11_PROFILES,
                "inspect",
                "initializer",
            ),
            (
                "E-TYPE-UNKNOWN-FIELD",
                "user_source",
                "type_check",
                "selected field does not exist on struct or union",
                "field access (`.` or `->`) must name a declared or promoted field of the aggregate type",
                V2_ALL_PROFILES,
                "inspect",
                "struct_field",
            ),
            (
                "E-TYPE-UNKNOWN-METHOD",
                "user_source",
                "type_check",
                "method does not exist in receiver method set",
                "method calls require a method declared on or promoted to the receiver's method set",
                GO1_PROFILES,
                "inspect",
                "declaration",
            ),
        ],
    );

    // 10. VM32 & VM64 runtime faults
    register_uniform_family(
        &mut reg,
        RuleMeta {
            category: "runtime_fault",
            stage: "runtime",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "runtime",
        },
        &[
            (
                "E-VM-ARGUMENTS",
                "VM invocation received wrong arguments",
                "VM entry invocation arguments must match the entry function signature",
            ),
            (
                "E-VM-ARRAY-BOUNDS",
                "runtime array index out of bounds",
                "array indexing at runtime must satisfy `0 <= index < len`",
            ),
            (
                "E-VM-BUDGET",
                "VM execution exceeded instruction step budget",
                "execution halts deterministically when `--max-steps` is exhausted; check for infinite loops or increase budget",
            ),
            (
                "E-VM-CHAN-CAP",
                "invalid channel capacity in `make(chan T, cap)`",
                "channel capacity must be non-negative and within deterministic VM limits",
            ),
            (
                "E-VM-CLOSE-CLOSED-CHAN",
                "attempted to close an already closed channel",
                "closing a channel more than once causes a deterministic runtime fault",
            ),
            (
                "E-VM-CLOSE-NIL-CHAN",
                "attempted to close a nil channel",
                "`close` requires an initialized non-nil channel",
            ),
            (
                "E-VM-CONST-WRITE",
                "runtime write to immutable/const allocation",
                "memory allocated as read-only or const cannot be mutated at runtime",
            ),
            (
                "E-VM-DANGLING-PTR",
                "dereference of freed or out-of-scope allocation",
                "pointers may only dereference live allocations",
            ),
            (
                "E-VM-DEADLOCK",
                "all goroutines are blocked — deterministic deadlock",
                "when every active goroutine is blocked on channels and `main` has not returned, the scheduler traps with E-VM-DEADLOCK",
            ),
            (
                "E-VM-DIVIDE-BY-ZERO",
                "runtime integer division or remainder by zero",
                "guard integer `/` and `%` divisors against zero before executing the division",
            ),
            (
                "E-VM-DOUBLE-FREE",
                "attempted double free or invalid heap handle",
                "each dynamic allocation may be freed at most once",
            ),
            (
                "E-VM-FLOAT-TO-INT",
                "undefined C11 float-to-integer conversion",
                "C11 float-to-integer conversions trap when the value is NaN, infinite, or outside target integer bounds",
            ),
            (
                "E-VM-FRAME-BUDGET",
                "VM call stack exceeded `--max-frames` limit",
                "recursion depth must stay within `--max-frames` to prevent unbounded call stacks",
            ),
            (
                "E-VM-FUNCTION",
                "VM could not resolve target function",
                "VM calls must target a verified function present in the loaded artifact",
            ),
            (
                "E-VM-GOROUTINE-BUDGET",
                "goroutine spawn limit exceeded",
                "concurrent goroutines in `utiny-vm64-v2` are bounded by the deterministic goroutine budget",
            ),
            (
                "E-VM-MEMORY-BUDGET",
                "VM deterministic heap memory budget exceeded",
                "total live VM allocations must remain within the deterministic memory budget",
            ),
            (
                "E-VM-NEGATIVE-SHIFT",
                "bit shift by a negative shift count",
                "shift counts must be non-negative at runtime",
            ),
            (
                "E-VM-NIL-INTERFACE",
                "method call or dereference on a nil interface",
                "verify that an interface value holds a concrete value before invoking methods on it",
            ),
            (
                "E-VM-NIL-MAP-WRITE",
                "assignment to entry in a nil Go map",
                "initialize maps with `make(map[K]V)` or a map literal before writing keys",
            ),
            (
                "E-VM-NULL-CALL",
                "attempted call through null or nil function pointer",
                "check function pointers and closure values for non-null before calling",
            ),
            (
                "E-VM-NULL-DEREF",
                "dereference of a null or nil pointer",
                "guard pointers against null/nil before loading or storing through them",
            ),
            (
                "E-VM-OUTPUT-BUDGET",
                "deterministic stdout/stderr output buffer exceeded",
                "captured program stdout/stderr must remain within the deterministic output buffer limit",
            ),
            (
                "E-VM-OVERFLOW",
                "checked signed integer arithmetic overflow",
                "C0 and C11 signed integer overflow traps deterministically at the arithmetic operator",
            ),
            (
                "E-VM-PTR-ALIGN",
                "misaligned pointer memory access",
                "pointer loads and stores must respect the natural alignment of the target type",
            ),
            (
                "E-VM-PTR-BOUNDS",
                "pointer access out of allocation bounds",
                "pointer dereferences must lie completely within the backing allocation's byte range",
            ),
            (
                "E-VM-PTR-PROVENANCE",
                "pointer comparison or subtraction across distinct allocations",
                "pointer subtraction and ordered pointer comparisons require pointers derived from the same allocation",
            ),
            (
                "E-VM-SEND-CLOSED-CHAN",
                "attempted send on a closed channel",
                "sending to a closed channel traps deterministically at runtime",
            ),
            (
                "E-VM-SHIFT-OVERFLOW",
                "C11 shift count equals or exceeds operand bit width",
                "C11 shift amounts must be strictly less than the bit width of the promoted left operand",
            ),
            (
                "E-VM-SLICE-BOUNDS",
                "runtime slice index or subslice range out of bounds",
                "slice indices must satisfy `0 <= i < len(s)` and subslices must satisfy `0 <= low <= high <= cap(s)`",
            ),
            (
                "E-VM-SLICE-CAP",
                "invalid slice length or capacity in `make`",
                "`make([]T, len, cap)` requires `0 <= len <= cap` within VM limits",
            ),
            (
                "E-VM-STRING-BOUNDS",
                "runtime string byte index or slice out of bounds",
                "string indexing and slicing must remain within `0..=len(s)`",
            ),
            (
                "E-VM-TYPE-ASSERT",
                "failed unchecked Go interface type assertion",
                "use the comma-ok form `v, ok := x.(T)` when the dynamic interface type is not guaranteed",
            ),
        ],
    );

    // 11. Worked examples for common rules
    reg.register(ExplainRule {
        explain_id: "syntax.return_semicolon".to_owned(),
        code: "E-C0-SYNTAX".to_owned(),
        category: "user_source".to_owned(),
        stage: "parse".to_owned(),
        summary: "missing semicolon at the end of a C0 return statement".to_owned(),
        rule: "C0 requires a semicolon at the end of a return statement".to_owned(),
        applicable_profiles: vec!["c0-safe/0.1".to_owned()],
        examples: vec![ExplainExample {
            bad: "int answer(void) { return 6 }".to_owned(),
            good: "int answer(void) { return 6; }".to_owned(),
            note: None,
        }],
    });

    reg.register(ExplainRule {
        explain_id: "type.argument".to_owned(),
        code: "E-GO0-TYPE".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "argument type does not match declared parameter type".to_owned(),
        rule: "argument types must match the parameter type".to_owned(),
        applicable_profiles: vec!["go0/0.1".to_owned(), "c0-safe/0.1".to_owned()],
        examples: vec![ExplainExample {
            bad: "take(true)".to_owned(),
            good: "take(1)".to_owned(),
            note: None,
        }],
    });

    reg.register(ExplainRule {
        explain_id: "E-C0-DECLARATION".to_owned(),
        code: "E-C0-DECLARATION".to_owned(),
        category: "user_source".to_owned(),
        stage: "bind".to_owned(),
        summary: "undeclared or duplicate C0 symbol".to_owned(),
        rule: "a function call must use a declaration visible in the current translation unit"
            .to_owned(),
        applicable_profiles: vec!["c0-safe/0.1".to_owned()],
        examples: vec![ExplainExample {
            bad: "int main(void) { return answer(); }".to_owned(),
            good: "int answer(void); int main(void) { return answer(); }".to_owned(),
            note: None,
        }],
    });

    reg.register(ExplainRule {
        explain_id: "E-TYPE-ASSIGN".to_owned(),
        code: "E-TYPE-ASSIGN".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "incompatible types in assignment or variable initialization".to_owned(),
        rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
        applicable_profiles: vec![
            "go1/0.2".to_owned(),
            "go1/0.3".to_owned(),
            "c11/0.2".to_owned(),
            "c11/0.3".to_owned(),
        ],
        examples: vec![ExplainExample {
            bad: "var a int32 = 1; var b float32 = a".to_owned(),
            good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
            note: Some("use an explicit conversion T(x) between Go numeric types".to_owned()),
        }],
    });

    reg.register(ExplainRule {
        explain_id: "type.conversion.go_explicit".to_owned(),
        code: "E-TYPE-CONVERSION".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "explicit Go numeric and complex conversion rules".to_owned(),
        rule: "explicit Go conversions T(x) are supported between numeric types and complex widths; bool cannot convert to numeric".to_owned(),
        applicable_profiles: vec!["go1/0.2".to_owned(), "go1/0.3".to_owned()],
        examples: vec![ExplainExample {
            bad: "var x float32 = a".to_owned(),
            good: "var x float32 = float32(a)".to_owned(),
            note: None,
        }],
    });

    // 11b. Strict static check rules (SPEC-CHECK-001, M2) with authoritative examples
    type StrictCheckRuleSpec = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
    );
    let strict_check_rules: &[StrictCheckRuleSpec] = &[
        (
            "E-CHECK-MISSING-RETURN",
            "type_check",
            "not all control paths return a value",
            "every reachable control-flow path in a non-void function must terminate with a return statement",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "int sign(int x) { if (x > 0) return 1; }",
            "int sign(int x) { if (x > 0) return 1; return 0; }",
        ),
        (
            "E-CHECK-UNINIT-READ",
            "type_check",
            "use of possibly uninitialized local variable",
            "a local variable must be definitely initialized on all incoming control-flow paths before it is read",
            &["c11/0.2", "c11/0.3", "minilang/0.1"],
            "int f(int c) { int x; if (c) { x = 1; } return x; }",
            "int f(int c) { int x = 0; if (c) { x = 1; } return x; }",
        ),
        (
            "W-UNREACHABLE-CODE",
            "type_check",
            "unreachable statement after terminating control flow",
            "statements following an unconditional `return`, `break`, `continue`, or `goto` can never execute",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "int f(void) { return 1; int dead = 2; return dead; }",
            "int f(void) { return 1; }",
        ),
        (
            "W-CONST-CONDITION",
            "type_check",
            "constant condition in branch or loop",
            "conditional expressions that always evaluate to true or false indicate dead branches (idiomatic `while (1)` / `for (;;)` loops are exempt)",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "if (0) { do_work(); }",
            "if (enabled) { do_work(); }",
        ),
        (
            "E-GO1-UNUSED-LOCAL",
            "type_check",
            "declared local variable is never used",
            "Go prohibits declaring local variables that are never read; remove the variable or assign to `_`",
            &["go1/0.2", "go1/0.3"],
            "func main() { x := 42 }",
            "func main() { x := 42; _ = x }",
        ),
        (
            "E-GO1-UNUSED-IMPORT",
            "import",
            "imported package is never used",
            "Go prohibits importing packages that are never referenced; remove the import or use a blank import `_`",
            &["go1/0.3"],
            "import \"math\"\nfunc main() {}",
            "import _ \"math\"\nfunc main() {}",
        ),
        (
            "W-UNUSED-LOCAL",
            "type_check",
            "unused local variable",
            "a declared local variable is never read; remove it, prefix with `_`, or suppress with `(void)x;` in C11",
            &["c11/0.2", "c11/0.3", "minilang/0.1"],
            "int f(void) { int dead = 1; return 0; }",
            "int f(void) { return 0; }",
        ),
        (
            "W-UNUSED-PARAM",
            "type_check",
            "unused function parameter",
            "a function parameter is never referenced in the function body; prefix with `_` or cast `(void)p;` in C11",
            &["c11/0.2", "c11/0.3", "minilang/0.1"],
            "int f(int x, int unused) { return x; }",
            "int f(int x, int _unused) { return x; }",
        ),
        (
            "W-WRITE-ONLY-LOCAL",
            "type_check",
            "local variable is written but never read",
            "a local variable receives assignments whose stored value is never subsequently read",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "int f(void) { int w = 1; w = 2; return 0; }",
            "int f(void) { int w = 1; w = 2; return w; }",
        ),
        (
            "W-UNUSED-INCLUDE",
            "preprocess",
            "unused `#include` header directive",
            "an included user header contributes no referenced symbols, types, or macros to the translation unit",
            &["c11/0.3"],
            "#include \"unused.h\"\nint main(void) { return 0; }",
            "int main(void) { return 0; }",
        ),
        (
            "W-C11-IMPLICIT-NARROWING",
            "type_check",
            "implicit narrowing conversion may truncate or lose precision",
            "implicitly converting a wider integer or floating-point value to a narrower integer type may silently discard bits; add an explicit cast",
            &["c11/0.2", "c11/0.3"],
            "int narrow(long big) { int x = big; return x; }",
            "int narrow(long big) { int x = (int)big; return x; }",
        ),
        (
            "W-C11-SIGN-COMPARE",
            "type_check",
            "comparison between signed and unsigned integer types",
            "comparing signed and unsigned integers triggers C usual arithmetic conversions that can turn negative values into large positive values",
            &["c11/0.2", "c11/0.3"],
            "int cmp(int s, unsigned int u) { return s < u; }",
            "int cmp(int s, unsigned int u) { return s < 0 || (unsigned int)s < u; }",
        ),
        (
            "E-CHECK-CONST-OVERFLOW",
            "type_check",
            "compile-time constant expression overflows target type",
            "a compile-time integer constant operation overflows or exceeds the representable range of the target integer type",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "var x int8 = 300",
            "var x int16 = 300",
        ),
        (
            "W-C11-SWITCH-DEFAULT",
            "type_check",
            "`switch` statement lacks a `default` branch",
            "include a `default:` branch in C11 `switch` statements to handle unexpected values explicitly (exhaustive enum switches are exempt)",
            &["c11/0.2", "c11/0.3"],
            "switch (x) { case 1: return 1; }",
            "switch (x) { case 1: return 1; default: return 0; }",
        ),
        (
            "W-C11-SWITCH-FALLTHROUGH",
            "type_check",
            "implicit fallthrough between non-empty `switch` cases",
            "terminate non-empty `case` blocks with `break`, `return`, `continue`, or `goto`, or mark intentional fallthrough with `/* fallthrough */`",
            &["c11/0.2", "c11/0.3"],
            "switch (x) { case 1: y = 1; case 2: y = 2; break; default: break; }",
            "switch (x) { case 1: y = 1; break; case 2: y = 2; break; default: break; }",
        ),
        (
            "E-TYPE-INTERFACE-IMPL",
            "type_check",
            "concrete type does not satisfy interface requirements",
            "a Go type implements an interface only if its method set includes every required method with matching parameter and return types",
            &["go1/0.2", "go1/0.3"],
            "type Speaker interface { Speak() string }\ntype Dog struct{}\nvar s Speaker = Dog{}",
            "type Speaker interface { Speak() string }\ntype Dog struct{}\nfunc (Dog) Speak() string { return \"woof\" }\nvar s Speaker = Dog{}",
        ),
        (
            "E-CHECK-ESCAPING-LOCAL",
            "type_check",
            "returning address of local stack variable",
            "returning a pointer to a non-static local variable or local array creates a dangling pointer once the stack frame exits",
            &["c11/0.2", "c11/0.3"],
            "int *bad(void) { int x = 1; return &x; }",
            "int *good(void) { static int x = 1; return &x; }",
        ),
        (
            "E-CHECK-NULL-DEREF",
            "type_check",
            "dereference of guaranteed null/nil pointer",
            "statically known null (`NULL`/`0`) or `nil` pointers cannot be dereferenced",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3"],
            "int *p = 0; int v = *p;",
            "int x = 1; int *p = &x; int v = *p;",
        ),
        (
            "E-CHECK-ARRAY-BOUNDS",
            "type_check",
            "constant array index out of bounds",
            "constant array indices must satisfy `0 <= index < length`",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3"],
            "int a[3] = {1, 2, 3}; int v = a[5];",
            "int a[3] = {1, 2, 3}; int v = a[2];",
        ),
        (
            "E-CHECK-DIV-ZERO",
            "type_check",
            "compile-time integer division or remainder by zero",
            "the right-hand divisor of integer `/` or `%` must not be constant zero",
            &["c11/0.2", "c11/0.3", "go1/0.2", "go1/0.3", "minilang/0.1"],
            "int x = 10 / 0;",
            "int x = 10 / 2;",
        ),
        (
            "E-TYPE-CONST-WRITE",
            "type_check",
            "cannot assign to `const`-qualified object",
            "objects declared `const` or accessed through pointers to `const` cannot be modified",
            &["c11/0.2", "c11/0.3"],
            "const int k = 1; k = 2;",
            "int k = 1; k = 2;",
        ),
        (
            "E-CHECK-CHAN-CLOSED-SEND",
            "type_check",
            "send on channel closed along the same control-flow path",
            "sending on a closed Go channel always traps at runtime; do not send after `close(ch)`",
            &["go1/0.2", "go1/0.3"],
            "ch := make(chan int, 1); close(ch); ch <- 1",
            "ch := make(chan int, 1); ch <- 1; close(ch)",
        ),
    ];
    for &(code, stage, summary, rule, profiles, bad, good) in strict_check_rules {
        reg.register(ExplainRule {
            explain_id: code.to_owned(),
            code: code.to_owned(),
            category: "user_source".to_owned(),
            stage: stage.to_owned(),
            summary: summary.to_owned(),
            rule: rule.to_owned(),
            applicable_profiles: profiles.iter().map(|p| (*p).to_owned()).collect(),
            examples: vec![ExplainExample {
                bad: bad.to_owned(),
                good: good.to_owned(),
                note: None,
            }],
        });
    }
    // Also attach worked examples to existing E-TYPE-QUALIFIER-DISCARD & E-TYPE-CHAN-DIR
    reg.register(ExplainRule {
        explain_id: "E-TYPE-QUALIFIER-DISCARD".to_owned(),
        code: "E-TYPE-QUALIFIER-DISCARD".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "implicit pointer conversion discards `const` or `volatile` qualifier".to_owned(),
        rule: "converting `const T *` to `T *` without an explicit cast discards pointee qualifiers and is forbidden".to_owned(),
        applicable_profiles: vec!["c11/0.2".to_owned(), "c11/0.3".to_owned()],
        examples: vec![ExplainExample {
            bad: "const int k = 1; int *p = &k;".to_owned(),
            good: "const int k = 1; const int *p = &k;".to_owned(),
            note: None,
        }],
    });
    reg.register(ExplainRule {
        explain_id: "E-TYPE-CHAN-DIR".to_owned(),
        code: "E-TYPE-CHAN-DIR".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "invalid operation on directional Go channel".to_owned(),
        rule: "receive is forbidden on `chan<- T` and send/close are forbidden on `<-chan T`"
            .to_owned(),
        applicable_profiles: vec!["go1/0.2".to_owned(), "go1/0.3".to_owned()],
        examples: vec![ExplainExample {
            bad: "func f(ch chan<- int) int { return <-ch }".to_owned(),
            good: "func f(ch <-chan int) int { return <-ch }".to_owned(),
            note: None,
        }],
    });

    // 12. Cross-profile constraint IDs
    let constraint_rules: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "type.call",
            "E-GO0-TYPE",
            "user_source",
            "type_check",
            "call arity and argument types must match callee",
            "every call argument must match the corresponding parameter type declared by the callee",
        ),
        (
            "decl.function",
            "E-C0-DECLARATION",
            "user_source",
            "bind",
            "called function must have a visible declaration",
            "a function must be declared or prototyped in scope before it is called",
        ),
        (
            "decl.parameter",
            "E-C0-CALL-TYPE",
            "user_source",
            "type_check",
            "call arguments must match parameter list",
            "argument count and types must match the declared function parameters",
        ),
        (
            "return.paths",
            "E-C0-RETURN",
            "user_source",
            "type_check",
            "all control-flow paths must return a value",
            "every reachable control-flow path in a value-returning function must end with a return statement",
        ),
        (
            "operator.conditions",
            "E-TYPE-OPERATOR",
            "user_source",
            "type_check",
            "branch and loop conditions must satisfy boolean rules",
            "conditional expressions in `if` and `for` statements must have valid condition type for the language profile",
        ),
        (
            "project.file_scope",
            "E-GO0-PACKAGE",
            "user_source",
            "bind",
            "files in a compilation unit must share package scope",
            "all files in a Go package unit must declare the same package name",
        ),
        (
            "entry.executable",
            "E-C0-ENTRY",
            "user_source",
            "bind",
            "executable builds require a valid main entry point",
            "building an executable artifact requires a valid `main` entry function matching the profile entry policy",
        ),
        (
            "stdlib.host_excluded",
            "E-IMPORT-EXTERNAL-UNSUPPORTED",
            "unsupported_feature",
            "import",
            "host-dependent stdlib packages are excluded",
            "host OS, filesystem, and network packages are excluded from deterministic virtual stdlib execution",
        ),
    ];
    for &(id, code, category, stage, summary, rule) in constraint_rules {
        reg.register(ExplainRule {
            explain_id: id.to_owned(),
            code: code.to_owned(),
            category: category.to_owned(),
            stage: stage.to_owned(),
            summary: summary.to_owned(),
            rule: rule.to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: Vec::new(),
        });
    }

    // 13. Legacy and internal constraint aliases
    for &(alias, target) in &[
        ("type.assign.exact", "E-TYPE-ASSIGN"),
        ("type.argument.exact", "E-TYPE-ARGUMENT"),
        ("target.local_slots", "E-LOCAL-SLOT-LIMIT"),
        ("go1/0.2.assign.exact-type", "E-TYPE-ASSIGN"),
        ("go1/0.2.return.exact-type", "E-TYPE-RETURN"),
        ("go1/0.2.operator.bool", "E-TYPE-OPERATOR"),
        ("go1/0.2.operator.exact-type", "E-TYPE-OPERATOR"),
        ("go1/0.2.conversion.explicit", "type.conversion.go_explicit"),
        ("go1/0.2.const.representable", "E-TYPE-CONST-OVERFLOW"),
        ("stmt.loop_control", "E-GO0-LOOP-CONTROL"),
        ("arith.divide", "E-GO0-DIV-ZERO"),
        ("type.materialize", "E-GO0-CONST-RANGE"),
        ("type.pointer", "E-UNSUPPORTED-FEATURE"),
        ("stmt.range", "E-UNSUPPORTED-FEATURE"),
    ] {
        reg.register_alias(alias, target);
    }

    reg
}
