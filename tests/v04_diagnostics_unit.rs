use std::collections::BTreeMap;

use serde_json::json;
use utiny_base::diagnostic::{
    Applicability, Diagnostic, DiagnosticLimits, DiagnosticSuggestion, RelatedSpan, SourceSpan,
};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
use utiny_driver::Session;
use utiny_driver::diagnostics::{core_explain_registry, enrich_diagnostic, enrich_diagnostics};

fn make_snapshot(profile: &str, target: &str, files: &[(&str, &str)]) -> Snapshot {
    let captured = files
        .iter()
        .map(|(path, content)| {
            let bytes = content.as_bytes().to_vec();
            let digest = digest_bytes(&bytes);
            CapturedFile {
                logical_path: (*path).to_owned(),
                bytes,
                digest,
            }
        })
        .collect();
    Snapshot::from_files(profile, target, captured).expect("snapshot builds cleanly")
}

fn file_map(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

// TEST-FB-BAG-01: Multi-error bag ordering, parallel merge determinism, dedup, and bounded truncation.
#[test]
fn test_fb_bag_01_ordering_merge_dedup_and_truncation() {
    let src_a = "package main\nfunc main() {\n\tvar x int = true\n\tvar y int = false\n}\n";
    let src_b = "package main\nfunc helper() {}\n";
    let files = file_map(&[("a.go", src_a), ("b.go", src_b)]);

    let make_diag = |code: &str, stage: &str, file: &str, start: usize, end: usize, msg: &str| {
        *Diagnostic::user_source_with_span(
            code,
            stage,
            msg,
            SourceSpan {
                file: file.to_owned(),
                start,
                end,
            },
            "fix the source error",
        )
    };

    let d_runtime = *Diagnostic::runtime_fault(
        "E-VM-DIVIDE-BY-ZERO",
        "division by zero",
        "guard divisor",
        Some(&SourceSpan {
            file: "a.go".to_owned(),
            start: 10,
            end: 12,
        }),
    );
    let d_type1 = make_diag("E-TYPE-ASSIGN", "type_check", "a.go", 40, 44, "mismatch 1");
    let d_type2 = make_diag("E-TYPE-ASSIGN", "type_check", "a.go", 58, 63, "mismatch 2");
    let d_bind = make_diag("E-GO1-BIND", "bind", "b.go", 13, 19, "undefined name");
    let d_parse = make_diag("E-GO1-SYNTAX", "parse", "a.go", 0, 7, "syntax error");
    let d_cfg = *Diagnostic::project_config("E-PROJECT-MANIFEST", "bad manifest", "fix manifest");

    let mut bag_fwd_1 = DiagnosticBag::with_max_diagnostics(3);
    bag_fwd_1.push(d_runtime.clone());
    bag_fwd_1.push(d_type2.clone());
    bag_fwd_1.push(d_parse.clone());

    let mut bag_fwd_2 = DiagnosticBag::with_max_diagnostics(3);
    bag_fwd_2.push(d_type1.clone());
    bag_fwd_2.push(d_bind.clone());
    bag_fwd_2.push(d_cfg.clone());
    bag_fwd_2.push(d_parse.clone());
    bag_fwd_1.merge(bag_fwd_2);
    let fin_fwd = bag_fwd_1.finalize(&files);

    let mut bag_rev_1 = DiagnosticBag::with_max_diagnostics(3);
    bag_rev_1.push(d_cfg);
    bag_rev_1.push(d_bind);
    bag_rev_1.push(d_type1);

    let mut bag_rev_2 = DiagnosticBag::with_max_diagnostics(3);
    bag_rev_2.push(d_parse);
    bag_rev_2.push(d_type2);
    bag_rev_2.push(d_runtime);
    bag_rev_1.merge(bag_rev_2);
    let fin_rev = bag_rev_1.finalize(&files);

    assert_eq!(fin_fwd.total_count, 6);
    assert_eq!(fin_fwd.diagnostics.len(), 3);
    assert!(fin_fwd.truncation.truncated);
    assert_eq!(fin_fwd.truncation.returned_count, 3);
    assert_eq!(fin_fwd.truncation.total_count, 6);
    assert_eq!(fin_fwd.truncation.max_diagnostics, 3);
    assert_eq!(
        fin_fwd.truncation.truncated_reason.as_deref(),
        Some("max_diagnostics")
    );

    let codes_fwd: Vec<&str> = fin_fwd
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    let codes_rev: Vec<&str> = fin_rev
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(
        codes_fwd,
        vec!["E-PROJECT-MANIFEST", "E-GO1-SYNTAX", "E-GO1-BIND"]
    );
    assert_eq!(codes_fwd, codes_rev);

    assert!(fin_fwd.diagnostics[1].location.is_some());
    assert_eq!(fin_fwd.diagnostics[1].location.as_ref().unwrap().line, 1);
    assert!(
        fin_fwd.diagnostics[1]
            .fingerprint
            .as_deref()
            .is_some_and(|fp| fp.starts_with("sha256:") && fp.len() == 71)
    );
    assert_eq!(
        fin_fwd.diagnostics[1].explain_id.as_deref(),
        Some("E-GO1-SYNTAX")
    );
}

// TEST-FB-CASCADE-01: Poisoned symbols suppress downstream cascades and attribute counts to root cause.
#[test]
fn test_fb_cascade_01_poison_symbol_and_cascade_suppression() {
    let src = "package main\nfunc main() {\n\tvar a int32 = 1\n\tvar x float32 = a\n\ty := x + 1.0\n\t_ = y\n}\n";
    let files = file_map(&[("main.go", src)]);

    let mut root = *Diagnostic::user_source_with_span(
        "E-TYPE-ASSIGN",
        "type_check",
        "expected float32, found int32",
        SourceSpan {
            file: "main.go".to_owned(),
            start: src.find("= a").unwrap() + 2,
            end: src.find("= a").unwrap() + 3,
        },
        "convert explicitly",
    );
    root.expected = Some(Box::new(json!("float32")));
    root.actual = Some(Box::new(json!("int32")));
    let root_fp = root.compute_fingerprint().0;

    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    bag.push(root);
    bag.poison_symbol("main::x", root_fp.clone());
    assert!(bag.is_poisoned("main::x"));
    assert_eq!(bag.poisoned_root("main::x"), Some(root_fp.as_str()));

    if bag.is_poisoned("main::x") {
        let root_ref = bag.poisoned_root("main::x").map(str::to_owned);
        bag.record_suppressed_cascade(root_ref.as_deref());
    }

    let mut worker_bag = DiagnosticBag::default();
    worker_bag.record_suppressed_cascade(Some(&root_fp));
    bag.merge(worker_bag);

    let finalized = bag.finalize(&files);
    assert_eq!(finalized.diagnostics.len(), 1);
    assert_eq!(finalized.suppressed_cascade_count, 2);
    assert_eq!(finalized.diagnostics[0].suppressed_cascade_count, Some(2));
}

// TEST-FB-FINGERPRINT-01: Fingerprint remains invariant across unrelated line/comment insertions.
#[test]
fn test_fb_fingerprint_01_invariant_across_unrelated_line_shifts() {
    let before =
        "package main\nfunc main() {\n\tvar a int32 = 1\n\tvar x float32 = a\n\t_ = x\n}\n";
    let after = "// comment 1\n// comment 2\n\n// comment 4\n// comment 5\npackage main\nfunc main() {\n\tvar a int32 = 1\n\tvar x float32 = a\n\t_ = x\n}\n";

    let snap_before = make_snapshot("go1/0.3", "native", &[("main.go", before)]);
    let snap_after = make_snapshot("go1/0.3", "native", &[("main.go", after)]);

    let build_diag = |src: &str| {
        let pos = src.find("= a").unwrap() + 2;
        let mut d = *Diagnostic::user_source_with_span(
            "E-TYPE-ASSIGN",
            "type_check",
            "expected float32, found int32",
            SourceSpan {
                file: "main.go".to_owned(),
                start: pos,
                end: pos + 1,
            },
            "convert explicitly",
        );
        d.anchor = Some("fn:main::var:x".to_owned());
        d.constraint_id = Some("go1/0.2.assign.exact-type".to_owned());
        d.expected = Some(Box::new(json!("float32")));
        d.actual = Some(Box::new(json!("int32")));
        d.related.push(RelatedSpan::new(
            "main.go",
            src.find("var a").unwrap() + 4,
            src.find("var a").unwrap() + 5,
            "variable 'a' declared here",
        ));
        d
    };

    let mut d_before = build_diag(before);
    let mut d_after = build_diag(after);
    enrich_diagnostic(&mut d_before, &snap_before, None);
    enrich_diagnostic(&mut d_after, &snap_after, None);

    assert!(d_after.primary.as_ref().unwrap().start > d_before.primary.as_ref().unwrap().start);
    assert_eq!(
        d_after.location.as_ref().unwrap().line,
        d_before.location.as_ref().unwrap().line + 5
    );
    assert_eq!(
        d_after.related[0].location.as_ref().unwrap().line,
        d_before.related[0].location.as_ref().unwrap().line + 5
    );
    assert_eq!(d_before.fingerprint, d_after.fingerprint);
    assert!(
        d_before
            .fingerprint
            .as_deref()
            .is_some_and(|fp| fp.starts_with("sha256:") && fp.len() == 71)
    );

    let mut d_different = build_diag(after);
    d_different.expected = Some(Box::new(json!("float64")));
    enrich_diagnostic(&mut d_different, &snap_after, None);
    assert_ne!(d_before.fingerprint, d_different.fingerprint);
}

// TEST-FB-EXPLAIN-ALL-01: 100% coverage of pure compiler error codes, legacy rules, constraint IDs, and SPI extension.
#[test]
fn test_fb_explain_all_01_full_registry_coverage_and_spi_extension() {
    let registry = core_explain_registry();

    let all_codes = [
        // Artifact (.utmod/.utlib)
        "E-ARTIFACT-SIZE",
        // C11 (0.2/0.3)
        "E-C11-CALL-TYPE",
        "E-C11-CONFLICT",
        "E-C11-DECLARATION",
        "E-C11-DUPLICATE-DEFINITION",
        "E-C11-DUPLICATE-PARAMETER",
        "E-C11-ENTRY",
        "E-C11-LOOP-CONTROL",
        "E-C11-LVALUE",
        "E-C11-RETURN",
        "E-C11-SIGNATURE",
        "E-C11-SYNTAX",
        "E-C11-TYPE",
        "E-C11-UNDEFINED-FUNCTION",
        // Driver / CLI
        "E-CLI-USAGE",
        "E-DEP-CYCLE",
        "E-DIAGNOSTIC-UNKNOWN",
        // Go1 (0.2/0.3)
        "E-GO1-BIND",
        "E-GO1-CALL-ARITY",
        "E-GO1-CONST",
        "E-GO1-DIV-ZERO",
        "E-GO1-ENTRY",
        "E-GO1-LOOP-CONTROL",
        "E-GO1-PACKAGE",
        "E-GO1-RETURN",
        "E-GO1-SYNTAX",
        "E-GO1-TYPE",
        // Imports / Preprocessor / Modules / Linker (0.3)
        "E-IMPORT-EXTERNAL-UNSUPPORTED",
        "E-IMPORT-NOT-FOUND",
        "E-IMPORT-STDLIB-UNSUPPORTED",
        "E-IMPORT-UNEXPORTED",
        "E-PP-BUDGET",
        "E-PP-DEPTH",
        "E-PP-DIRECTIVE",
        "E-PP-EXPR",
        "E-PP-INCLUDE-NOT-FOUND",
        "E-MOD-DECODE",
        "E-MOD-DIGEST",
        "E-MOD-FORMAT",
        "E-LINK-DUPLICATE-SYMBOL",
        "E-LINK-ENTRY",
        "E-LINK-SIGNATURE-MISMATCH",
        "E-LINK-UNRESOLVED-SYMBOL",
        // Project / Input / Manifest / Target / Limits
        "E-INPUT-UNSTABLE",
        "E-INPUT-UTF8",
        "E-LOCAL-SLOT-LIMIT",
        "E-MANIFEST-DECODE",
        "E-MANIFEST-ENCODE",
        "E-MANIFEST-READ",
        "E-PROJECT-DISCOVERY",
        "E-PROJECT-DUPLICATE-FILE",
        "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
        "E-PROJECT-EMPTY-MANIFEST",
        "E-PROJECT-FILE-REALPATH",
        "E-PROJECT-INVALID-PATH",
        "E-PROJECT-MANIFEST",
        "E-PROJECT-MISSING-FILE",
        "E-PROJECT-MODULE-DUP",
        "E-PROJECT-NONREGULAR-FILE",
        "E-PROJECT-PATH-ESCAPE",
        "E-PROJECT-READ-FILE",
        "E-PROJECT-ROOT",
        "E-PROJECT-UNKNOWN-PROFILE",
        "E-TARGET-PROFILE-MISMATCH",
        "E-TARGET-UNSUPPORTED",
        "E-UNSUPPORTED-FEATURE",
        // IR v1 & v2
        "E-IR-AGGREGATE-SIZE",
        "E-IR-BITFIELD",
        "E-IR-CALL",
        "E-IR-CAST",
        "E-IR-CHAN-DIR",
        "E-IR-DIGEST",
        "E-IR-ENTRY",
        "E-IR-ENTRY-BLOCK",
        "E-IR-ENTRY-SIGNATURE",
        "E-IR-FIELD",
        "E-IR-FLEX-ARRAY",
        "E-IR-FUNCTIONS",
        "E-IR-ITABLE",
        "E-IR-JUMP",
        "E-IR-LOCAL",
        "E-IR-MAP-KEY",
        "E-IR-NO-ENTRY",
        "E-IR-OVERFLOW",
        "E-IR-PARAMETERS",
        "E-IR-PROFILE",
        "E-IR-PTR-ARITH",
        "E-IR-SHAPE",
        "E-IR-SOURCE-SPAN",
        "E-IR-TARGET",
        "E-IR-TYPE",
        "E-IR-TYPE-CYCLE",
        "E-IR-TYPE-DEPTH",
        "E-IR-TYPE-ID",
        "E-IR-UNINITIALIZED",
        // Type System (0.2/0.3)
        "E-TYPE-ARGUMENT",
        "E-TYPE-ARRAY-BOUNDS",
        "E-TYPE-ARRAY-INIT",
        "E-TYPE-ARRAY-LENGTH",
        "E-TYPE-ASSIGN",
        "E-TYPE-ATOMIC-INVALID",
        "E-TYPE-BITFIELD",
        "E-TYPE-CALL",
        "E-TYPE-CHAN-DIR",
        "E-TYPE-CONST-ASSIGN",
        "E-TYPE-CONST-OVERFLOW",
        "E-TYPE-CONVERSION",
        "E-TYPE-EMPTY-STRUCT",
        "E-TYPE-ENUM",
        "E-TYPE-FLEX-ARRAY",
        "E-TYPE-GENERIC-ARITY",
        "E-TYPE-GENERIC-CONSTRAINT",
        "E-TYPE-GENERIC-INFER",
        "E-TYPE-INCOMPLETE",
        "E-TYPE-INDEX",
        "E-TYPE-INTERFACE-MISSING-METHOD",
        "E-TYPE-MAP-KEY",
        "E-TYPE-NOT-COMPARABLE",
        "E-TYPE-OPERATOR",
        "E-TYPE-PTR-ARITH",
        "E-TYPE-QUALIFIER-DISCARD",
        "E-TYPE-RANGE",
        "E-TYPE-RECEIVER",
        "E-TYPE-RESTRICT-NON-PTR",
        "E-TYPE-RETURN",
        "E-TYPE-STRUCT-FIELD",
        "E-TYPE-STRUCT-INIT",
        "E-TYPE-TYPE-ASSERT",
        "E-TYPE-UNION-INIT",
        "E-TYPE-UNKNOWN-FIELD",
        "E-TYPE-UNKNOWN-METHOD",
        // SPI
        "E-SPI-DUPLICATE-PROFILE",
        "E-SPI-MODE",
    ];

    for code in all_codes {
        let rule = registry
            .lookup(code, None)
            .unwrap_or_else(|| panic!("missing core explain rule for {code}"));
        assert_eq!(rule.explain_id, code);
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(
            !rule.category.trim().is_empty(),
            "empty category for {code}"
        );
        assert!(!rule.stage.trim().is_empty(), "empty stage for {code}");
    }

    let legacy_and_constraints = [
        "type.assign.exact",
        "type.argument.exact",
        "type.conversion.go_explicit",
        "type.call",
        "decl.function",
        "decl.parameter",
        "return.paths",
        "operator.conditions",
        "project.file_scope",
        "entry.executable",
        "target.local_slots",
        "stdlib.host_excluded",
    ];
    for id in legacy_and_constraints {
        let rule = registry
            .lookup(id, None)
            .unwrap_or_else(|| panic!("missing alias/constraint explain rule for {id}"));
        assert_eq!(rule.explain_id, id);
        assert!(!rule.rule.trim().is_empty(), "empty rule for {id}");
        assert!(!rule.summary.trim().is_empty(), "empty summary for {id}");
    }

    // Unknown ID returns None via Session::explain
    assert!(registry.lookup("E-NONEXISTENT-999", None).is_none());
    let session = Session::new();
    assert!(session.explain("E-NONEXISTENT-999", None).is_none());

    // Built-in rules resolve cleanly through Session::explain
    let rule = session
        .explain("E-CHECK-MISSING-RETURN", Some("c11/0.3"))
        .expect("explain rule registered");
    assert_eq!(rule.code, "E-CHECK-MISSING-RETURN");
    assert!(!rule.render_human().is_empty());

    // Direct ExplainRule rendering
    let spi_rule = ExplainRule {
        explain_id: "E-SYNTHETIC-TYPE".to_owned(),
        code: "E-SYNTHETIC-TYPE".to_owned(),
        category: "user_source".to_owned(),
        stage: "type_check".to_owned(),
        summary: "Synthetic expression type mismatch".to_owned(),
        rule: "Synthetic frontend requires explicit numeric conversions between i64 and f64"
            .to_owned(),
        applicable_profiles: vec!["synthetic/0.1".to_owned()],
        examples: vec![ExplainExample {
            bad: "let x: f64 = a;".to_owned(),
            good: "let x: f64 = f64(a);".to_owned(),
            note: Some("use explicit f64(...) conversion".to_owned()),
        }],
    };
    let rendered = spi_rule.render_human();
    assert!(rendered.contains("E-SYNTHETIC-TYPE"));
    assert!(rendered.contains("let x: f64 = f64(a);"));
}

// TEST-FB-SUGGEST-01: Concise single-span rustc-style suggestions & idempotency.
#[test]
fn test_fb_suggest_01_concise_suggestions_and_idempotency() {
    // 1. syntax.return_semicolon -> ";" insertion
    let c11_src = "int main(void) { return 6 }";
    let c11_snap = make_snapshot("c11/0.3", "native", &[("main.c", c11_src)]);
    let brace = c11_src.find('}').unwrap();
    let mut d_semi = *Diagnostic::user_source_with_span(
        "E-C11-SYNTAX",
        "parse",
        "expected ';' after return value",
        SourceSpan {
            file: "main.c".to_owned(),
            start: brace,
            end: brace + 1,
        },
        "add semicolon",
    );
    d_semi.constraint_id = Some("syntax.return_semicolon".to_owned());
    d_semi.explain_id = Some("syntax.return_semicolon".to_owned());
    enrich_diagnostic(&mut d_semi, &c11_snap, None);
    let sugg = d_semi.suggestion.as_ref().expect("semicolon suggestion");
    assert_eq!(sugg.file, "main.c");
    assert_eq!(sugg.byte_start, brace);
    assert_eq!(sugg.byte_end, brace);
    assert_eq!(sugg.replacement, ";");

    // 2. E-TYPE-ASSIGN (Go numeric mismatch) -> explicit conversion suggestion + help
    let go_src = "package main\nfunc main() {\n\tvar a int32 = 1\n\tvar x float32 = a\n\tvar y int32 = true\n\ttake(a)\n\t_ = pkg.secret\n}\n";
    let go_snap = make_snapshot("go1/0.3", "native", &[("main.go", go_src)]);
    let a_pos = go_src.find("= a").unwrap() + 2;
    let mut d_assign = *Diagnostic::user_source_with_span(
        "E-TYPE-ASSIGN",
        "type_check",
        "expected float32, found int32",
        SourceSpan {
            file: "main.go".to_owned(),
            start: a_pos,
            end: a_pos + 1,
        },
        "use an explicit conversion",
    );
    d_assign.expected = Some(Box::new(json!("float32")));
    d_assign.actual = Some(Box::new(json!("int32")));
    d_assign.explain_id = Some("type.assign.exact".to_owned());
    enrich_diagnostic(&mut d_assign, &go_snap, None);
    let assign_sugg = d_assign.suggestion.as_ref().expect("conversion suggestion");
    assert_eq!(assign_sugg.replacement, "float32(a)");
    assert!(
        d_assign
            .help
            .iter()
            .any(|h| h == "convert explicitly: `float32(a)`")
    );

    // Idempotency
    let help_before = d_assign.help.clone();
    let sugg_before = d_assign.suggestion.clone();
    enrich_diagnostic(&mut d_assign, &go_snap, None);
    assert_eq!(d_assign.help, help_before);
    assert_eq!(d_assign.suggestion, sugg_before);

    // Non-numeric bool -> int32 must NOT get a numeric cast suggestion.
    let true_pos = go_src.find("true").unwrap();
    let mut d_bool = *Diagnostic::user_source_with_span(
        "E-TYPE-ASSIGN",
        "type_check",
        "expected int32, found bool",
        SourceSpan {
            file: "main.go".to_owned(),
            start: true_pos,
            end: true_pos + 4,
        },
        "fix type",
    );
    d_bool.expected = Some(Box::new(json!("int32")));
    d_bool.actual = Some(Box::new(json!("bool")));
    enrich_diagnostic(&mut d_bool, &go_snap, None);
    assert!(d_bool.suggestion.is_none());

    // 3. E-TYPE-ARGUMENT (numeric) -> conversion suggestion
    let call_a_pos = go_src.find("take(a)").unwrap() + 5;
    let mut d_arg = *Diagnostic::user_source_with_span(
        "E-TYPE-ARGUMENT",
        "type_check",
        "expected int64, found int32",
        SourceSpan {
            file: "main.go".to_owned(),
            start: call_a_pos,
            end: call_a_pos + 1,
        },
        "fix argument type",
    );
    d_arg.expected = Some(Box::new(json!("int64")));
    d_arg.actual = Some(Box::new(json!("int32")));
    enrich_diagnostic(&mut d_arg, &go_snap, None);
    assert_eq!(
        d_arg
            .suggestion
            .as_ref()
            .expect("arg suggestion")
            .replacement,
        "int64(a)"
    );

    // 4. E-IMPORT-UNEXPORTED -> capitalization suggestion
    let unexp_pos = go_src.find("pkg.secret").unwrap();
    let mut d_unexp = *Diagnostic::user_source_with_span(
        "E-IMPORT-UNEXPORTED",
        "type_check",
        "cannot refer to unexported name pkg.secret",
        SourceSpan {
            file: "main.go".to_owned(),
            start: unexp_pos,
            end: unexp_pos + "pkg.secret".len(),
        },
        "export the symbol",
    );
    enrich_diagnostic(&mut d_unexp, &go_snap, None);
    assert_eq!(
        d_unexp
            .suggestion
            .as_ref()
            .expect("unexported suggestion")
            .replacement,
        "Secret"
    );

    // 5. SPI custom suggestion takes precedence cleanly via enrich_diagnostics
    let extra = DiagnosticSuggestion {
        file: "main.go".to_owned(),
        byte_start: a_pos,
        byte_end: a_pos + 1,
        replacement: "float32(a)".to_owned(),
        message: "spi conversion".to_owned(),
        applicability: Applicability::MachineApplicable,
    };
    let mut d_custom = *Diagnostic::user_source_with_span(
        "E-CUSTOM",
        "type_check",
        "custom mismatch",
        SourceSpan {
            file: "main.go".to_owned(),
            start: a_pos,
            end: a_pos + 1,
        },
        "fix it",
    );
    let mut diags = vec![d_custom.clone()];
    enrich_diagnostics(&mut diags, &go_snap, |_d, _s| Some(extra.clone()));
    assert_eq!(
        diags[0].suggestion.as_ref().map(|s| s.message.as_str()),
        Some("spi conversion")
    );
    d_custom.suggestion = Some(Box::new(extra));
    assert!(
        d_custom
            .to_pure_json(&BTreeMap::new(), String::new())
            .suggestion
            .is_some()
    );
}

// TEST-V2-DIAG-UNIQUE-01: Zero duplicate explain IDs across raw core catalog, frontends, and backends,
// non-empty summary/rule/bad/good examples on every rule, and valid alias targets.
#[test]
fn test_v2_diag_unique_01_zero_duplicate_explain_ids_and_nonempty_examples() {
    use std::collections::BTreeSet;
    use utiny_backend::registry::BackendRegistry;
    use utiny_driver::diagnostics::core_explain_rules_raw;
    use utiny_frontends::registry::FrontendRegistry;

    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut all_rules: Vec<(String, ExplainRule)> = Vec::new();

    for rule in core_explain_rules_raw() {
        seen.entry(rule.explain_id.clone())
            .or_default()
            .push("core".to_owned());
        all_rules.push(("core".to_owned(), rule));
    }

    let frontends = FrontendRegistry::builtin();
    for profile in frontends.profiles() {
        let fe = frontends.get(profile).expect("registered frontend");
        let source = format!("frontend:{profile}");
        for rule in fe.explain_rules() {
            seen.entry(rule.explain_id.clone())
                .or_default()
                .push(source.clone());
            all_rules.push((source.clone(), rule));
        }
    }

    let backends = BackendRegistry::builtin();
    for backend_id in backends.backends() {
        let be = backends.get(backend_id).expect("registered backend");
        let source = format!("backend:{backend_id}");
        for rule in be.explain_rules() {
            seen.entry(rule.explain_id.clone())
                .or_default()
                .push(source.clone());
            all_rules.push((source.clone(), rule));
        }
    }

    let duplicates: Vec<String> = seen
        .iter()
        .filter(|(_, owners)| owners.len() > 1)
        .map(|(id, owners)| format!("{id}: {}", owners.join(", ")))
        .collect();
    assert!(
        duplicates.is_empty(),
        "TEST-V2-DIAG-UNIQUE-01: duplicate explain IDs detected:\n  {}",
        duplicates.join("\n  ")
    );

    let mut bad_examples = Vec::new();
    for (source, rule) in &all_rules {
        for (field, val) in [
            ("explain_id", rule.explain_id.as_str()),
            ("code", rule.code.as_str()),
            ("category", rule.category.as_str()),
            ("stage", rule.stage.as_str()),
            ("summary", rule.summary.as_str()),
            ("rule", rule.rule.as_str()),
        ] {
            if val.trim().is_empty() {
                bad_examples.push(format!("{source}::{}: empty {field}", rule.explain_id));
            }
        }
        if rule.examples.is_empty() {
            bad_examples.push(format!("{source}::{}: missing examples", rule.explain_id));
        } else {
            for (idx, ex) in rule.examples.iter().enumerate() {
                if ex.bad.trim().is_empty() || ex.good.trim().is_empty() {
                    bad_examples.push(format!(
                        "{source}::{}: example[{idx}] has empty bad or good",
                        rule.explain_id
                    ));
                }
            }
        }
    }
    assert!(
        bad_examples.is_empty(),
        "TEST-V2-DIAG-UNIQUE-01: incomplete explain rules:\n  {}",
        bad_examples.join("\n  ")
    );

    let core = core_explain_registry();
    for (alias, target) in core.aliases() {
        assert!(
            core.rules().contains_key(target),
            "TEST-V2-DIAG-UNIQUE-01: alias `{alias}` targets missing rule `{target}`"
        );
    }

    let core_ids: BTreeSet<String> = seen.keys().cloned().collect();
    assert!(core_ids.len() >= 250);
}
