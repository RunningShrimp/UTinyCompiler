//! W9M-4a (regression of W9L-E2, r11 acceptance matrix row `w9e_e1`): the
//! result type of a conditional operator with two pointer operands.
//!
//! C11 6.5.15p6: a null pointer constant takes the other operand's type.
//! clang 21.1.8 `-std=gnu11` and `-std=c11 -pedantic` (x86_64, probe
//! 2026-12-19) type the remaining `void *` / object-pointer mix as `void *`:
//! `sizeof(*(c ? p : (int *)q))` is 1, `sizeof(*(c ? (void *)0 : (int *)q))`
//! is 4, and `(void *)(c * 0)` is not a null pointer constant because `c` is
//! not a constant expression.
//!
//! Root cause: the body's static typer and the ternary lowering both picked
//! the object-pointer type over `void *` and did so before the null pointer
//! constant rule. W9L-E2 hands a `sizeof(<expression>)` of a function-body
//! `_Static_assert` to that static typer, so the kernel's `__is_constexpr`
//! (include/linux/const.h), which tells a constant from a non-constant
//! operand by exactly this rule, read every operand as constant: a valid
//! program was rejected (`E-C11-STATIC-ASSERT`) and a false assertion
//! passed.
//!
//! The size of the `void *` result's dereference is 1 only through the GNU
//! rule that a `void`-typed `sizeof` operand has size 1 (clang 21.1.8
//! `-std=gnu11`; `-std=c11 -pedantic` warns `-Wpointer-arith`), which the
//! file-scope constant evaluator already applied and the body channel did
//! not (`E-TYPE-INCOMPLETE` in a value context).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// include/linux/const.h, verbatim.
const IS_CONSTEXPR: &str = "#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))\n";

const PROGRAM: &str = r#"#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
#define const_true(x) __builtin_choose_expr(__is_constexpr(x), x, false)
#define false 0

