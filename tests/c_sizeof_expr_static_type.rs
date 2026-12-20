//! W9-H3: `sizeof(expr)` in a function body must use the operand's type
//! (2026-12-19). Root cause: the body channel's `eval_sizeof_expr` typed a
//! handful of shapes (identifiers, member access, deref, index, cast) and
//! silently fell back to `int` for everything else, so `sizeof(1.0 + 1)`,
//! `sizeof(1l + 1)`, `sizeof(1 ? 1.0 : 2.0)`, `sizeof(-(double)1)` and
//! `sizeof(f())` all evaluated to 4 (clang 21.1.8 `-std=gnu11`, x86_64: 8).
//! Constant contexts rejected the same operands outright, so the wrong value
//! only ever appeared where nothing checks it.
//!
//! Expected values measured with clang 21.1.8 `-std=gnu11 -O0` (probe
//! 2026-12-19: the matrix program exits 0; every negative case is rejected).
//!
//! Second pass (regression sweep over every test target mentioning
//! `sizeof(` and the 752 kernel snippets, 2026-12-19): the static typer has
//! to cover what the old dispatcher sized by accident, members promoted from
//! anonymous struct/union members (`sizeof(m.q)` was 4, not 8), without
//! turning a string literal into an addressable array lvalue (`(const char
//! *)"x"` must keep the plain decay).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

/// One `!=` per line; the program exits 0 when every `sizeof` equals the
/// clang-measured value. All objects are locals: the native lane's LIR
/// lowering rejects mutable file-scope cells (`E-LIR-UNSUPPORTED-INST`).
const MATRIX: &str = "static double f(void) { return 1.0; }\n\
struct S { double m[3]; };\n\
int main(void) {\n\
\tint r = 0;\n\
\tdouble d[4]; double *pd = 0; struct S s; struct S *ps = 0;\n\
\tchar c = 1; short sh = 1; unsigned u = 1; long l = 1; unsigned long ul = 1;\n\
\tfloat fl = 1.0f; double db = 1.0;\n\
\tr += (sizeof(c + c) != 4);\n\
\tr += (sizeof(c + sh) != 4);\n\
\tr += (sizeof(u + l) != 8);\n\
\tr += (sizeof(u + c) != 4);\n\
\tr += (sizeof(ul + l) != 8);\n\
\tr += (sizeof(fl + db) != 8);\n\
\tr += (sizeof(fl + fl) != 4);\n\
\tr += (sizeof(1.0 + 1) != 8);\n\
\tr += (sizeof(3 / 2) != 4);\n\
\tr += (sizeof(c << l) != 4);\n\
\tr += (sizeof(l << c) != 8);\n\
\tr += (sizeof(1l + 1) != 8);\n\
\tr += (sizeof(0.5f + 0.5f) != 4);\n\
\tr += (sizeof(1 && 1) != 4);\n\
\tr += (sizeof(1 == 1) != 4);\n\
\tr += (sizeof(d + 0) != 8);\n\
\tr += (sizeof(pd + 1) != 8);\n\
\tr += (sizeof(1 + pd) != 8);\n\
\tr += (sizeof(pd - 1) != 8);\n\
\tr += (sizeof(&d[4] - &d[0]) != 8);\n\
\tr += (sizeof(ps->m + 0) != 8);\n\
\tr += (sizeof(f()) != 8);\n\
\tr += (sizeof(1 ? 1.0 : 2) != 8);\n\
\tr += (sizeof(c ? c : c) != 4);\n\
\tr += (sizeof(1 ? pd : &d[0]) != 8);\n\
\tr += (sizeof(0 ? (char *)0 : pd) != 8);\n\
\tr += (sizeof(1 ? (void *)0 : pd) != 8);\n\
\tr += (sizeof(pd ? pd : (double *)0) != 8);\n\
\tr += (sizeof(-(double)1) != 8);\n\
\tr += (sizeof(-c) != 4);\n\
\tr += (sizeof(~c) != 4);\n\
\tr += (sizeof(!db) != 4);\n\
\tr += (sizeof(+fl) != 4);\n\
\tr += (sizeof(*(pd + 1)) != 8);\n\
\tr += (sizeof(*(ps->m + 1)) != 8);\n\
\tr += (sizeof((double)ps->m[0]) != 8);\n\
\tr += (sizeof(\"ab\" \"cd\") != 5);\n\
\tr += (sizeof((double)1) != 8);\n\
\tr += (sizeof(1, 1.0) != 8);\n\
\tr += (sizeof(c = 1) != 1);\n\
\tr += (sizeof(c++) != 1);\n\
\tr += (sizeof(_Generic(ps, struct S *: (struct S *)0, default: (struct S *)0)->m) != 24);\n\
\tr += (sizeof((&(*({ typeof(*ps) *q = ps; q; })))->m) != 24);\n\
\t(void)sh; (void)u; (void)ul; (void)db; (void)d; (void)pd; (void)s; (void)ps;\n\
\treturn r;\n\
}\n";

