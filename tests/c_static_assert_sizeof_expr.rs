//! W9L-E2 (optional add-on, not a kernel wall): a block-scope
//! `_Static_assert` condition may hold `sizeof` of an expression (C11
//! 6.5.3.4: the operand is not evaluated, only its static type counts):
//! `sizeof(p->next)`, `sizeof(((struct cb *)0)->func)`, `sizeof(x)` for a
//! local declared inside the same statement expression.
//! Root cause: the two function-body sites handed the whole statement to the
//! declaration channel's `parse_static_assert_decl`, whose constant parser
//! folds only `sizeof(IDENT)` (through the local-type mirror) and
//! `sizeof(*E)`; a member access reported `E-C11-SYNTAX: expected symbol )`.
//!
//! Kernel impact is zero (RP14, 2026-12-19): the kernel's
//! `compiletime_assert` is a `do { ... } while (0)` around a `__noreturn`
//! external call, not a `_Static_assert` (compiler_types.h:673-701), and
//! none of the 24 RP14 TUs with `expected symbol )` mentions `READ_ONCE`.
//! The assert-before-read macro below is a synthetic shape, not the kernel's
//! `READ_ONCE`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below exits 0, and both negative asserts are
//! `error: static assertion failed`.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"struct s { struct s *next; int v; };
struct callback_head { struct callback_head *next; void (*func)(struct callback_head *); };

/* A synthetic assert-before-read shape: an assert macro built on _Static_assert (the kernel's
 * compiletime_assert is not one, see the module doc), applied to the operand of a volatile read. */
#define __native_word(t) (sizeof(t) == sizeof(char) || sizeof(t) == sizeof(short) || \
			 sizeof(t) == sizeof(int) || sizeof(t) == sizeof(long))
#define assert_word_sized(t) \
	_Static_assert(__native_word(t) || sizeof(t) == sizeof(long long), "unsupported access size")
#define read_checked(x) \
	({ \
		assert_word_sized(x); \
		*(const volatile typeof(x) *)&(x); \
	})

int a_block_scope(struct s *p)
{
	_Static_assert(sizeof(p->next) == sizeof(void *) || sizeof(p->next) == 4, "m");
	return (int)sizeof(p->next);
}
int d_in_stmt_expr_member(struct s *p)
{
	int r = ({ _Static_assert(sizeof(p->next) == sizeof(void *), "m"); 1; });
	return r;
}
int f_stmt_expr_with_decl(struct s *p)
{
	int r = ({ struct s *q = p; _Static_assert(sizeof(q) == sizeof(void *), "m"); 2; });
	return r;
}
int g_assert_fnptr_member(void)
{
	struct cb { int a; void (*func)(struct cb *); };
	_Static_assert(sizeof(((struct cb *)0)->func) == sizeof(void *), "m");
	return 3;
}
struct callback_head *k_read_checked(struct callback_head *rhp) { return read_checked(rhp->next); }

int main(void)
{
	struct s n = { 0, 1 };
	struct s s = { &n, 2 };
	struct callback_head c = { 0, 0 };
	int r = 0;
	r += a_block_scope(&s) != (int)sizeof(void *);
	r += d_in_stmt_expr_member(&s) != 1;
	r += f_stmt_expr_with_decl(&s) != 2;
	r += g_assert_fnptr_member() != 3;
	r += k_read_checked(&c) != 0;
	return r;
}
"#;

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, profile: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, profile, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run_in(tag: &str, profile: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, profile, true))
        .unwrap_or_else(|e| {
            panic!(
                "{tag} must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("{tag}: expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 0,
    }
}

/// `sizeof` of a member access, of a member inside a statement expression,
/// of a local declared in that statement expression, of a function-pointer
/// member reached through a cast, and the assert-before-read macro: all
/// pass check and the functions still run.
#[test]
fn block_scope_asserts_on_sizeof_expressions_pass() {
    assert_eq!(
        vm_run_in("w9le2_vm", NATIVE, PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
    let (ok, diags) = check_in("w9le2_check", NATIVE, PROGRAM);
    assert!(
        ok,
        "`_Static_assert(sizeof(<expression>))` in a function body must pass check:\n{}",
        diags.join("\n")
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn asserts_on_sizeof_expressions_run_natively() {
    let p = TempProject::new("w9le2_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9le2_native"),
        "w9le2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The folded size is the operand's real size: a false assertion on a member
/// expression is still reported.
#[test]
fn a_false_assertion_on_a_member_expression_is_reported() {
    let (ok, diags) = check_in(
        "w9le2_false",
        NATIVE,
        "struct s { struct s *next; int v; };\n\
         int a(struct s *p) { _Static_assert(sizeof(p->next) == 1, \"one byte\"); return 0; }\n",
    );
    assert!(!ok, "a false static assertion must fail check");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-STATIC-ASSERT]") && d.contains("one byte")),
        "expected E-C11-STATIC-ASSERT with the message; got:\n{}",
        diags.join("\n")
    );
}

/// `sizeof` yields `size_t`: `-1 < sizeof(p->next)` compares as unsigned
/// long and is false, as clang reports it.
#[test]
fn a_folded_sizeof_keeps_the_signedness_of_size_t() {
    let (ok, diags) = check_in(
        "w9le2_signed",
        NATIVE,
        "struct s { struct s *next; int v; };\n\
         int a(struct s *p) { _Static_assert(-1 < sizeof(p->next), \"unsigned\"); return 0; }\n",
    );
    assert!(
        !ok,
        "`-1 < sizeof(...)` is false in C: the assert must fail"
    );
    assert!(
        diags.iter().any(|d| d.starts_with("[E-C11-STATIC-ASSERT]")),
        "expected E-C11-STATIC-ASSERT; got:\n{}",
        diags.join("\n")
    );
}
