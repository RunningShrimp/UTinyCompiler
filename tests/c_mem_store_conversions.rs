//! W9M-1: a simple assignment whose left-hand side is stored through
//! memory (an address-taken struct member, `*p`, `a[i]`) applies the
//! conversions of a value-path assignment (2026-12-19). Root cause: the
//! mem-store branch of `lower_assignment` lowered the right-hand side with
//! `lower_expr` and `emit_implicit_convert`, which does not recognise a
//! null pointer constant, while the value-path branch uses
//! `lower_expr_converted`; `s.ext = 0` reported `E-TYPE-ASSIGN: cannot
//! convert int to const char*`. The mem-store branch now uses
//! `lower_expr_converted` as well (compound assignments are unchanged).
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the programs below compile and exit 0. `utiny` r11
//! (a1f4ab8) rejected every store of a null pointer constant through
//! memory with `cannot convert int to <pointer type>`.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// Null pointer constants stored into pointer members through memory, an
/// array member decayed into a pointer member, the narrowing conversions
/// of a memory-path struct equal to those of a value-path struct, and the
/// same store through `a[i]` and `*p`. A nonzero return bit marks a wrong
/// value.
const PROGRAM: &str = r#"struct S { int tag; char buf[8]; const char *ext; char *p; };
struct N { int i; float f; char c; double d; long l; short s; };

int main(void)
{
	int r = 0;
	struct S s;
	struct S *self = &s;
	struct N n;
	struct N *pn = &n;
	struct N v;
	const char *names[2];
	const char **pp = &names[0];

	(void)self;
	(void)pn;
	(void)pp;
	s.tag = 7;
	s.ext = 0;
	r += s.ext != 0;
	s.ext = (void *)0;
	r += s.ext != 0;
	s.ext = "e";
	r += s.ext == 0;
	s.buf[0] = 3;
	s.p = s.buf;
	r += s.p != &s.buf[0];
	r += s.p[0] != 3;
	s.p = 0;
	r += s.p != 0;

	n.i = 3.75; n.c = 300; n.f = 2; n.d = 1.5; n.l = -1; n.s = 70000;
	v.i = 3.75; v.c = 300; v.f = 2; v.d = 1.5; v.l = -1; v.s = 70000;
	r += n.i != 3 || v.i != 3;
	r += n.c != 44 || v.c != 44;
	r += n.f != 2.0 || v.f != 2.0;
	r += n.d != 1.5 || v.d != 1.5;
	r += n.l != -1 || v.l != -1;
	r += n.s != 4464 || v.s != 4464;

	names[0] = "a";
	names[1] = "b";
	names[1] = 0;
	r += names[1] != 0;
	*pp = 0;
	r += names[0] != 0;
	return r;
}
"#;

/// A function-pointer member takes the null pointer constant the same way.
const PROGRAM_FP: &str = r#"struct FP { int (*fn)(void); int n; };

int main(void)
{
	struct FP fp;
	struct FP *pfp = &fp;
	(void)pfp;
	fp.n = 1;
	fp.fn = 0;
	return (fp.fn != 0) + (fp.n != 1);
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

/// The stores through memory land with the value-path conversions: null
/// (three spellings), the address of the array member's first element,
/// the truncated integer and float members equal to the value path's, and
/// the element / deref stores.
#[test]
fn mem_store_conversions_run_in_the_vm() {
    assert_eq!(
        vm_run_in("w9m1_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn mem_store_conversions_run_natively() {
    let p = TempProject::new("w9m1_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9m1_native"),
        "w9m1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The program passes `check` without a diagnostic.
#[test]
fn mem_store_conversions_pass_check() {
    let (ok, diags) = check_in("w9m1_check", PROGRAM);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// A function-pointer member takes the null pointer constant too.
#[test]
fn a_function_pointer_member_takes_the_null_pointer_constant() {
    let (ok, diags) = check_in("w9m1_fp_check", PROGRAM_FP);
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
    assert_eq!(
        vm_run_in("w9m1_fp_vm", PROGRAM_FP),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
}

/// Only a null pointer constant converts: any other integer is still
/// refused for a pointer member (clang: `incompatible integer to pointer
/// conversion`, an error).
#[test]
fn a_non_null_integer_is_still_refused_for_a_pointer_member() {
    let (ok, diags) = check_in(
        "w9m1_int",
        "struct S { const char *ext; };\n\
         int main(void)\n\
         {\n\
         \tstruct S s;\n\
         \tstruct S *self = &s;\n\
         \t(void)self;\n\
         \ts.ext = 1;\n\
         \treturn 0;\n\
         }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-TYPE-ASSIGN]") && d.contains("const char*")),
        "expected E-TYPE-ASSIGN against const char*; got:\n{}",
        diags.join("\n")
    );
}
