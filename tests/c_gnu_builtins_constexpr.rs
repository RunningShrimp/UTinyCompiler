//! GNU builtin constant-expression family for the `c11-native/0.5` profile:
//! `__builtin_choose_expr`, `__builtin_constant_p`, `__builtin_bswap{16,32,64}`
//! and `__builtin_expect` in constant contexts (array lengths, `_Static_assert`)
//! and in body expressions. Reference values pinned against
//! `clang -std=gnu11` (K-11 S1b/S1c differential run, 2026-12-17):
//! `_Static_assert(__builtin_choose_expr(1, 3, 4) == 3)`,
//! `__builtin_bswap32(0x12345678u) == 0x78563412u`,
//! `__builtin_constant_p(v) -> 0`, `__builtin_constant_p(5) -> 1`,
//! and the unevaluated branch must not run (`v=42 calls=0`).
//! Strict TDD (R2): the C11Native cases must FAIL before the fix.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, Diagnostic, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-builtin-ce-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_outcome(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn build(p: &TempProject, profile: &str, src: &str) -> Result<String, String> {
    build_outcome(p, profile, src).map(|_| "built".to_owned())
}

fn check_error_diagnostics(p: &TempProject, profile: &str, src: &str) -> Vec<Diagnostic> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect_err("must fail")
        .diagnostics
}

