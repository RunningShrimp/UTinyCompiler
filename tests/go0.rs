use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use utiny_compiler::go0::{compile_project, lower_main};
use utiny_compiler::ir::v2::RunLimitsV2;
use utiny_compiler::ir::{RunLimits, RunOutcome, execute, verify_ir_go0};
use utiny_compiler::source::{CapturedFile, digest_bytes};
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
        let path = std::env::temp_dir().join(format!("utinycompiler-go0-{nonce}-{sequence}"));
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

fn build(source: &str) -> BuildResp {
    build_project(&[("main.go0", source)])
}

fn build_project(files: &[(&str, &str)]) -> BuildResp {
    let project = TempProject::new();
    for (name, source) in files {
        project.write(name, source);
    }
    let manifest = Manifest {
        language_profile: "go0/0.1".to_owned(),
        target: "utiny-vm32-v1".to_owned(),
        files: files.iter().map(|(name, _)| (*name).to_owned()).collect(),
    };
    let input = ProjectInput::from_manifest(project.path.clone(), manifest);
    match Session::new().build(&input) {
        Ok(built) => match built.program.execute_entry(RunLimitsV2::default()) {
            Ok(RunOutput::V1(RunOutcome::I32(v))) => BuildResp {
                status: Status::Ok,
                diagnostics: built.warnings,
                result: json!({
                    "language_profile": "go0/0.1",
                    "target": built.target,
                    "artifact_format": built.artifact_format,
                    "language_result": v,
                }),
            },
            Ok(_) => BuildResp {
                status: Status::Ok,
                diagnostics: built.warnings,
                result: json!({
                    "language_profile": "go0/0.1",
                    "target": built.target,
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
fn test_go0_01_minimal_main_builds_and_runs_from_cold_cache() {
    let response = build("package main\n\nfunc main() {}\n");

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.result["language_profile"], "go0/0.1");
    assert_eq!(response.result["target"], "utiny-vm32-v1");
    assert_eq!(response.result["artifact_format"], "utiny.ir.v1");
    assert!(response.result["language_result"].is_null());
}

#[test]
fn test_go0_02_calls_later_functions_across_files() {
    let response = build_project(&[
        (
            "main.go0",
            "package main\nfunc main() {\n    var pass bool = true\n    if sumMatches(2, 4, pass && true,) { return }\n    var zero int\n    zero = 1 / zero\n}\n",
        ),
        (
            "helpers.go0",
            "package main\nfunc sumMatches(a, b int, enabled bool,) bool {\n    return enabled && add(a, b) == 6\n}\nfunc add(a, b int) int { return a + b }\n",
        ),
    ]);

    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert!(response.result["language_result"].is_null());
}

#[test]
fn test_go0_02_rejects_mismatched_package_in_second_file() {
    let response = build_project(&[
        ("a.go0", "package main\nfunc main() {}\n"),
        ("b.go0", "package other\nfunc helper() {}\n"),
    ]);

    assert_eq!(response.status, Status::Failed);
    let diagnostic = &response.diagnostics[0];
    assert_eq!(diagnostic.code, "E-GO0-PACKAGE");
    let span = diagnostic.primary.as_ref().expect("package span");
    assert_eq!((&*span.file, span.start, span.end), ("b.go0", 8, 13));
}

#[test]
fn test_go0_02_rejects_same_package_in_a_different_directory() {
    let files = [
        ("a/main.go0", "package main\nfunc main() {}"),
        ("b/helper.go0", "package main\nfunc helper() {}"),
    ]
    .map(|(name, source)| capture(name, source));
    let error = compile_project(&files, "utiny-vm32-v1", "go0-snapshot", false)
        .expect_err("Go0 source files must share a directory");

    assert_eq!(error.code, "E-GO0-PACKAGE");
    assert_eq!(error.constraint_id.as_deref(), Some("project.file_scope"));
    let span = error.primary.expect("second package name span");
    assert_eq!((&*span.file, span.start, span.end), ("b/helper.go0", 8, 12));
    assert_eq!(error.related.len(), 1);
    assert_eq!(error.related[0].file, "a/main.go0");
}

#[test]
fn test_go0_02_duplicate_function_points_to_original_declaration() {
    let response = build_project(&[
        ("a.go0", "package main\nfunc main() {}\nfunc helper() {}\n"),
        ("b.go0", "package main\nfunc helper() {}\n"),
    ]);

    assert_eq!(response.status, Status::Failed);
    let diagnostic = &response.diagnostics[0];
    assert_eq!(diagnostic.code, "E-GO0-BIND");
    assert_eq!(
        diagnostic.primary.as_ref().expect("duplicate span").file,
        "b.go0"
    );
    assert_eq!(diagnostic.related[0].file, "a.go0");
}

#[test]
fn test_go0_02_rejects_function_call_with_wrong_argument_type() {
    let response = build_project(&[
        ("main.go0", "package main\nfunc main() { helper(false) }\n"),
        ("helper.go0", "package main\nfunc helper(number int) {}\n"),
    ]);

    assert_eq!(response.status, Status::Failed);
    let diagnostic = &response.diagnostics[0];
    assert_eq!(diagnostic.code, "E-GO0-TYPE");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("type.call"));
    assert_eq!(
        diagnostic.primary.as_ref().expect("argument span").file,
        "main.go0"
    );
}

#[test]
fn test_go0_02_reports_call_arity_and_declared_function() {
    let source = "package main\nfunc main() { helper(1) }\nfunc helper(first, second int) {}";
    let error = lower(source).expect_err("call arity must be checked");

    assert_eq!(error.code, "E-GO0-CALL-ARITY");
    assert_eq!(error.constraint_id.as_deref(), Some("type.call"));
    assert_eq!(error.expected.as_deref(), Some(&2.into()));
    assert_eq!(error.actual.as_deref(), Some(&1.into()));
    let span = error.primary.expect("call span");
    assert_eq!(&source[span.start..span.end], "helper(1)");
    assert_eq!(error.related.len(), 1);
    assert_eq!(error.related[0].file, "main.go0");
    assert_eq!(error.related[0].start, source.rfind("helper").unwrap());
    assert_eq!(
        &source[error.related[0].start..error.related[0].end],
        "helper"
    );
}

#[test]
fn test_go0_02_rejects_calling_a_local_value() {
    let source = "package main\nfunc main() { value := 1; value() }\nfunc value() {}";
    let error = lower(source).expect_err("a local value shadows the package function");

    assert_eq!(error.code, "E-GO0-TYPE");
    assert_eq!(error.constraint_id.as_deref(), Some("type.call"));
    let span = error.primary.expect("local call span");
    assert_eq!(span.start, source.find("value()").unwrap());
    assert_eq!(&source[span.start..span.end], "value");
}

#[test]
fn test_go0_02_rejects_void_call_in_an_expression() {
    let source = "package main\nfunc main() { var value int = helper() }\nfunc helper() {}";
    let error = lower(source).expect_err("a void call cannot produce an expression value");

    assert_eq!(error.code, "E-GO0-TYPE");
    assert_eq!(error.constraint_id.as_deref(), Some("type.call"));
    let span = error.primary.expect("void call span");
    assert_eq!(&source[span.start..span.end], "helper()");
}

#[test]
fn test_go0_04_arguments_evaluate_left_to_right_across_short_circuit_blocks() {
    let source = "package main
func main() {
    var zero int
    var flag bool
    if matches(41, flag && 1 / zero == 0, !flag || 1 / zero == 0, 1) {
        checkOrder(1 / zero, flag && 1 / zero == 0, 1 % zero)
    }
    zero = 1 % zero
}
func matches(first int, left, right bool, second int) bool {
    return first + second == 42 && !left && right
}
func checkOrder(first int, middle bool, last int) {}";
    let verified = verify_ir_go0(lower(source).expect("valid call arguments"))
        .expect("call argument lowering produces valid IR");
    let error = execute(&verified, RunLimits::default()).expect_err("first argument faults");
    assert_eq!(error.code, "E-VM-DIVIDE-BY-ZERO");
    let span = error.primary.expect("faulting operator span");
    assert_eq!(
        span.start,
        source.find("checkOrder(1 /").unwrap() + "checkOrder(1 ".len()
    );
    assert_eq!(&source[span.start..span.end], "/");
}

#[test]
fn test_go0_04_inner_initializer_reads_outer_parameter_before_shadowing_it() {
    let source = "package main
func main() {
    if adjust(3) == 5 { return }
    var zero int
    zero = 1 / zero
}
func adjust(n int) int {
    n = n + 1
    {
        var n int = n + 10
        if n != 14 {
            var zero int
            n = 1 / zero
        }
    }
    return n + 1
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_04_redeclaration_points_to_the_parameter_in_the_same_scope() {
    for declaration in ["number := 2", "var number int = 2"] {
        let source =
            format!("package main\nfunc main() {{}}\nfunc f(number int) {{ {declaration} }}");
        let diagnostic = lower(&source).expect_err("parameters share the body scope");
        assert_eq!(diagnostic.code, "E-GO0-BIND");
        assert_eq!(diagnostic.constraint_id.as_deref(), Some("scope.lexical"));
        let primary = diagnostic.primary.expect("redeclared name span");
        assert_eq!(primary.start, source.rfind("number").unwrap());
        assert_eq!(&source[primary.start..primary.end], "number");
        assert_eq!(diagnostic.related.len(), 1);
        let related = &diagnostic.related[0];
        assert_eq!(related.start, source.find("number").unwrap());
        assert_eq!(&source[related.start..related.end], "number");
    }
}

#[test]
fn test_go0_04_duplicate_parameter_points_to_the_first_declaration() {
    let source = "package main\nfunc main() {}\nfunc f(number, number int) {}";
    let diagnostic = lower(source).expect_err("parameter names must be unique");
    assert_eq!(diagnostic.code, "E-GO0-BIND");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("decl.parameter"));
    let primary = diagnostic.primary.expect("duplicate parameter span");
    assert_eq!(primary.start, source.rfind("number").unwrap());
    assert_eq!(diagnostic.related.len(), 1);
    assert_eq!(diagnostic.related[0].start, source.find("number").unwrap());
}

#[test]
fn test_go0_04_missing_return_value_reports_the_expected_type() {
    let source = "package main\nfunc main() {}\nfunc f() bool { return }";
    let diagnostic = lower(source).expect_err("a value function requires a return value");
    assert_eq!(diagnostic.code, "E-GO0-TYPE");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("return.paths"));
    assert_eq!(diagnostic.expected.as_deref(), Some(&"bool".into()));
    assert_eq!(diagnostic.actual.as_deref(), Some(&"unit".into()));
    let span = diagnostic.primary.expect("bare return span");
    assert_eq!(&source[span.start..span.end], "return");
}

#[test]
fn test_go0_01_zero_values_and_boolean_equality_execute() {
    let source = "package main
func main() {
    var number int
    var flag bool
    if number == 0 && flag == false && !flag {
        number = 4
        flag = number > 1 && number != 5
    }
    if number == 4 && flag == true { return }
    zero := 0
    number = 1 / zero
}";

    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_01_rejects_leading_zero_integer() {
    let source = "package main\nfunc main() { value := 01 }";
    let error = lower(source).expect_err("Go0 decimal literals cannot have leading zeroes");

    assert_eq!(error.code, "E-GO0-SYNTAX");
    let span = error.primary.expect("leading-zero span");
    assert_eq!(&source[span.start..span.end], "01");
}

#[test]
fn test_go0_01_rejects_unterminated_block_comment() {
    let source = "package main\nfunc main() { /* missing end";
    let error = lower(source).expect_err("unterminated comments must be diagnosed");

    assert_eq!(error.code, "E-GO0-SYNTAX");
    let span = error.primary.expect("comment span");
    assert_eq!(&source[span.start..span.end], "/* missing end");
}

#[test]
fn test_go0_01_rejects_init_function() {
    let source = "package main\nfunc init() {}";
    let error = lower(source).expect_err("init is outside the Go0 subset");

    assert_eq!(error.code, "E-GO0-BIND");
    let span = error.primary.expect("init name span");
    assert_eq!(&source[span.start..span.end], "init");
}

#[test]
fn test_go0_01_build_requires_a_valid_main_entry() {
    for (source, entry_name) in [
        ("package library\nfunc helper() {}", "library"),
        ("package main\nfunc helper() {}", "main"),
        ("package main\nfunc main(value int) {}", "main"),
        ("package main\nfunc main() int { return 1 }", "main"),
    ] {
        let response = build(source);
        assert_eq!(response.status, Status::Failed, "{source}");
        let diagnostic = &response.diagnostics[0];
        assert_eq!(diagnostic.code, "E-GO0-ENTRY");
        assert_eq!(
            diagnostic.constraint_id.as_deref(),
            Some("entry.executable")
        );
        let span = diagnostic.primary.as_ref().expect("invalid entry span");
        assert_eq!(&source[span.start..span.end], entry_name);
    }
}

#[test]
fn test_go0_01_accepts_multiline_parameter_and_argument_lists_with_trailing_commas() {
    let source = "package main
func main() {
    if matches(
        9,
        true,
    ) { return }
    zero := 0
    zero = 1 / zero
}
func matches(
    number int,
    enabled bool,
) bool {
    return enabled && number == 9
}";

    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_01_semicolon_insertion_rejects_newline_before_else_or_closing_list() {
    for (source, start, token) in [
        (
            "package main\nfunc main() { if true {}\nelse {} }",
            "else",
            "else",
        ),
        (
            "package main\nfunc main() {}\nfunc f(value int\n) {}",
            "\n)",
            "",
        ),
        (
            "package main\nfunc main() { f(1\n) }\nfunc f(one int) {}",
            "\n)",
            "",
        ),
    ] {
        let error = lower(source).expect_err("implicit semicolon must be respected");
        assert_eq!(error.code, "E-GO0-SYNTAX", "{source}");
        let span = error.primary.expect("semicolon or unexpected token span");
        assert_eq!(span.start, source.find(start).expect("marker in fixture"));
        assert_eq!(&source[span.start..span.end], token);
    }
}

#[test]
fn test_go0_04_rejects_mismatched_operands_assignments_and_returns() {
    for (statement, span_text, constraint, expected, actual) in [
        ("x := +true", "true", "expr.operators", "int", "bool"),
        ("x := !7", "7", "operator.conditions", "bool", "int"),
        ("x := 7 > false", "false", "expr.operators", "int", "bool"),
        ("x := true == 7", "7", "expr.operators", "bool", "int"),
        ("x := true && 7", "7", "expr.operators", "bool", "int"),
        (
            "var n int = false",
            "false",
            "type.assignment",
            "int",
            "bool",
        ),
        ("var ok bool; ok = 1", "1", "type.assignment", "bool", "int"),
        ("return true", "true", "return.paths", "unit", "bool"),
    ] {
        let source = format!("package main\nfunc main() {{ {statement} }}");
        let error = lower(&source).expect_err("distinct Go0 scalar types cannot mix");
        assert_eq!(error.code, "E-GO0-TYPE", "{source}");
        assert_eq!(error.constraint_id.as_deref(), Some(constraint), "{source}");
        assert_eq!(
            error.expected.as_deref(),
            Some(&expected.into()),
            "{source}"
        );
        assert_eq!(error.actual.as_deref(), Some(&actual.into()), "{source}");
        let span = error.primary.expect("wrongly typed operand span");
        assert_eq!(&source[span.start..span.end], span_text, "{source}");
    }
}

#[test]
fn test_ir_04_go0_wrapped_division_and_signed_remainders() {
    let source = "package main
func main() {
    minimum := -2147483648
    minusOne := -1
    minusFive := -5
    three := 3
    if minimum / minusOne == minimum && minimum % minusOne == 0 && minusFive / three == -1 && minusFive % three == -2 { return }
    var zero int
    zero = 1 / zero
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_03_for_continue_runs_the_post_assignment() {
    let source = "package main
func main() {
    sum := 0
    for i := 0; i < 3; i = i + 1 {
        if i == 1 { continue }
        sum = sum + i
    }
    if sum == 2 { return }
    var zero int
    sum = 1 / zero
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_03_for_condition_and_nested_break_use_the_innermost_loop() {
    let source = "package main
func main() {
    count := 0
    for count < 2 {
        for { break }
        count = count + 1
    }
    if count == 2 { return }
    var zero int
    count = 1 / zero
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_03_for_clause_accepts_omitted_condition_and_post() {
    let source = "package main
func main() {
    n := 0
    for n = 3; ; { break }
    if n == 3 { return }
    var zero int
    n = 1 / zero
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_03_for_initializer_binding_does_not_escape() {
    let source = "package main
func main() {
    for i := 0; i < 1; i = i + 1 {}
    i = 1
}";
    let diagnostic = lower(source).expect_err("for initializer is scoped to the loop");
    assert_eq!(diagnostic.code, "E-GO0-BIND");
    let span = diagnostic.primary.expect("unknown local span");
    assert_eq!(span.start, source.rfind("i = 1").unwrap());
}

#[test]
fn test_go0_03_requires_a_boolean_for_condition() {
    let source = "package main\nfunc main() { for 1 {} }";
    let diagnostic = lower(source).expect_err("Go0 requires a boolean condition");
    assert_eq!(diagnostic.code, "E-GO0-TYPE");
    assert_eq!(
        diagnostic.constraint_id.as_deref(),
        Some("operator.conditions")
    );
    let span = diagnostic.primary.expect("condition span");
    assert_eq!(&source[span.start..span.end], "1");
}

#[test]
fn test_go0_03_rejects_loop_control_outside_a_loop() {
    for keyword in ["break", "continue"] {
        let source = format!("package main\nfunc main() {{ {keyword} }}");
        let diagnostic = lower(&source).expect_err("loop control requires a containing loop");
        assert_eq!(
            diagnostic.constraint_id.as_deref(),
            Some("stmt.loop_control")
        );
        let span = diagnostic.primary.expect("loop control span");
        assert_eq!(&source[span.start..span.end], keyword);
    }
}

#[test]
fn test_go0_03_unconditional_for_terminates_a_value_function() {
    let source = "package main
func main() {}
func loop() int {
    for ; ; {
        for { break }
        continue
    }
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_go0_03_for_with_own_break_is_not_a_terminating_statement() {
    let source = "package main
func main() {}
func loop() int {
    for {
        return 1
        break
    }
}";
    let diagnostic = lower(source).expect_err("even an unreachable break targets the outer loop");
    assert_eq!(diagnostic.code, "E-GO0-RETURN");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("return.paths"));
}

#[test]
fn test_go0_03_value_function_requires_a_terminating_last_statement() {
    let source = "package main
func main() {}
func value() int {
    return 1
    var unused int
}";
    let diagnostic = lower(source).expect_err("the last non-empty statement must terminate");
    assert_eq!(diagnostic.code, "E-GO0-RETURN");
    assert_eq!(diagnostic.constraint_id.as_deref(), Some("return.paths"));
}

#[test]
fn test_go0_01_accepts_explicit_semicolons_and_bare_return() {
    let response = build("package main; func main() { return }; ");

    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
    assert!(response.result["language_result"].is_null());
}

#[test]
fn test_go0_01_comments_preserve_semicolon_insertion() {
    let response = build("package main /* comment\n */ func main() { return // end\n}");

    assert_eq!(response.status, Status::Ok, "{:?}", response.diagnostics);
}

#[test]
fn test_go0_01_rejects_missing_package_separator_at_func() {
    let source = "package main /* comment */ func main() {}";
    let response = build(source);

    assert_eq!(response.status, Status::Failed);
    assert_eq!(response.diagnostics[0].code, "E-GO0-SYNTAX");
    let span = response.diagnostics[0].primary.as_ref().unwrap();
    assert_eq!(span.file, "main.go0");
    assert_eq!(&source[span.start..span.end], "func");
}

#[test]
fn test_go0_01_rejects_newline_before_function_body() {
    let source = "package main\nfunc main()\n{}\n";
    let response = build(source);

    assert_eq!(response.status, Status::Failed);
    let span = response.diagnostics[0].primary.as_ref().unwrap();
    assert_eq!(span.file, "main.go0");
    assert_eq!(span.start, source.find(")\n").unwrap() + 1);
    assert_eq!(span.end, span.start);
}

#[test]
fn test_go0_01_lexical_diagnostic_spans_the_whole_utf8_character() {
    let source = "package main\nfunc main() { \u{00e9} }\n";
    let response = build(source);

    assert_eq!(response.status, Status::Failed);
    let span = response.diagnostics[0].primary.as_ref().unwrap();
    assert_eq!(span.file, "main.go0");
    assert_eq!(&source[span.start..span.end], "\u{00e9}");
}

fn capture(name: &str, source: &str) -> CapturedFile {
    CapturedFile {
        logical_path: name.to_owned(),
        bytes: source.as_bytes().to_vec(),
        digest: digest_bytes(source.as_bytes()),
    }
}

fn lower(source: &str) -> Result<utiny_compiler::ir::ProgramIr, Box<utiny_compiler::Diagnostic>> {
    lower_main(
        &capture("main.go0", source),
        "utiny-vm32-v1",
        "test-go0-snapshot",
    )
}

fn run(source: &str) -> RunOutcome {
    let program = lower(source).expect("valid Go0 source must lower");
    let verified = verify_ir_go0(program).expect("lowered Go0 IR must verify");
    execute(&verified, RunLimits { max_steps: 128 }).expect("Go0 program must terminate normally")
}

#[test]
fn test_ir_04_go0_typed_i32_addition_wraps_at_runtime() {
    assert_eq!(
        run("package main
func main() {
    var value int = 2147483647
    value = value + 1
    if value == -2147483648 { return }
    var zero int
    value = value / zero
}"),
        RunOutcome::Unit
    );
}

#[test]
fn test_ir_04_go0_typed_unary_operations_and_constant_comparisons() {
    let source = "package main
func main() {
    minimum := -2147483648
    negated := -(+minimum)
    signsMatch := negated == minimum
    constantsHold := !false && (1 != 2) && (-2 < -1) && (2 <= 2) &&
        (1 > -1) && (1 >= 1) && (true == true) && (false != true) &&
        (false || false == false)
    if constantsHold && signsMatch {
        return
    } else {
        zero := 0
        zero = 1 / zero
    }
}";

    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_ir_04_go0_comparison_preserves_left_value_across_short_circuit() {
    let source = "package main
func main() {
    var zero int
    var skip bool
    left := true
    matches := left == !(skip && (1 / zero == 0))
    if matches { return }
    zero = 1 / zero
}";

    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_ir_04_go0_comparison_evaluates_left_operand_before_branching_right() {
    let source = "package main
func main() {
    var zero int
    var skip bool
    if (1 / zero == 0) == (skip || 1 % zero == 0) { return }
}";
    let program = lower(source).expect("valid comparison must lower");
    let verified = verify_ir_go0(program).expect("comparison control flow must verify");
    let error = execute(&verified, RunLimits::default()).expect_err("left operand must fault");

    assert_eq!(error.code, "E-VM-DIVIDE-BY-ZERO");
    let span = error.primary.expect("operator span");
    assert_eq!(&source[span.start..span.end], "/");
}

#[test]
fn test_ir_04_go0_bool_conditions_and_short_circuit() {
    assert_eq!(
        run("package main
func main() {
    var zero int
    var skip bool
    if skip && 1 / zero == 0 {
        zero = 1 / zero
    } else if !skip || 1 / zero == 0 {
        return
    }
    zero = 1 / zero
}"),
        RunOutcome::Unit
    );
}

#[test]
fn test_ir_04_go0_rejects_integer_if_condition() {
    let source = "package main\nfunc main() { if 1 { return } }";
    let error = lower(source).expect_err("Go0 requires a boolean condition");

    assert_eq!(error.code, "E-GO0-TYPE");
    let span = error.primary.unwrap();
    assert_eq!(&source[span.start..span.end], "1");
}

#[test]
fn test_ir_04_go0_constant_is_checked_when_materialized() {
    let source = "package main\nfunc main() { n := 2147483647 + 1 }";
    let error = lower(source).expect_err("untyped constant does not wrap on materialization");
    assert_eq!(error.code, "E-GO0-CONST-RANGE");

    assert_eq!(
        run("package main
func main() {
    n := 2147483647 + 1 - 2147483647
    if n == 1 { return }
    var zero int
    n = n / zero
}"),
        RunOutcome::Unit
    );
}

#[test]
fn test_ir_04_go0_relational_and_equality_operators_are_left_associative() {
    let source = "package main\nfunc main() { if 1 == 2 < 3 { return } }";
    let error = lower(source).expect_err("the left operand of < is the bool result of ==");

    assert_eq!(error.code, "E-GO0-TYPE");
    let span = error
        .primary
        .expect("type error points to the left operand");
    assert_eq!(&source[span.start..span.end], "1 == 2");
}

#[test]
fn test_ir_04_go0_constants_can_exceed_i128_before_materialization() {
    let source = "package main
func main() {
    sum := 340282366920938463463374607431768211456 - 340282366920938463463374607431768211455
    quotient := -340282366920938463463374607431768211455 / 113427455640312821154458202477256070486
    remainder := -340282366920938463463374607431768211455 % 113427455640312821154458202477256070486 + 113427455640312821154458202477256070482
    product := (340282366920938463463374607431768211456 * 340282366920938463463374607431768211456) / 340282366920938463463374607431768211456 - 340282366920938463463374607431768211456
    if sum == 1 && quotient == -2 && remainder == -1 && product == 0 { return }
    var zero int
    zero = 1 / zero
}";
    assert_eq!(run(source), RunOutcome::Unit);
}

#[test]
fn test_ir_04_go0_constant_zero_divisor_fails_even_in_short_circuited_branch() {
    let source = "package main\nfunc main() { if false && 1 / 0 == 0 { return } }";
    let error = lower(source).expect_err("Go0 statically checks a constant zero divisor");

    assert_eq!(error.code, "E-GO0-DIV-ZERO");
}

#[test]
fn test_ir_04_go0_runtime_divide_by_zero_points_to_operator() {
    let source = "package main\nfunc main() { var z int; z = 1 / z }";
    let ir = verify_ir_go0(lower(source).expect("runtime divisor must compile"))
        .expect("lowered Go0 IR must verify");
    let error = execute(&ir, RunLimits::default()).expect_err("division by zero must fault");

    assert_eq!(error.code, "E-VM-DIVIDE-BY-ZERO");
    let span = error
        .primary
        .expect("runtime fault must carry an operator span");
    assert_eq!(span.file, "main.go0");
    assert_eq!(&source[span.start..span.end], "/");
}
