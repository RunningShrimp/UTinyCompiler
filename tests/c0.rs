use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use utiny_compiler::c0::{analyze_project, compile_project, lower_main};
use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::ir::verify_ir;
use utiny_compiler::source::{CapturedFile, digest_bytes};
use utiny_compiler::utiny_frontends::facts::{AnalysisFacts, ReferenceTarget};
use utiny_compiler::vm::{RunLimits, RunOutcome, execute};
use utiny_compiler::{Diagnostic, Manifest, ProjectInput, RunOutput, Session};

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Ok,
    Failed,
}

struct BuildResp {
    status: Status,
    diagnostics: Vec<Diagnostic>,
    result: Value,
}

struct TempProject {
    path: PathBuf,
}

static TEMP_PROJECT_COUNTER: AtomicU64 = AtomicU64::new(1);

impl TempProject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let sequence = TEMP_PROJECT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("utinycompiler-c0-{nonce}-{sequence}"));
        fs::create_dir_all(&path).expect("temporary project directory must be created");
        Self { path }
    }

    fn write(&self, relative: &str, contents: &str) {
        fs::write(self.path.join(relative), contents).expect("fixture must be written");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn build_source(filename: &str, source: &str) -> BuildResp {
    let project = TempProject::new();
    project.write(filename, source);
    let manifest = Manifest {
        language_profile: "c0-safe/0.1".to_owned(),
        target: "utiny-vm32-v1".to_owned(),
        files: vec![filename.to_owned()],
    };
    let input = ProjectInput::from_manifest(project.path.clone(), manifest);
    match Session::new().build(&input) {
        Ok(built) => match built.program.execute_entry(RunLimitsV2::default()) {
            Ok(RunOutput::V1(RunOutcome::I32(v))) => BuildResp {
                status: Status::Ok,
                diagnostics: built.warnings,
                result: json!({
                    "artifact_format": built.artifact_format,
                    "language_result": v,
                }),
            },
            Ok(_) => BuildResp {
                status: Status::Ok,
                diagnostics: built.warnings,
                result: json!({
                    "artifact_format": built.artifact_format,
                    "language_result": Value::Null,
                }),
            },
            Err(d) => BuildResp {
                status: Status::Failed,
                diagnostics: vec![*d],
                result: Value::Null,
            },
        },
        Err(report) => BuildResp {
            status: Status::Failed,
            diagnostics: report.diagnostics,
            result: Value::Null,
        },
    }
}

#[test]
fn test_c0_01_minimal_main_builds_and_runs_from_cold_cache() {
    let response = build_source("main.c0", "int main(void) { return 6; }\n");

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.result["artifact_format"], "utiny.ir.v1");
    assert_eq!(response.result["language_result"], 6);
}

fn captured(path: &str, source: &str) -> CapturedFile {
    let bytes = source.as_bytes().to_vec();
    CapturedFile {
        logical_path: path.to_owned(),
        digest: digest_bytes(&bytes),
        bytes,
    }
}

#[test]
fn test_c0_05_cross_file_prototype_and_direct_call() {
    let files = vec![
        captured(
            "main.c0",
            "int answer(void); int main(void) { return answer(); }",
        ),
        captured("answer.c0", "int answer(void) { return 42; }"),
    ];
    let program = compile_project(&files, "utiny-vm32-v1", "c0-cross-file", true)
        .expect("cross-file C0 must compile")
        .expect("entry is required");
    let verified = verify_ir(program).expect("cross-file IR must verify");
    assert_eq!(
        execute(&verified, RunLimits::default()).unwrap(),
        RunOutcome::I32(42)
    );
}

#[test]
fn test_c0_05_call_requires_visible_prototype_or_definition() {
    let files = vec![captured(
        "main.c0",
        "int main(void) { return answer(); } int answer(void) { return 42; }",
    )];
    let diagnostic = compile_project(&files, "utiny-vm32-v1", "c0-no-prototype", true)
        .expect_err("call before a visible declaration must fail");
    assert_eq!(diagnostic.code, "E-C0-DECLARATION");
    assert_eq!(diagnostic.stage, "type_check");
}