int a_non_const_operand_is_not_constexpr(int l, int h)
{
	_Static_assert(!__is_constexpr((l) > (h)), "const!");
	return l + h;
}
int b_const_operand_is_constexpr(int l)
{
	_Static_assert(__is_constexpr(1 + 2), "not const");
	_Static_assert(!__is_constexpr(l), "const!");
	return const_true(7) + const_true(l);
}
int c_pointer_result_types(int c, void *p, int *q)
{
	_Static_assert(sizeof(*(c ? p : (int *)q)) == 1, "void * over an object pointer");
	_Static_assert(sizeof(*(c ? (int *)q : p)) == 1, "either branch");
	_Static_assert(sizeof(*(c ? (void *)0 : (int *)q)) == 4, "a null pointer constant");
	_Static_assert(sizeof(*(8 ? (void *)(c * 0) : (int *)q)) == 1, "not a null pointer constant");
	_Static_assert(sizeof(*(8 ? (void *)(0l * 0l) : (int *)q)) == 4, "an ICE times zero");
	return _Generic(c ? p : (int *)q, void *: 1, int *: 2, default: 0)
	     + 10 * _Generic(c ? (void *)0 : (int *)q, void *: 1, int *: 2, default: 0)
	     + 100 * _Generic(c ? (void *)(c * 0) : (int *)q, void *: 1, int *: 2, default: 0);
}
int d_sizeof_void_operand(int c, void *p, int *q)
{
	/* GNU: the size of a void-typed operand (a dereferenced void *) is 1 */
	return (sizeof(*(void *)p) == 1) + (sizeof(*(c ? p : (int *)q)) == 1)
	     + (sizeof(*(8 ? p : (int *)q)) == 1) + (sizeof(*(c ? (void *)0 : (int *)q)) == 4);
}
int e_cast_of_a_constant(void)
{
	/* C11 6.6p6: an integer cast of an integer constant is a constant */
	int i = (char)300;
	unsigned u = (unsigned char)-1;
	int *p = (int *)(long)0;
	return (i != 44) + (u != 255) + (p != 0)
	     + (sizeof(*(8 ? (void *)((long)(1 + 2) * 0l) : (int *)8)) != 4);
}
int f_qualifier_union(const int *cp, int c)
{
	/* C11 6.5.15p6: a void * branch wins with the union of both pointees'
	 * qualifiers: `1 ? cp : (void *)4` is `const void *` (clang 21.1.8),
	 * so the kernel's to_cpumask macro (const unsigned long * against
	 * (void *)sizeof(...) inside an explicit cast) is valid C. */
	const void *cv = 1 ? cp : (void *)4;
	int r = (cv != 0) ? 0 : 1;
	r += 10 * (_Generic(c ? cp : (void *)4, const void *: 1, void *: 2, default: 0) == 1 ? 0 : 1);
	r += 100 * (_Generic(c ? (void *)4 : cp, const void *: 1, void *: 2, default: 0) == 1 ? 0 : 1);
	r += 1000 * (_Generic(c ? cp : (void *)0, const int *: 1, void *: 2, default: 0) == 1 ? 0 : 1);
	return r;
}
int main(void)
{
	int v = 3;
	return a_non_const_operand_is_not_constexpr(1, 2) != 3
	    || b_const_operand_is_constexpr(5) != 7
	    || c_pointer_result_types(0, &v, &v) != 121
	    || d_sizeof_void_operand(0, &v, &v) != 4
	    || e_cast_of_a_constant() != 0
	    || f_qualifier_union(&v, 0) != 0;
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

/// A non-constant operand of `__is_constexpr` is 0, a constant one is 1,
/// and the pointer result types are the ones clang reports: the program
/// passes check and the `_Generic` selections give 1 + 10 * 2 + 100 * 1.
#[test]
fn pointer_conditional_types_match_clang() {
    assert_eq!(
        vm_run_in("w9m4a_vm", PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
    let (ok, diags) = check_in("w9m4a_check", PROGRAM);
    assert!(
        ok,
        "the program is valid C and must pass check:\n{}",
        diags.join("\n")
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn pointer_conditional_types_run_natively() {
    let p = TempProject::new("w9m4a_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "w9m4a_native"),
        "w9lb4-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The fix does not merely accept everything: `__is_constexpr` of a
/// non-constant operand is 0, so asserting it is true still fails.
#[test]
fn is_constexpr_of_a_non_constant_operand_is_zero() {
    let (ok, diags) = check_in(
        "w9m4a_fires",
        format!(
            "{IS_CONSTEXPR}int a(int l, int h) {{ _Static_assert(__is_constexpr((l) > (h)), \"fires\"); return 0; }}\n"
        )
        .as_str(),
    );
    assert!(!ok, "a false static assertion must fail check");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-STATIC-ASSERT]") && d.contains("fires")),
        "expected E-C11-STATIC-ASSERT with the message; got:\n{}",
        diags.join("\n")
    );
}

/// `void *` wins only over an object pointer: asserting the old (wrong)
/// size of the dereferenced result still fails.
#[test]
fn an_object_pointer_result_type_is_still_reported_as_false() {
    for (tag, src) in [
        (
            "w9m4a_four",
            "int a(int c, void *p, int *q) { _Static_assert(sizeof(*(c ? p : (int *)q)) == 4, \"four\"); return 0; }\n",
        ),
        (
            "w9m4a_one",
            "int a(int c, int *q) { _Static_assert(sizeof(*(c ? (void *)0 : (int *)q)) == 1, \"one\"); return 0; }\n",
        ),
    ] {
        let (ok, diags) = check_in(tag, src);
        assert!(!ok, "{tag}: a false static assertion must fail check");
        assert!(
            diags.iter().any(|d| d.starts_with("[E-C11-STATIC-ASSERT]")),
            "{tag}: expected E-C11-STATIC-ASSERT; got:\n{}",
            diags.join("\n")
        );
    }
}

/// The size 1 of a void-typed operand is the GNU extension: the strict
/// profile (`c11/0.3`) keeps rejecting `sizeof` of it.
#[test]
fn the_strict_profile_still_rejects_sizeof_a_void_operand() {
    let p = TempProject::new("w9m4a_strict");
    p.write(
        "main.c",
        "int a(void *p) { return sizeof(*(void *)p); }\nint main(void) { return a(0); }\n",
    );
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let res = Session::new().check(
        &ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest"),
    );
    assert!(
        !res.ok
            && res
                .diagnostics
                .iter()
                .any(|d| d.code == "E-TYPE-INCOMPLETE"),
        "strict profile: {:#?}",
        res.diagnostics
    );
}