fn manifest(p: &TempProject, stdlib: bool) -> ProjectInput {
    manifest_in(p, "c11-native/0.5", stdlib)
}

fn manifest_in(p: &TempProject, profile: &str, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

/// `check` over a freestanding manifest: `(ok, "[code] message" per diagnostic)`.
fn check(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest(&p, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

fn check_ok(tag: &str, src: &str) {
    let (ok, diags) = check(tag, src);
    assert!(ok, "{tag} must pass check:\n{}", diags.join("\n"));
}

/// `check` must fail and one diagnostic must carry `code` and mention `needle`.
fn check_rejected(tag: &str, src: &str, code: &str, needle: &str) {
    let (ok, diags) = check(tag, src);
    assert!(!ok, "{tag} must fail check");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with(&format!("[{code}]")) && d.contains(needle)),
        "{tag}: expected a [{code}] diagnostic mentioning {needle:?}; got:\n{}",
        diags.join("\n")
    );
}

/// Builds for `utiny-vm64-v2` and runs in the VM: `main`'s return value.
fn vm_run(tag: &str, src: &str) -> i32 {
    vm_run_in(tag, "c11-native/0.5", src)
}

/// The same in a chosen profile (`c11/0.3`).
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

/// Every `sizeof(expr)` of the matrix takes the type of its operand, in the VM.
#[test]
fn sizeof_expression_matrix_matches_clang() {
    assert_eq!(
        vm_run("h3_vm", MATRIX),
        0,
        "VM: a nonzero bit marks a wrong sizeof"
    );
}

/// ... and through the `c11-emit` backend: the size is folded by the frontend,
/// so the native binary inherits the same value.
#[test]
fn sizeof_expression_matrix_matches_clang_native() {
    let p = TempProject::new("h3_native");
    p.write("main.c", MATRIX);
    Session::new()
        .build(&manifest(&p, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "h3_native"),
        "h3_native-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// An operand whose type cannot be known without evaluating it is an error,
/// not 4 bytes: the statement-expression result type is not in the AST.
#[test]
fn sizeof_of_an_untyped_shape_is_an_error() {
    check_rejected(
        "h3_ng1",
        "int main(void) { int x = 1; return (int)sizeof(({ extern int g; x; })); }\n",
        "E-C11-SYNTAX",
        "sizeof",
    );
    check_rejected(
        "h3_ng2",
        "int main(void) { return (int)sizeof(undeclared_name); }\n",
        "E-C11-DECLARATION",
        "unknown identifier undeclared_name",
    );
}

/// Two shapes every fix is re-probed in: after an earlier error in the same
/// TU (no extra diagnostic), and in unreachable code.
#[test]
fn sizeof_expression_after_an_earlier_error_and_in_unreachable_code() {
    let (ok, diags) = check(
        "h3_ee",
        "int main(void) {\n\
        \tint x = undeclared_name;\n\
        \tint n = (int)sizeof(1.0 + 1);\n\
        \treturn x + n;\n\
        }\n",
    );
    assert!(!ok, "the undeclared identifier must fail check");
    assert_eq!(
        diags.len(),
        1,
        "exactly the earlier error, nothing about sizeof:\n{}",
        diags.join("\n")
    );
    check_ok(
        "h3_ur",
        "int main(void) {\n\
        \treturn 0;\n\
        \tint n = (int)sizeof(1 ? 1.0 : 2.0);\n\
        \t(void)n;\n\
        }\n",
    );
}

/// Members injected by anonymous struct/union members (C11 6.7.2.1p15; the
/// kernel's `struct msr` behind `raw_cpu_read(pcp)`): the old lookup only
/// saw direct members, so `sizeof(m.q)` fell back to 4 instead of 8.
/// One `!=` per line; the program exits 0 when every `sizeof` is right.
const PROMOTED_MEMBERS: &str = "struct msr { union { struct { unsigned int l, h; }; unsigned long long q; }; };\n\
union mix { struct { char c; double d; }; unsigned long long q; long arr[3]; };\n\
struct outer { int tag; union { unsigned int u; struct { unsigned long long q; }; }; };\n\
int main(void) {\n\
\tstruct msr m; union mix x; struct outer o; int r = 0;\n\
\tstruct msr *pm = &m; union mix *px = &x; struct outer *po = &o;\n\
\tr += (sizeof(m.q) != 8);\n\
\tr += (sizeof(m.l) != 4);\n\
\tr += (sizeof(m.h) != 4);\n\
\tr += (sizeof(x.d) != 8);\n\
\tr += (sizeof(x.c) != 1);\n\
\tr += (sizeof(x.q) != 8);\n\
\tr += (sizeof(x.arr) != 24);\n\
\tr += (sizeof(o.tag) != 4);\n\
\tr += (sizeof(o.u) != 4);\n\
\tr += (sizeof(o.q) != 8);\n\
\tr += (sizeof(pm->q) != 8);\n\
\tr += (sizeof(pm->h) != 4);\n\
\tr += (sizeof(px->d) != 8);\n\
\tr += (sizeof(px->arr) != 24);\n\
\tr += (sizeof(po->u) != 4);\n\
\tr += (sizeof(po->q) != 8);\n\
\treturn r;\n\
}\n";

/// ...in the VM and through the `c11-emit` backend.
#[test]
fn sizeof_of_members_promoted_from_anonymous_aggregates() {
    assert_eq!(
        vm_run("h3_anon_vm", PROMOTED_MEMBERS),
        0,
        "VM: a nonzero count marks wrong sizeof lines"
    );
    let p = TempProject::new("h3_anon_native");
    p.write("main.c", PROMOTED_MEMBERS);
    Session::new()
        .build(&manifest(&p, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "h3_anon_native"),
        "h3_anon_native-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// Anonymous members are C11, not a GNU extension (AC-STD-NATIVE-13): the
/// strict profile types them the same way.
#[test]
fn sizeof_of_promoted_members_in_the_strict_profile() {
    assert_eq!(
        vm_run_in("h3_anon_strict", "c11/0.3", PROMOTED_MEMBERS),
        0,
        "strict profile: a nonzero count marks wrong sizeof lines"
    );
}

/// A string literal types as an array, but it is no memory lvalue
/// `lower_addr_of` can address: casting one to a pointer keeps the plain
/// decay (`__auto_type p = (const char *)"x";`, snippet g10 of the kernel
/// probe set, stopped with `E-C11-LVALUE` when the literal was taken for
/// an array lvalue). One wrong line adds one to the result.
#[test]
fn string_literal_cast_to_pointer_keeps_the_plain_decay() {
    assert_eq!(
        vm_run(
            "h3_str_vm",
            "int main(void) {\n\
            \t__auto_type p = (const char *)\"x\";\n\
            \tconst char *q = (const char *)\"abc\";\n\
            \tint r = (p[0] != 120) + (q[1] != 'b');\n\
            \tr += (sizeof(\"abc\") != 4);\n\
            \tr += (sizeof((const char *)\"abc\") != 8);\n\
            \treturn r;\n\
            }\n",
        ),
        0,
        "VM: a nonzero count marks a wrong result"
    );
    let p = TempProject::new("h3_str_native");
    p.write(
        "main.c",
        "int main(void) {\n\
        \tconst char *q = (const char *)\"abc\";\n\
        \tint r = (q[1] != 'b') + (sizeof(\"abc\") != 4) + (sizeof((const char *)\"abc\") != 8);\n\
        \treturn r;\n\
        }\n",
    );
    Session::new()
        .build(&manifest(&p, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "h3_str_native"),
        "h3_str_native-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// C11 6.2.1p7: a declarator is in scope from the end of its own declarator,
/// so an unevaluated operand in the initializer may name the object being
/// initialized (lz4hc.c: `reg_t const pattern = (sizeof(pattern)==8) ? …`,
/// `LZ4_streamHC_t* const ctx = LZ4_initStreamHC(state, sizeof(*ctx));`).
/// Both sized to 4 before, so lz4 compiled clean with the wrong values.
/// One wrong line adds one to the result.
#[test]
fn sizeof_of_the_declarator_inside_its_own_initializer() {
    const SRC: &str = "struct big { char pad[100]; double d; };\n\
static unsigned long give(unsigned long n) { return n; }\n\
int main(void) {\n\
\tint r = 0;\n\
\tunsigned long long pattern = (sizeof(pattern) == 8) ? 0x100000001ULL : 1ULL;\n\
\tr += (pattern == 1ULL);\n\
\tstruct big *const p = (struct big *)give(sizeof(*p));\n\
\tr += (give((unsigned long)p) != sizeof(struct big));\n\
\tunsigned long n = give(sizeof(*p));\n\
\tr += (n != sizeof(struct big));\n\
\tint x = 1;\n\
\t{ unsigned long x = sizeof(x); r += (x != 8); }\n\
\tr += (x != 1);\n\
\treturn r;\n\
}\n";
    assert_eq!(
        vm_run("h3_self_vm", SRC),
        0,
        "VM: a nonzero count marks a wrong sizeof"
    );
    assert_eq!(
        vm_run_in("h3_self_strict", "c11/0.3", SRC),
        0,
        "strict profile (lz4's): a nonzero count marks a wrong sizeof"
    );
    let p = TempProject::new("h3_self_native");
    p.write("main.c", SRC);
    Session::new()
        .build(&manifest(&p, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "h3_self_native"),
        "h3_self_native-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}