#[test]
fn test_c0_05_conflicting_prototypes_are_rejected() {
    let files = vec![
        captured("decl.c0", "int answer(void); int answer(int value);"),
        captured("main.c0", "int main(void) { return 0; }"),
    ];
    let diagnostic = compile_project(&files, "utiny-vm32-v1", "c0-conflict", true)
        .expect_err("incompatible prototypes must fail");
    assert_eq!(diagnostic.code, "E-C0-SIGNATURE");
}

#[test]
fn test_c0_05_check_can_compile_target_without_main() {
    let files = vec![captured("lib.c0", "int answer(void) { return 42; }")];
    assert!(
        compile_project(&files, "utiny-vm32-v1", "c0-library", false)
            .expect("library-only check must succeed")
            .is_none()
    );
}

#[test]
fn test_c0_05_arguments_bind_to_named_parameters_across_files() {
    let files = [
        captured(
            "app.c0",
            "int diff(int a, int b); int main(void) { return diff(8, 2 + 1); }",
        ),
        captured(
            "lib.c0",
            "int diff(int left, int right) { return left - right; }",
        ),
    ];
    let program = compile_project(&files, "utiny-vm32-v1", "c0-parameters", true)
        .unwrap()
        .unwrap();
    assert_eq!(
        execute(&verify_ir(program).unwrap(), RunLimits::default()).unwrap(),
        RunOutcome::I32(5)
    );
}

#[test]
fn test_c0_05_call_visibility_does_not_cross_translation_units() {
    let files = [
        captured("a.c0", "int answer(void) { return 42; }"),
        captured("b.c0", "int main(void) { return answer(); }"),
    ];
    let diagnostic = compile_project(&files, "utiny-vm32-v1", "c0-visibility", true).unwrap_err();
    assert_eq!(diagnostic.code, "E-C0-DECLARATION");
    assert_eq!(diagnostic.primary.unwrap().file, "b.c0");
}

