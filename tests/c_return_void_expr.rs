//! W9L-B2 (2026-12-19): `return <void expression>;` in a function whose return type is `void`.
//!
//! Kernel shape (RP14, r10): a `void` function forwarding to another `void` function with
//! `return f(args);` (`include/linux/ratelimit.h:21`, 468 translation units contain the error;
//! `include/linux/clockchips.h:201` is the first error of 4). r10 (`dc3d914a3c0d2b37`) rejects it with
//! `E-TYPE-RETURN: void function cannot return a value`.
//!
//! Reference: clang 21.1.8 compiles it in every mode (`-std=gnu11 -Wall -Wextra`: no diagnostic), and
//! under `-std=c11 -pedantic` warns `-Wpedantic: void function should not return void expression`
//! (probe `fix/w9lbd/probe/b2_matrix.c`, 2026-12-19): C11 6.8.6.4p1 does not allow a return statement
//! with an expression in a `void` function, this is a common extension. So the native (GNU) profile
//! accepts it and the strict profile keeps rejecting it.
//! Strict TDD (R2): the three "accepted" tests must FAIL before the fix; the three guards must stay
//! green before and after.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// `r` counts the side effects that did not happen; the program exits 0 when every `return`
/// statement evaluated its expression exactly once.
const MATRIX: &str = "static void bump(int *t) { (*t)++; }\n\
static void call_in_return(int *t) { return bump(t); }\n\
static void cast_to_void_in_return(int *t) { return (void)bump(t); }\n\
static void comma_in_return(int *t) { return (bump(t), bump(t)); }\n\
static void plain_return(int *t) { bump(t); return; }\n\
int main(void)\n\
{\n\
	int t = 0;\n\
	call_in_return(&t);\n\
	cast_to_void_in_return(&t);\n\
	comma_in_return(&t);\n\
	plain_return(&t);\n\
	/* 1 + 1 + 2 + 1 = 5 side effects in total */\n\
	return t == 5 ? 0 : 1 + t;\n\
}\n";

fn manifest_in(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn vm_exit(p: &TempProject, profile: &str, src: &str) -> i32 {
    let outcome = Session::new()
        .build(&manifest_in(p, profile, src))
        .unwrap_or_else(|e| {
            panic!(
                "must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 1,
    }
}

/// TEST-C-RETURN-VOID-01: the expression of `return e;` in a `void` function is evaluated for its
/// side effects (call, cast to `void`, comma), on the VM.
#[test]
fn void_expression_in_return_runs_its_side_effects_on_the_vm() {
    let p = TempProject::new("return-void-vm");
    assert_eq!(
        vm_exit(&p, NATIVE, MATRIX),
        0,
        "VM: 1 + t means t side effects happened, 5 expected"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn void_expression_in_return_runs_its_side_effects_natively() {
    let p = TempProject::new("return-void-native");
    Session::new()
        .build(&manifest_in(&p, NATIVE, MATRIX))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "return-void-native"),
        "return-void-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The same shapes pass `check`.
#[test]
fn void_expression_in_return_passes_check() {
    let p = TempProject::new("return-void-check");
    let res = Session::new().check(&manifest_in(&p, NATIVE, MATRIX));
    assert!(res.ok, "{:#?}", res.diagnostics);
}

/// Guard: a non-void expression is still a constraint violation.
#[test]
fn non_void_expression_in_void_function_stays_rejected() {
    for (name, src) in [
        (
            "constant",
            "static void g(int *p) { return 1; }\nint main(void) { int x = 0; g(&x); return 0; }\n",
        ),
        (
            "lvalue",
            "static void g(int *p) { return *p; }\nint main(void) { int x = 0; g(&x); return 0; }\n",
        ),
        (
            "call",
            "static int f(void) { return 1; }\nstatic void g(void) { return f(); }\nint main(void) { g(); return 0; }\n",
        ),
    ] {
        let p = TempProject::new("return-value-in-void");
        let res = Session::new().check(&manifest_in(&p, NATIVE, src));
        assert!(!res.ok, "{name}: must stay rejected");
        assert!(
            res.diagnostics.iter().any(|d| d.code == "E-TYPE-RETURN"
                && d.message.contains("void function cannot return a value")),
            "{name}: expected E-TYPE-RETURN, got {:#?}",
            res.diagnostics
        );
    }
}

/// Guard: a `void` expression is still not a value where the function returns one.
#[test]
fn void_expression_in_non_void_function_stays_rejected() {
    let p = TempProject::new("return-void-from-int");
    let res = Session::new().check(&manifest_in(
        &p,
        NATIVE,
        "static void f(int *p) { (*p)++; }\nstatic int g(int *p) { return f(p); }\nint main(void) { int x = 0; return g(&x); }\n",
    ));
    assert!(!res.ok, "a void call is not an int value");
}

/// Guard: ISO C11 does not allow it (clang `-pedantic` warns), so the strict profile keeps the error.
#[test]
fn strict_profile_keeps_rejecting_it() {
    let p = TempProject::new("return-void-strict");
    let res = Session::new().check(&manifest_in(
        &p,
        STRICT,
        "static void f(void) { }\nstatic void g(void) { return f(); }\nint main(void) { g(); return 0; }\n",
    ));
    assert!(
        res.diagnostics.iter().any(|d| d.code == "E-TYPE-RETURN"
            && d.message.contains("void function cannot return a value")),
        "strict profile: expected E-TYPE-RETURN, got {:#?}",
        res.diagnostics
    );
}
