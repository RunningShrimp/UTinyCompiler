//! W9M-1: an array in a condition position decays to a pointer to its
//! first element and is tested for being non-null (C11 6.3.2.1p3 with the
//! scalar-type rule of `if` / `while` / `for` / `!` / `?:` / `&&` / `||`),
//! 2026-12-19. Root cause: `lower_condition` (and the `!` operator) took the
//! operand's type from `lower_expr`, which yields the array type itself,
//! and `emit_scalar_to_bool` refused it with `E-TYPE-OPERATOR: non-scalar
//! expression cannot be used as condition` — for a member array and a local
//! array alike, address taken or not. The operand is now decayed first,
//! with the array-to-pointer conversion every value context already applies
//! (`emit_implicit_convert`); value-path arrays take it too, where
//! `lower_expr_decayed` (the address of the array) needs an addressable
//! local.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below compiles (warnings only:
//! `-Wpointer-bool-conversion` / `-Wtautological-pointer-compare`, which
//! state the same semantics) and exits 0. `utiny` r11 (a1f4ab8) rejected
//! every condition over an array member or a local array.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// An array member and a local array in every condition position — `if`,
/// `while`, `do`/`while`, `for`, `!`, the ternary condition and both sides
/// of `&&` / `||` — once on the value path (no address taken) and once on
/// the memory path (the addresses escape), where the comparison with 0 is
/// checked too; plus a row of a two-dimensional array, a union member
/// array and a `const` file-scope array, and an array member reached
/// through a pointer (already a pointer before the fix). A nonzero return
/// bit marks a wrong truth value.
const PROGRAM: &str = r#"struct S { int tag; char buf[8]; const char *ext; char *p; };
union U { int i; char c[4]; };
static const int g[2] = { 1, 2 };

/* an array member reached through a pointer */
static int arrows(struct S *q)
{
	int r = 0;
	if (q->buf) { r += 0; } else { r += 1; }
	while (q->buf) { break; }
	for (; q->buf; ) { break; }
	r += !q->buf;
	r += q->buf ? 0 : 1;
	r += (q->buf && 1) != 1;
	r += (0 || q->buf) != 1;
	r += (q->buf == 0) != 0;
	r += (q->buf != 0) != 1;
	return r;
}

int main(void)
{
	int r = 0;
	/* value path: no address is ever taken */
	{
		struct S s;
		union U u;
		int a[2];
		int m[2][2];
		if (s.buf) { r += 0; } else { r += 1; }
		if (a) { r += 0; } else { r += 1; }
		if (m[0]) { r += 0; } else { r += 1; }
		if (u.c) { r += 0; } else { r += 1; }
		if (g) { r += 0; } else { r += 1; }
		while (s.buf) { break; }
		while (a) { break; }
		for (; s.buf; ) { break; }
		for (; a; ) { break; }
		do { break; } while (s.buf);
		do { break; } while (a);
		r += !s.buf;
		r += !a;
		r += s.buf ? 0 : 1;
		r += a ? 0 : 1;
		r += (s.buf && a) != 1;
		r += (0 || s.buf) != 1;
		r += (a && 1) != 1;
	}
	/* memory path: both addresses escape */
	{
		struct S m;
		struct S *self = &m;
		int b[2];
		int *pb = &b[0];
		(void)self;
		(void)pb;
		if (m.buf) { r += 0; } else { r += 1; }
		if (b) { r += 0; } else { r += 1; }
		while (m.buf) { break; }
		while (b) { break; }
		for (; m.buf; ) { break; }
		for (; b; ) { break; }
		do { break; } while (m.buf);
		do { break; } while (b);
		r += !m.buf;
		r += !b;
		r += m.buf ? 0 : 1;
		r += b ? 0 : 1;
		r += (m.buf && b) != 1;
		r += (0 || m.buf) != 1;
		r += (m.buf == 0) != 0;
		r += (m.buf != 0) != 1;
		r += (b == 0) != 0;
		r += (b != 0) != 1;
	}
	{
		struct S s;
		r += arrows(&s);
	}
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

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, NATIVE, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, NATIVE, true))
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

/// Every condition over an array is true (the pointer to its first
/// element is never null), on both paths.
#[test]
fn array_conditions_run_in_the_vm() {
    assert_eq!(
        vm_run_in("w9m1c_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong truth value"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn array_conditions_run_natively() {
    let p = TempProject::new("w9m1c_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9m1c_native"),
        "w9m1c-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The program passes `check` without a diagnostic.
#[test]
fn array_conditions_pass_check() {
    let (ok, diags) = check_in("w9m1c_check", PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// Only arrays decay: a struct operand is still refused as a condition.
#[test]
fn a_struct_operand_is_still_refused() {
    let (ok, diags) = check_in(
        "w9m1c_struct",
        "struct P { int x; };\n\
         int main(void)\n\
         {\n\
         \tstruct P p;\n\
         \tif (p) return 1;\n\
         \treturn 0;\n\
         }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-TYPE-OPERATOR]") && d.contains("non-scalar")),
        "expected the non-scalar condition diagnostic; got:\n{}",
        diags.join("\n")
    );
}