#[test]
fn test_c0_05_recursive_definition_is_visible_in_its_body() {
    let file = captured("lib.c0", "int recursive(int n) { return recursive(n); }");
    assert!(
        compile_project(&[file], "utiny-vm32-v1", "c0-recursion", false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn test_c0_05_check_requires_a_definition_for_every_called_prototype() {
    let source = "int missing(void); int caller(void) { return missing(); }";
    let file = captured("lib.c0", source);
    let diagnostic = compile_project(&[file], "utiny-vm32-v1", "c0-unresolved", false).unwrap_err();
    assert_eq!(diagnostic.code, "E-C0-UNDEFINED-FUNCTION");
    let span = diagnostic.primary.unwrap();
    assert_eq!(&source[span.start..span.end], "missing");
    assert_eq!(diagnostic.related.len(), 1);
    assert_eq!(diagnostic.related[0].start, source.find("missing").unwrap());
}

#[test]
fn test_c0_05_cross_file_conflict_includes_the_prior_declaration() {
    let files = [
        captured("a.c0", "int answer(void);"),
        captured("b.c0", "void answer(void) {}"),
    ];
    let diagnostic =
        compile_project(&files, "utiny-vm32-v1", "c0-foreign-conflict", false).unwrap_err();
    assert_eq!(diagnostic.code, "E-C0-SIGNATURE");
    assert_eq!(diagnostic.primary.unwrap().file, "b.c0");
    assert_eq!(diagnostic.related[0].file, "a.c0");
}

#[test]
fn test_c0_05_allows_compatible_unused_prototypes_and_rejects_duplicate_definitions() {
    let response = build_source(
        "main.c0",
        "void report(int first); void report(int other); int main(void) { return 0; }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 0);

    let source = "void report(int other) {}";
    let definitions = [
        captured("a.c0", "void report(int first) {}"),
        captured("b.c0", source),
    ];
    let diagnostic =
        compile_project(&definitions, "utiny-vm32-v1", "c0-duplicate", false).unwrap_err();
    assert_eq!(diagnostic.code, "E-C0-DUPLICATE-DEFINITION");
    assert_eq!(diagnostic.stage, "type_check");
    let span = diagnostic.primary.unwrap();
    assert_eq!(span.file, "b.c0");
    assert_eq!(&source[span.start..span.end], "report");
}

#[test]
fn test_c0_05_check_accepts_non_entry_main_signatures_that_build_rejects() {
    for source in [
        "void main(void) {}",
        "int main(int value) { return value; }",
        "int main(void);",
    ] {
        let files = [captured("main.c0", source)];
        assert!(
            compile_project(&files, "utiny-vm32-v1", "c0-library", false)
                .unwrap()
                .is_none(),
            "{source}"
        );
        let diagnostic =
            compile_project(&files, "utiny-vm32-v1", "c0-executable", true).unwrap_err();
        assert_eq!(diagnostic.code, "E-C0-ENTRY", "{source}");
        assert_eq!(diagnostic.category, "project_config", "{source}");
    }
}

#[test]
fn test_c0_05_rejects_void_values_and_argument_count_mismatch() {
    for (body, code) in [
        ("return action();", "E-C0-TYPE"),
        ("return take(action());", "E-C0-TYPE"),
        ("return take();", "E-C0-CALL-TYPE"),
        ("return +action();", "E-C0-TYPE"),
        ("return 2; 9;", "E-C0-SYNTAX"),
    ] {
        let source = format!(
            "void action(void) {{ return; }} int take(int a) {{ return a; }} int main(void) {{ {body} }}"
        );
        let file = captured("main.c0", &source);
        let diagnostic =
            compile_project(&[file], "utiny-vm32-v1", "c0-invalid-call", false).unwrap_err();
        assert_eq!(diagnostic.code, code, "{body}");
        assert!(diagnostic.primary.is_some(), "{body}");
    }
}

#[test]
fn test_c0_05_executable_discards_call_results_and_ignores_unreachable_return() {
    let response = build_source(
        "main.c0",
        "int answer(void) { return 42; } void action(void) {} int main(void) { answer(); action(); return 9; return 1 / 0; }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 9);
}

#[test]
fn test_c0_05_rejects_empty_parameter_list_and_non_main_fallthrough() {
    for (source, code) in [
        ("int helper() { return 1; }", "E-C0-SYNTAX"),
        ("int helper(void) {}", "E-C0-RETURN"),
        ("void helper(void) { return 1; }", "E-C0-TYPE"),
    ] {
        let file = captured("lib.c0", source);
        let diagnostic =
            compile_project(&[file], "utiny-vm32-v1", "c0-signatures", false).unwrap_err();
        assert_eq!(diagnostic.code, code, "{source}");
    }
}

#[test]
fn test_c0_05_rejects_duplicate_parameter_names() {
    let file = captured("lib.c0", "int helper(int a, int a) { return a; }");
    let diagnostic =
        compile_project(&[file], "utiny-vm32-v1", "c0-duplicate-parameter", false).unwrap_err();
    assert_eq!(diagnostic.code, "E-C0-DUPLICATE-PARAMETER");
    assert_eq!(diagnostic.related.len(), 1);
}

#[test]
fn test_c0_05_syntax_reference_example_returns_six() {
    let response = build_source(
        "sum.c",
        "int sum_to(int n); int main(void) { return sum_to(3); }
         int sum_to(int n) { int total = 0;
           for (int i = 1; i <= n; i = i + 1) { total = total + i; }
           return total;
         }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 6);
}

#[test]
fn test_c0_05_short_circuit_preserves_integer_values_and_argument_order() {
    let response = build_source(
        "logic.c",
        "int encode(int a, int b) { return 10 * a + b; }
         int fault(void) { return 1 / 0; }
         int main(void) {
           return 2 + encode(3 + (0 && fault()), 0 - (3 || fault()))
               + ((!0) == (0 < 2)) + (2 == 1 < 1);
         }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 32);
}

#[test]
fn test_c0_05_nested_break_and_continue_use_the_nearest_loop() {
    let response = build_source(
        "loop.c",
        "int main(void) { int total = 0;
           for (int i = 0; i < 4; i = i + 1) {
             if (i == 1) continue;
             int j = 3;
             while (j) {
               j = j - 1;
               if (j == 1) break;
               total = total + i;
             }
           }
           if (total) if (0) return 0; else return total;
         }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 5);
}

#[test]
fn test_c0_05_branch_merge_preserves_assignments_and_empty_statements() {
    let response = build_source(
        "flow.c0",
        "int count(int limit) {
           int index = 99;
           int total = 0;
           ; for (index = 0; index < limit; index = index + 1) {
             if (index != 1) total = total + index; else total = total + 10;
             if (index > 99) ; else { ; }
           }
           return total + index;
         }
         int main(void) { return count(3) + !0; }",
    );

    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 16);
}

#[test]
fn test_c0_05_short_circuit_still_checks_an_unreachable_operand() {
    let source = "int main(void) { return 1; return 0 && unknown; }";
    let files = [captured("main.c0", source)];
    let diagnostic = compile_project(&files, "utiny-vm32-v1", "c0-static-check", true).unwrap_err();

    assert_eq!(diagnostic.code, "E-C0-DECLARATION");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("scope.lexical"));
    let span = diagnostic.primary.unwrap();
    assert_eq!(&source[span.start..span.end], "unknown");
}

#[test]
fn test_sem_c0_assignments_and_reads_resolve_to_the_same_parameter() {
    let source = "int helper(int x) { x = x + 1; return x; }";
    let mut facts = AnalysisFacts::default();
    analyze_project(&[captured("lib.c0", source)], &mut facts).expect("analyze c0");
    let param_start = source.find("x)").unwrap();
    let param_refs: Vec<_> = facts
        .references
        .iter()
        .filter(|r| {
            matches!(
                &r.target,
                ReferenceTarget::Local(decl) if decl.file == "lib.c0" && decl.start == param_start
            )
        })
        .collect();
    assert_eq!(param_refs.len(), 3);
    for (reference, marker) in param_refs.iter().zip(["x =", "x +", "x;"]) {
        let start = source.find(marker).unwrap();
        assert_eq!(reference.source.file, "lib.c0");
        assert_eq!(reference.source.start, start);
        assert_eq!(reference.source.end, start + 1);
    }
}

#[test]
fn test_c0_05_scope_and_return_errors_are_reported_during_check() {
    for (source, code) in [
        (
            "int f(int x) { { int x = x; } return x; }",
            "E-C0-UNINITIALIZED",
        ),
        ("int f(int x) { int x = 1; return x; }", "E-C0-DECLARATION"),
        (
            "int f(void) { for (int i = 0;;) break; return i; }",
            "E-C0-DECLARATION",
        ),
        ("int f(void) { if (1) return 1; }", "E-C0-RETURN"),
        ("int f(void) { for (;;) { break; } }", "E-C0-RETURN"),
        ("int f(void) { continue; return 1; }", "E-C0-LOOP-CONTROL"),
        (
            "int g(void) { return 1; } int f(int g) { return g(); }",
            "E-C0-TYPE",
        ),
        ("int f(void) { return 1; 9; }", "E-C0-SYNTAX"),
    ] {
        let diagnostic = compile_project(
            &[captured("scope.c", source)],
            "utiny-vm32-v1",
            "flow",
            false,
        )
        .unwrap_err();
        assert_eq!(diagnostic.code, code, "{source}");
        assert!(diagnostic.primary.is_some(), "{source}");
    }
}

#[test]
fn test_c0_05_termination_permits_branches_and_endless_for() {
    let response = build_source(
        "flow.c",
        "int spin(void) { for (;;) { while (1) break; } }
         int answer(int value) {
           if (value) { int value = 42; return value; } else return 6;
         }
         int main(void) { return answer(1) + answer(0); }",
    );
    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert_eq!(response.result["language_result"], 48);
}

#[test]
fn test_c0_01_empty_main_naturally_returns_zero() {
    let response = build_source("main.c0", "int main(void) { }\n");

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.result["language_result"], 0);
}