fn run_vm_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome = build_outcome(p, profile, src).unwrap_or_else(|e| panic!("must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// TEST-C-BUILTIN-01: `__builtin_choose_expr(c, a, b)` folds to the selected
/// branch in constant contexts: `_Static_assert` pinning (clang: 1->3, 0->4)
/// and an array-length operand (the GENMASK_ULL shape, screen_info.h).
#[test]
fn choose_expr_folds_selected_branch_in_const_context() {
    let p = TempProject::new("ce-const");
    let src = [
        "_Static_assert(__builtin_choose_expr(1, 3, 4) == 3, \"ce1\");",
        "_Static_assert(__builtin_choose_expr(0, 3, 4) == 4, \"ce0\");",
        "int arr[__builtin_choose_expr(1, 3, 4)];",
        "int main(void) {",
        "    if (sizeof(arr) != 3 * sizeof(int)) return 1;",
        "    return 0;",
        "}",
    ]
    .join("\n");
    let outcome = build_outcome(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("choose_expr const folding must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let rc: i32 = exec
        .values
        .first()
        .expect("i32 return value")
        .display_cli()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("expected i32 return value"));
    assert_eq!(rc, 0, "array length must be 3 ints");
}

/// TEST-C-BUILTIN-02: the unselected branch is never evaluated (clang
/// differential: `v=42 calls=0`) and still must be syntactically valid.
#[test]
fn choose_expr_body_does_not_evaluate_unselected_branch() {
    let p = TempProject::new("ce-body");
    let src = [
        "#include <stdio.h>",
        "static int calls = 0;",
        "static int bump(void) { calls++; return 9; }",
        "int main(void) {",
        "    int v = __builtin_choose_expr(1, 42, bump());",
        "    printf(\"v=%d\\n\", v);",
        "    printf(\"calls=%d\\n\", calls);",
        "    return 0;",
        "}",
    ]
    .join("\n");
    run_vm_expect_stdout(&p, "c11-native/0.5", &src, "v=42\ncalls=0\n");
}

/// TEST-C-BUILTIN-03: `__builtin_constant_p` in constant contexts pins to 1
/// for constants (clang: `__builtin_constant_p(1) == 1`).
#[test]
fn constant_p_const_context_pins_to_one() {
    let p = TempProject::new("cp-const");
    let src = [
        "_Static_assert(__builtin_constant_p(1) == 1, \"cp1\");",
        "_Static_assert(__builtin_constant_p(1 + 2) == 1, \"cp2\");",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    build(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("constant_p const folding must build: {e}"));
}

/// TEST-C-BUILTIN-04: `__builtin_constant_p` in body expressions returns 0
/// for a variable and 1 for a literal (clang -O0 differential: `011`).
#[test]
fn constant_p_body_distinguishes_variable_from_literal() {
    let p = TempProject::new("cp-body");
    let src = [
        "#include <stdio.h>",
        "int main(void) {",
        "    int v = 5;",
        "    (void)v;",
        "    printf(\"%d\", __builtin_constant_p(v));",
        "    printf(\"%d\", __builtin_constant_p(5));",
        "    printf(\"%d\\n\", __builtin_constant_p(1+1));",
        "    return 0;",
        "}",
    ]
    .join("\n");
    run_vm_expect_stdout(&p, "c11-native/0.5", &src, "011\n");
}

/// TEST-C-BUILTIN-05: `__builtin_bswap{16,32,64}` fold at compile time
/// (clang: `bswap32(0x12345678u) == 0x78563412u`) and swap bytes at runtime
/// for variable operands (little_endian.h cpu_to_le32 shape).
#[test]
fn bswap_folds_in_const_context_and_runs_on_variables() {
    let p = TempProject::new("bswap");
    let src = [
        "#include <stdio.h>",
        "_Static_assert(__builtin_bswap32(0x12345678u) == 0x78563412u, \"bs32\");",
        "_Static_assert(__builtin_bswap16(0x1234) == 0x3412, \"bs16\");",
        "_Static_assert(__builtin_bswap64(0x0123456789abcdefull) == 0xefcdab8967452301ull, \"bs64\");",
        "int main(void) {",
        "    unsigned int x = 0x12345678u;",
        "    unsigned long long q = 0x0123456789abcdefull;",
        "    unsigned short h = 0x1234;",
        "    int ok = __builtin_bswap32(x) == 0x78563412u",
        "        && __builtin_bswap64(q) == 0xefcdab8967452301ull",
        "        && __builtin_bswap16(h) == 0x3412;",
        "    printf(\"%d\\n\", ok);",
        "    return 0;",
        "}",
    ]
    .join("\n");
    run_vm_expect_stdout(&p, "c11-native/0.5", &src, "1\n");
}

/// TEST-C-BUILTIN-06: `__builtin_expect(a, b)` folds to `a` in a constant
/// context (clang: `__builtin_expect(7, 0) == 7`).
#[test]
fn expect_folds_to_first_operand_in_const_context() {
    let p = TempProject::new("expect-const");
    let src = [
        "_Static_assert(__builtin_expect(7, 0) == 7, \"be\");",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    build(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("expect const folding must build: {e}"));
}

/// TEST-C-BUILTIN-07: the kernel `const_true(x)` shape
/// (`compiler.h:364`) — `__builtin_choose_expr(__is_constexpr(x), x, false)`
/// with `__is_constexpr(x) = (sizeof(int) == sizeof(*(8 ? ((void*)((long)(x)
/// * 0l)) : (int*)8)))` — must fold: a constant operand selects `x`, a
/// non-constant one selects `false`. This is the GENMASK_ULL input-check
/// chain that currently fails as `E-TYPE-ARRAY-LENGTH` in 16 kernel TUs.
#[test]
fn const_true_shape_folds_is_constexpr_chain() {
    let p = TempProject::new("const-true");
    let src = [
        "#define __is_constexpr(x) \\",
        "    (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))",
        "#define const_true(x) __builtin_choose_expr(__is_constexpr(x), x, 0)",
        "_Static_assert(const_true(31 > 0) == 1, \"const operand\");",
        "_Static_assert(const_true(0 > 31) == 0, \"false operand\");",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    build(&p, "c11-native/0.5", &src).unwrap_or_else(|e| panic!("const_true shape must fold: {e}"));
}

/// TEST-C-BUILTIN-08: strict ISO profiles keep rejecting the GNU builtins in
/// the shapes whose acceptance is NEW (baseline 2026-12-17: every probe below
/// failed with E-TYPE-ARRAY-LENGTH / E-C11-DECLARATION on c11/0.3).
#[test]
fn strict_c11_profile_still_rejects_new_gnu_builtin_shapes() {
    let p = TempProject::new("strict");
    let ce_const = [
        "_Static_assert(__builtin_choose_expr(1, 3, 4) == 3, \"e\");",
        "int main(void) { return 0; }",
    ]
    .join("\n");
    let diags = check_error_diagnostics(&p, "c11/0.3", &ce_const);
    assert!(
        diags.iter().any(|d| d.code == "E-TYPE-ARRAY-LENGTH"),
        "choose_expr const must stay rejected: {diags:?}"
    );

    let cp_body = "int main(void){ int v = 0; return __builtin_constant_p(v) ? 0 : 1; }";
    let diags = check_error_diagnostics(&p, "c11/0.3", cp_body);
    assert!(
        diags.iter().any(|d| d.code == "E-C11-DECLARATION"),
        "constant_p body must stay rejected: {diags:?}"
    );

    let bs_body = "int main(void){ unsigned int x = 0; return __builtin_bswap32(x) == 0 ? 0 : 1; }";
    let diags = check_error_diagnostics(&p, "c11/0.3", bs_body);
    assert!(
        diags.iter().any(|d| d.code == "E-C11-DECLARATION"),
        "bswap body must stay rejected: {diags:?}"
    );
}

/// TEST-C-BUILTIN-09: previously accepted strict-profile shapes stay green
/// (no narrowing): `types_compatible_p` in a static assert and
/// `choose_expr` inside `__typeof__`. Bare `typeof` is not a keyword in
/// c11/0.3 — `sizeof(typeof(x))` only looked accepted there because `sizeof`
/// of an undeclared call silently was 4 (an error since W9-J7).
#[test]
fn strict_c11_profile_keeps_previously_accepted_shapes() {
    let p = TempProject::new("strict-keep");
    let src = [
        "_Static_assert(__builtin_types_compatible_p(int, int) == 1, \"tcp\");",
        "int main(void) {",
        "    int v = 0;",
        "    (void)sizeof(__typeof__(__builtin_choose_expr(1, v, 0)));",
        "    return 0;",
        "}",
    ]
    .join("\n");
    build(&p, "c11/0.3", &src)
        .unwrap_or_else(|e| panic!("existing strict-profile acceptance must not regress: {e}"));
}

/// W9-J7 (ruling W9-H6, 2026-12-19): `sizeof` of a call to an undeclared
/// function is an error in the strict profile too — bare `typeof` is an
/// undeclared call there, exactly as clang reports it under `-std=c11`.
#[test]
fn strict_c11_profile_rejects_sizeof_of_an_undeclared_call() {
    let p = TempProject::new("strict-undeclared");
    let src = "int main(void) { int v = 0; return (int)sizeof(typeof(v)); }";
    let diags = check_error_diagnostics(&p, "c11/0.3", src);
    assert!(
        diags.iter().any(|d| d.code == "E-C11-DECLARATION"),
        "sizeof of an undeclared call must be rejected: {diags:?}"
    );
}
