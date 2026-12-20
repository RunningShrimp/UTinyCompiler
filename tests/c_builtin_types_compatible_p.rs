//! `__builtin_types_compatible_p(type1, type2)` (W9-D): GNU type-compatibility
//! predicate behind the kernel `nospec-branch.h` / `static_branch_*` shapes
//! and `__same_type` (linux/bitops.h). The constant-expression channel
//! (`_Static_assert`, array lengths) already folds it; this card adds the
//! body-expression channel (function-body lowering dispatch).
//!
//! Reference values pinned against `clang 21.1.8 -std=gnu11 -O0` (measured
//! 2026-12-19, scripts w9d-clang*.sh, report in fix/w9d/): int/int=1,
//! int/long=0, int/unsigned int=0, char/signed char=0, `char *`/`const char *`=0
//! (pointee quals count), `const int`/int=1 (top-level quals ignored),
//! int[5]/int[]=1 (C11 6.2.7 composite), int[5]/`int *`=0, typedef/int=1,
//! struct SA/struct SB (different tags)=0, struct SA/struct SA=1,
//! typedef struct SA SA2; SA2/struct SA=1, enum/int=0, enum/enum=1,
//! union/union=1, void/void=1, `int * const`/`int *`=1, and `typeof(lvalue)`
//! drops top-level qualifiers: typeof(const lvalue)/T=1, typeof(volatile
//! lvalue)/int=1, typeof(*&(&w)->key)/struct S=1.
//! Strict TDD (R2): the body-channel cases must FAIL before the fix
//! (E-C11-SYNTAX "expected expression" at the first type argument).

mod common;

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

const MANIFEST: &str = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#;

