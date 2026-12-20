//! r14 card 11: a GNU statement expression's final-expression result must
//! not leak out of a non-braced control-flow body. In
//! `({ if (cond) expr; })` the `expr;` sees the `}` of the statement
//! expression as its next token; without a substatement depth increment it
//! was mistaken for the statement expression's final value and stayed on the
//! operand stack across the `if` block's Jump (E-IR-SHAPE). Kernel
//! pr_warn_ratelimited/printk expand to nested statement expressions where
//! the inner `printk(...)` sits in `if (__ratelimit(&_rs)) printk(...);`.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

#[test]
fn statement_expr_if_body_expression_does_not_leak_stack_value() {
    let src = "\
static int side(int x) { return x + 1; }
static int log_like(int x) {
    ({ if (x) side(x); });
    return 0;
}
int main(void) { return log_like(5); }
";
    check_clean("stmt-expr-if", src);
    assert_eq!(native_exit("stmt-expr-if", src), 0);
}

#[test]
fn statement_expr_nested_stmt_expr_if_body() {
    let src = "\
static int side(int x) { return x + 1; }
static void log_like(int x) {
    ({ if (x) ({ side(x); }); });
}
static void loop_like(int x) {
    ({ while (x) side(x); });
}
int main(void) { return 0; }
";
    check_clean("stmt-expr-nested-if", src);
    assert_eq!(native_exit("stmt-expr-nested-if", src), 0);
}