#[test]
fn test_c0_01_comments_are_ignored_in_empty_and_returning_main() {
    for (source, expected) in [
        ("/* before */ int main(void) { // body\n } // after", 0),
        (
            "int /* signature */ main(void) { return /* value */ 6; }\n",
            6,
        ),
    ] {
        let response = build_source("main.c0", source);
        assert_eq!(response.status, Status::Ok, "source: {source:?}");
        assert_eq!(
            response.result["language_result"], expected,
            "source: {source:?}"
        );
    }
}

fn assert_syntax_error(source: &str, start: usize, end: usize) {
    let response = build_source("broken.c0", source);

    assert_eq!(response.status, Status::Failed);
    let [diagnostic] = &response.diagnostics[..] else {
        panic!("expected one syntax diagnostic: {:?}", response.diagnostics);
    };
    assert_eq!(diagnostic.code, "E-C0-SYNTAX");
    let primary = diagnostic.primary.as_ref().expect("syntax diagnostic span");
    assert_eq!(primary.file, "broken.c0");
    assert_eq!(primary.start..primary.end, start..end);
}

#[test]
fn test_c0_syntax_error_points_to_the_unexpected_token() {
    let source = "int main(void) { return ; }\n";
    let start = source.find(';').expect("unexpected token");
    assert_syntax_error(source, start, start + 1);
}