fn project(tag: &str) -> TempProject {
    let path = std::env::temp_dir().join(format!(
        "utiny-types-compatible-p-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create temp dir");
    TempProject(path)
}

fn build_vm(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    p.write("project.json", MANIFEST);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

/// Builds and returns the process exit status the VM oracle produces.
fn vm_rc(p: &TempProject, src: &str, tag: &str) -> i32 {
    let outcome = build_vm(p, src).unwrap_or_else(|e| panic!("{tag} must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("{tag}: expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default())
        .unwrap_or_else(|e| panic!("{tag}: VM must run: {e:?}"));
    exec.values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("{tag}: expected i32 return value"))
}

fn check_error_diagnostics(p: &TempProject, src: &str) -> Vec<Diagnostic> {
    p.write("main.c", src);
    p.write("project.json", MANIFEST);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect_err("must fail")
        .diagnostics
}

/// TEST-W9D-1: constant contexts keep folding (existing const channel must
/// not regress): `_Static_assert` in the ==1 and ==0 shapes clang 21 confirms,
/// plus the array-length form `int a[__builtin_types_compatible_p(int, long) + 3]`
/// (clang: sizeof(a)==12).
#[test]
fn const_context_static_assert_and_array_length() {
    let p = project("const");
    let src = [
        "typedef int myint;",
        "struct SA { int x; };",
        "struct SB { int x; };",
        "_Static_assert(__builtin_types_compatible_p(int, int) == 1, \"a1\");",
        "_Static_assert(__builtin_types_compatible_p(int, long) == 0, \"a2\");",
        "_Static_assert(__builtin_types_compatible_p(struct SA, struct SA) == 1, \"a3\");",
        "_Static_assert(__builtin_types_compatible_p(struct SA, struct SB) == 0, \"a4\");",
        "_Static_assert(__builtin_types_compatible_p(myint, int) == 1, \"a5\");",
        "_Static_assert(__builtin_types_compatible_p(const int, int) == 1, \"a6\");",
        "_Static_assert(__builtin_types_compatible_p(char *, const char *) == 0, \"a7\");",
        "int arr[__builtin_types_compatible_p(int, long) + 3];",
        "int main(void) {",
        "    if (sizeof(arr) != 3 * sizeof(int)) return 1;",
        "    return 0;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &src, "tcp-const"), 0);
}

/// TEST-W9D-2: `if` condition with a compatible `typeof(*p)` (true) and an
/// incompatible pair (false); clang gnu11: rc=1 / rc=2.
#[test]
fn body_if_condition_true_and_false() {
    let p = project("if-t");
    let yes = [
        "struct S { int m; };",
        "int main(void) {",
        "    struct S s = {1};",
        "    struct S *p = &s;",
        "    int r = 0;",
        "    if (__builtin_types_compatible_p(typeof(*p), struct S))",
        "        r = 1;",
        "    else",
        "        r = 2;",
        "    return r;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &yes, "tcp-if-true"), 1);

    // Different declared tag: the condition folds to false (clang: rc=2).
    let no = [
        "struct S { int m; };",
        "struct T { int m; };",
        "int main(void) {",
        "    struct S s = {1};",
        "    struct S *p = &s;",
        "    int r = 0;",
        "    if (__builtin_types_compatible_p(typeof(*p), struct T))",
        "        r = 1;",
        "    else",
        "        r = 2;",
        "    return r;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &no, "tcp-if-false"), 2);
}

/// TEST-W9D-3 (lesson d): a constant `if` condition does NOT let the lowering
/// skip type checking of either branch — a real type error in a dead branch
/// must still be reported (clang rejects both shapes).
#[test]
fn body_dead_branch_type_errors_still_reported() {
    let p = project("dead-then");
    // Condition folds to 0, so the then-branch never runs — but clang still
    // rejects the undeclared call inside it.
    let src = [
        "int main(void) {",
        "    int r = 0;",
        "    if (__builtin_types_compatible_p(int, long))",
        "        r = undeclared_dead_helper(1, 2);",
        "    return r;",
        "}",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, &src);
    assert!(
        diags.iter().any(|d| d.code == "E-C11-DECLARATION"),
        "type error in a dead branch of a constant if must still be reported: {diags:?}"
    );
}

/// TEST-W9D-4: value matrix in body expressions — the return status is a
/// bitmask of the clang-measured rows; VM and native (`c11-emit`) exit codes
/// must both equal the clang -std=gnu11 -O0 result (255).
#[test]
fn body_value_matrix_matches_clang_vm_and_native() {
    let p = project("matrix");
    let src = [
        "typedef int myint;",
        "typedef struct TA TB;",
        "struct TA { int x; };",
        "struct TD { int x; };",
        "enum E1 { E1_A };",
        "union U1 { int a; };",
        "int main(void) {",
        "    int s = 0;",
        "    s += __builtin_types_compatible_p(int, int);                 /* 1 */",
        "    s += 2 * __builtin_types_compatible_p(const int, int);       /* 1 */",
        "    s += 4 * __builtin_types_compatible_p(int[5], int[]);        /* 1 */",
        "    s += 8 * __builtin_types_compatible_p(myint, int);           /* 1 */",
        "    s += 16 * __builtin_types_compatible_p(TB, struct TA);       /* 1 */",
        "    s += 32 * __builtin_types_compatible_p(int * const, int *);  /* 1 */",
        "    s += 64 * __builtin_types_compatible_p(union U1, union U1);  /* 1 */",
        "    s += 128 * __builtin_types_compatible_p(void, void);         /* 1 */",
        "    s += 256 * __builtin_types_compatible_p(int, long);          /* 0 */",
        "    s += 512 * __builtin_types_compatible_p(int, unsigned int);  /* 0 */",
        "    s += 1024 * __builtin_types_compatible_p(char, signed char); /* 0 */",
        "    s += 2048 * __builtin_types_compatible_p(char *, const char *); /* 0 */",
        "    s += 4096 * __builtin_types_compatible_p(struct TA, struct TD); /* 0 */",
        "    s += 8192 * __builtin_types_compatible_p(enum E1, int);      /* 0 */",
        "    s += 16384 * __builtin_types_compatible_p(int[5], int *);    /* 0 */",
        "    s += 32768 * __builtin_types_compatible_p(struct TA, union U1); /* 0 */",
        "    return s;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &src, "tcp-matrix-vm"), 255, "VM oracle value");
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "tcp-matrix-native"),
        "native",
    );
    assert_eq!(run.exit_code, 255, "native c11-emit value");
}

/// TEST-W9D-5: negative forms stay diagnosed (clang: "unknown type name 'x'"
/// / "type trait requires 2 arguments") — a clear diagnostic, never a panic.
#[test]
fn body_negative_expression_arg_and_arity() {
    let p = project("neg-expr");
    let expr_arg = [
        "int main(void) {",
        "    int x = 0;",
        "    return __builtin_types_compatible_p(x, int) ? 1 : 2;",
        "}",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, &expr_arg);
    assert!(
        diags.iter().any(|d| d.code.starts_with("E-")),
        "expression instead of a type name must produce an error diagnostic: {diags:?}"
    );

    let p2 = project("neg-arity");
    let one_arg = "int main(void) { return __builtin_types_compatible_p(int) ? 1 : 2; }";
    let diags = check_error_diagnostics(&p2, one_arg);
    assert!(
        diags.iter().any(|d| d.code.starts_with("E-")),
        "one-argument call must produce an error diagnostic: {diags:?}"
    );
}

/// TEST-W9D-6: the kernel `static_branch` shape (w9s_16, nospec-branch.h
/// expansion body): `__builtin_expect(!!(({ if (!__builtin_types_compatible_p(
/// typeof(*&(&w)->key), struct static_key)) __builtin_unreachable(); 1; })), 1)`
/// — clang gnu11: rc=1. Also pins that `__builtin_unreachable()` as an if
/// branch *statement* is void and lowers to balanced IR (it used to report a
/// fake Int value and trip E-IR-SHAPE once this shape stopped failing at
/// parse time). The `w` object keeps static storage but lives in block scope:
/// a *file-scope* mutable global cell is a known native-channel limit
/// (E-LIR-UNSUPPORTED-INST, measured 2026-12-19) unrelated to this builtin.
#[test]
fn stmt_expr_typeof_member_shape() {
    let p = project("w9s16");
    let src = [
        "struct static_key { int k; };",
        "struct wrapper { struct static_key key; };",
        "int f(void) {",
        "    static struct wrapper w = {{0}};",
        "    return __builtin_expect(!!(({ if (!__builtin_types_compatible_p(typeof(*&(&w)->key), struct static_key)) __builtin_unreachable(); 1; })), 1);",
        "}",
        "int main(void) { return f(); }",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &src, "tcp-w9s16-vm"), 1, "VM value");
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "tcp-w9s16-native"),
        "native",
    );
    assert_eq!(run.exit_code, 1, "native c11-emit value");
}

/// TEST-W9D-7 (lesson a): with an earlier error in the same TU the body
/// lowering stops emitting IR, but the new builtin must neither panic nor add
/// a spurious "expected expression" diagnostic of its own.
#[test]
fn earlier_error_tu_no_panic_no_extra_diagnostic() {
    let p = project("poisoned");
    let src = [
        "int main(void) {",
        "    int q = 0;",
        "    q = undeclared_early_var;",
        "    if (__builtin_types_compatible_p(int, int)) q = 2;",
        "    return q;",
        "}",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, &src);
    assert!(!diags.is_empty(), "the earlier error must survive");
    assert!(
        diags
            .iter()
            .all(|d| !d.message.contains("expected expression")),
        "the builtin call must not add a spurious syntax error after an earlier error: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "E-C11-DECLARATION"),
        "the original undeclared-name error must survive unchanged: {diags:?}"
    );
}

/// TEST-W9D-8 (lesson b): the same construct in unreachable code (after
/// return) must not panic and must not misreport — clang gnu11: rc=2
/// (with a warning only).
#[test]
fn unreachable_code_shape_no_panic() {
    let p = project("unreach");
    let src = [
        "int main(void) {",
        "    int r = 2;",
        "    return r;",
        "    if (__builtin_types_compatible_p(int, int)) r = 3;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &src, "tcp-unreach-vm"), 2, "VM value");
}

/// TEST-W9D-9: the strict c11/0.3 profile keeps rejecting the builtin in body
/// position with a clear diagnostic (baseline 2026-12-19 measured:
/// E-C11-SYNTAX on the type-name-as-expression parse; must not become an
/// accepted build), while its _Static_assert use stays accepted
/// (c_gnu_builtins_constexpr.rs TEST-C-BUILTIN-09 covers that side).
#[test]
fn strict_c11_profile_body_still_rejects() {
    let p = project("strict03");
    let src = "int main(void) { return __builtin_types_compatible_p(int, int) ? 0 : 1; }";
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#,
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let diags = match Session::new().build(&input) {
        Ok(_) => panic!("strict profile must keep rejecting the body builtin"),
        Err(report) => report.diagnostics,
    };
    assert!(
        !diags.is_empty() && diags.iter().all(|d| d.code.starts_with("E-")),
        "strict profile rejection must stay a clear diagnostic: {diags:?}"
    );
}

/// r16 card 4: an abstract function-pointer type argument
/// (`void (*)(struct pt_regs *)`) in `__builtin_types_compatible_p` parsed as
/// bare `void` because only pointer stars and array suffixes were parsed; the
/// kernel's DEFINE_IDTENTRY_SYSVEC static asserts then failed with
/// "expected symbol )" in every x86 IDTENTRY TU.
#[test]
fn abstract_function_pointer_type_arguments() {
    let p = project("fnptr-types");
    let src = [
        "struct pt_regs { int x; };",
        "static void handler(struct pt_regs *regs) { (void)regs; }",
        "_Static_assert(__builtin_types_compatible_p(typeof(&handler), void (*)(struct pt_regs *)), \"fp1\");",
        "_Static_assert(__builtin_types_compatible_p(typeof(&handler), void (*)(int)) == 0, \"fp2\");",
        "int main(void) {",
        "    _Static_assert(__builtin_types_compatible_p(typeof(&handler), void (*)(struct pt_regs *)), \"fp3\");",
        "    return __builtin_types_compatible_p(typeof(&handler), void (*)(struct pt_regs *)) ? 0 : 1;",
        "}",
    ]
    .join("\n");
    assert_eq!(vm_rc(&p, &src, "tcp-fnptr"), 0);
}