#[test]
fn test_c0_syntax_error_preserves_byte_offset_after_comments() {
    let source = "int main(void) { // comment\n return /* \u{4e2d} */ ; }";
    let start = source.find(';').expect("missing operand marker");
    assert_syntax_error(source, start, start + 1);
}

#[test]
fn test_c0_unterminated_block_comment_spans_opener_through_eof() {
    let source = "int main(void) { /* unterminated\n";
    let start = source.find("/*").expect("open comment marker");
    assert_syntax_error(source, start, source.len());
}

#[test]
fn test_c0_missing_token_points_to_the_end_of_source() {
    let source = "int main(void) { return 6;\n";
    assert_syntax_error(source, source.len(), source.len());
}

#[test]
fn test_c0_unexpected_character_spans_the_complete_utf8_sequence() {
    let source = "int main(void) { return \u{4e2d}; }\n";
    let start = source.find('\u{4e2d}').expect("unexpected character");
    assert_syntax_error(source, start, start + '\u{4e2d}'.len_utf8());
}

#[test]
fn test_c0_rejects_declarations_and_calls_outside_the_profile() {
    for (source, marker, token) in [
        ("float value(void);", "float", "float"),
        ("int switch(void);", "switch", "switch"),
        ("int main(void) { int local; return 0; }", "; return", ";"),
        (
            "int main(void) { void local; return 0; }",
            "void local",
            "void",
        ),
        (
            "int main(void) { if (1) int x = 1; return 0; }",
            "int x",
            "int",
        ),
        ("int f(int x,);", ");", ")"),
        (
            "int f(int x); int main(void) { return f(1,); }",
            "); }",
            ")",
        ),
    ] {
        let start = source.find(marker).unwrap();
        assert_syntax_error(source, start, start + token.len());
    }
}

#[test]
fn test_c0_recognizes_qualified_void_pointer_declarators() {
    for source in [
        "int read(int data, void *const pointer);",
        "int main(void) { void **volatile pointer; return 0; }",
        "int main(void) { for (void *restrict pointer;;) break; return 0; }",
    ] {
        let response = build_source("main.c0", source);

        assert_eq!(response.status, Status::Failed, "{source}");
        let [diagnostic] = &response.diagnostics[..] else {
            panic!("expected one pointer diagnostic for {source:?}");
        };
        assert_eq!(diagnostic.code, "E-UNSUPPORTED-FEATURE", "{source}");
        assert_eq!(diagnostic.category, "unsupported_feature", "{source}");
        assert_eq!(diagnostic.constraint_id.as_deref(), Some("type.pointer"));
        let primary = diagnostic.primary.as_ref().unwrap();
        let star = source.find('*').unwrap();
        assert_eq!(primary.file, "main.c0");
        assert_eq!(primary.start..primary.end, star..star + 1);
    }
}

#[test]
fn test_c0_rejects_invalid_utf8_in_captured_source() {
    let bytes = b"int main(void) { return \xff; }".to_vec();
    let file = CapturedFile {
        logical_path: "main.c0".to_owned(),
        digest: digest_bytes(&bytes),
        bytes,
    };
    let diagnostic =
        compile_project(&[file], "utiny-vm32-v1", "c0-invalid-encoding", true).unwrap_err();

    assert_eq!(diagnostic.code, "E-INPUT-UTF8");
    assert_eq!(diagnostic.stage, "project_input");
    assert!(diagnostic.message.contains("main.c0"));
}

fn lower_expression(expression: &str) -> Result<utiny_compiler::ir::ProgramIr, Box<Diagnostic>> {
    let bytes = format!("int main(void) {{ return {expression}; }}").into_bytes();
    let source = CapturedFile {
        logical_path: "main.c0".to_owned(),
        digest: digest_bytes(&bytes),
        bytes,
    };
    lower_main(&source, "utiny-vm32-v1", "c0-expression-fixture")
}

#[test]
fn test_ir_04_c0_integer_expression_precedence_and_signed_division() {
    for (expression, expected) in [
        ("7 - 2 * (3 + +1) - -8 / 3", 1),
        ("20 / 5 / 2", 2),
        ("-8 % 3", -2),
        ("-2147483647 - 1", i32::MIN),
    ] {
        let program = lower_expression(expression).expect("valid C0 arithmetic must compile");
        let verified = verify_ir(program).expect("lowered arithmetic must verify");
        let outcome = execute(&verified, RunLimits::default()).expect("arithmetic must execute");
        assert_eq!(outcome, RunOutcome::I32(expected), "{expression}");
    }
}

#[test]
fn test_ir_04_c0_arithmetic_faults_locate_the_executed_operator() {
    for (expression, operator, code) in [
        ("2147483647 + 1", '+', "E-VM-OVERFLOW"),
        ("-(-2147483647 - 1)", '-', "E-VM-OVERFLOW"),
        ("(-2147483647 - 1) % -1", '%', "E-VM-OVERFLOW"),
        ("10 / (2 - 2)", '/', "E-VM-DIVIDE-BY-ZERO"),
    ] {
        let program = lower_expression(expression).expect("a runtime fault must compile");
        let verified = verify_ir(program).expect("lowered arithmetic must verify");
        let diagnostic =
            execute(&verified, RunLimits::default()).expect_err("arithmetic must fault");
        assert_eq!(diagnostic.code, code, "{expression}");
        assert_eq!(diagnostic.category, "runtime_fault");
        let source = diagnostic.primary.expect("operation source span");
        let start = "int main(void) { return ".len() + expression.find(operator).unwrap();
        assert_eq!(source.file, "main.c0");
        assert_eq!(source.start..source.end, start..start + 1);
    }
}

#[test]
fn test_c0_rejects_non_profile_arithmetic_tokens() {
    for expression in ["++1", "--1", "9--1", "01", "2147483648", "(1 + )"] {
        let diagnostic = lower_expression(expression).expect_err("invalid C0 expression");
        assert_eq!(diagnostic.code, "E-C0-SYNTAX", "{expression}");
    }
}
