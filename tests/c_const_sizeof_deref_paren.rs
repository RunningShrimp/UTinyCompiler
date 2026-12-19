//! W9-H2: `sizeof(*E)` in constant contexts (2026-12-19). Root cause: the
//! constant evaluator's `sizeof(*` path (native profile) recognized only a
//! bare pointer identifier, a `(T *)` cast and a ternary. Any other operand —
//! the parenthesized `sizeof(*(path))` of the kernel get_user chain
//! (`__builtin_choose_expr(sizeof(*(path)) <= sizeof(char), ...)`,
//! include/linux/fs.h:3665) or `sizeof(*(gmode))` in a static local
//! initializer (arch/x86/boot/video-vga.c:241) — left the operand unconsumed
//! and failed with `expected symbol )`, although the same expression is valid
//! outside constant contexts.
//!
//! Expected values measured with clang 21.1.8 `-std=gnu11` (probes
//! 2026-12-19): every program below exits 0, and each negative case is
//! rejected.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

fn manifest(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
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
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest(&p, true))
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

/// `_Static_assert` conditions: the operand of `sizeof` is an unevaluated
/// unary expression and is typed as such.
#[test]
fn static_assert_accepts_expression_deref_operands() {
    check_ok(
        "h2_sa",
        "static int f(char *p, char **pp, int *a, int i, void *vp) {\n\
        \t_Static_assert(sizeof(*(p)) == sizeof(char), \"parenthesized pointer\");\n\
        \t_Static_assert(sizeof(*(*pp)) == sizeof(char), \"deref of a deref\");\n\
        \t_Static_assert(sizeof(*(a + i)) == sizeof(int), \"deref of pointer arithmetic\");\n\
        \t_Static_assert(sizeof(*(&p[0])) == sizeof(char), \"deref of an address\");\n\
        \t_Static_assert(sizeof(*(&p[3])) == sizeof(char), \"the index is not evaluated\");\n\
        \t_Static_assert(sizeof(*(vp)) == 1, \"GNU sizeof(void)\");\n\
        \t_Static_assert(sizeof(*p) == sizeof(*(p)), \"bare and parenthesized agree\");\n\
        \t{ _Static_assert(sizeof(*(p)) == 1, \"inside a block\"); }\n\
        \treturn (int)(i * 0 + (p != 0) + (pp != 0) + (a != 0) + (vp != 0));\n\
        }\n\
        int main(void) { char b[8]; char *p = b; char **pp = &p; int a[4]; return f(p, pp, a, 2, 0) - 3; }\n",
    );
}

/// The result selects the `__builtin_choose_expr` branch, so a wrong operand
/// type changes the program result.
#[test]
fn choose_expr_condition_types_the_deref_operand() {
    let code = vm_run(
        "h2_ce",
        "static int pick(char *p, short *s, long *l) {\n\
        \tint r = 0;\n\
        \tr += __builtin_choose_expr(1, 2, 3);\n\
        \tr += __builtin_choose_expr(sizeof(*(p)) <= sizeof(char), 4, 5);\n\
        \tr += __builtin_choose_expr(sizeof(*(s)) <= sizeof(char), 6, 7);\n\
        \tr += __builtin_choose_expr(sizeof(*(l)) <= sizeof(char), 8, 9);\n\
        \treturn r;\n\
        }\n\
        int main(void) { char b[8]; short q[4]; long w[4]; return pick(b, q, w) - 22; }\n",
    );
    assert_eq!(code, 0, "2 + 4 + 7 + 9 = 22");
}

/// Array lengths are constant contexts too.
#[test]
fn array_length_types_the_deref_operand() {
    let code = vm_run(
        "h2_al",
        "static long items[3];\n\
        static long buf[sizeof(*(items))];\n\
        int main(void) { return (int)(sizeof(buf) / sizeof(buf[0])) - 8; }\n",
    );
    assert_eq!(code, 0, "8 longs in buf");
}

/// A static local initializer is a constant context too: `sizeof(expr)`
/// operands take part in arithmetic there (arch/x86/boot/video-vga.c:241).
#[test]
fn static_local_initializer_arithmetics_over_sizeof_operands() {
    let code = vm_run(
        "h2_sl",
        "static int gmode[7];\n\
        static int f(void) {\n\
        \tstatic int mode_count[] = { sizeof(gmode) / sizeof(*(gmode)) };\n\
        \tstatic int bytes = 2 * sizeof(*(gmode)) - sizeof(char);\n\
        \treturn mode_count[0] + bytes;\n\
        }\n\
        int main(void) { return f() - 14; }\n",
    );
    assert_eq!(code, 0, "7 elements, 2 * 4 - 1 = 7 bytes");
    check_rejected(
        "h2_sl0",
        "static int gmode[7];\n\
        int f(void) {\n\
        \tstatic int bad = sizeof(gmode) / 0;\n\
        \treturn bad;\n\
        }\n\
        int main(void) { return 0; }\n",
        "E-C11-STATIC-INIT",
        "not a compile-time constant",
    );
}

/// The kernel get_user size chain: each class picks by the operand's type
/// (`double` is 8 bytes, so it lands in the `long` class as well).
#[test]
fn kernel_get_user_size_chain_selects_by_operand_type() {
    let code = vm_run(
        "h2_gu",
        "#define SIZE_CLASS(x) __builtin_choose_expr(sizeof(*(x)) <= sizeof(char), (unsigned char)1, \\\n\
        \t__builtin_choose_expr(sizeof(*(x)) <= sizeof(short), (unsigned short)2, \\\n\
        \t__builtin_choose_expr(sizeof(*(x)) <= sizeof(long), (unsigned long)4, 8ULL)))\n\
        struct big { long a[4]; };\n\
        static unsigned long cls_c(const char *x) { return SIZE_CLASS(x); }\n\
        static unsigned long cls_s(const short *x) { return SIZE_CLASS(x); }\n\
        static unsigned long cls_i(const int *x) { return SIZE_CLASS(x); }\n\
        static unsigned long cls_l(const long *x) { return SIZE_CLASS(x); }\n\
        static unsigned long cls_d(const double *x) { return SIZE_CLASS(x); }\n\
        static unsigned long cls_b(const struct big *x) { return SIZE_CLASS(x); }\n\
        int main(void) { return (int)(cls_c(0) + cls_s(0) + cls_i(0) + cls_l(0) + cls_d(0) + cls_b(0)) - 23; }\n",
    );
    assert_eq!(code, 0, "1 + 2 + 4 + 4 + 4 + 8 = 23");
}

/// Non-pointer operands and undeclared identifiers stay errors.
#[test]
fn invalid_deref_operands_stay_rejected() {
    check_rejected(
        "h2_ng1",
        "int main(void) { _Static_assert(sizeof(*(1)) == 1, \"x\"); return 0; }\n",
        "E-C11-SYNTAX",
        "sizeof(*expression)",
    );
    check_rejected(
        "h2_ng2",
        "int main(void) { int n = 0; _Static_assert(sizeof(*(n)) == 4, \"x\"); return 0; }\n",
        "E-C11-SYNTAX",
        "sizeof(*expression)",
    );
    check_rejected(
        "h2_ng3",
        "int main(void) { _Static_assert(sizeof(*(nope)) == 4, \"x\"); return 0; }\n",
        "E-C11-DECLARATION",
        "unknown identifier nope",
    );
}

/// Two shapes every fix is re-probed in: after an earlier error in the same
/// TU (no extra diagnostic), and in unreachable code.
#[test]
fn deref_size_after_an_earlier_error_and_in_unreachable_code() {
    let (ok, diags) = check(
        "h2_ee",
        "static char *g;\n\
        int main(void) {\n\
        \tint x = undeclared_name;\n\
        \t_Static_assert(sizeof(*(g)) == 1, \"after an earlier error\");\n\
        \treturn x;\n\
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
        "h2_ur",
        "static char *g;\n\
        int main(void) {\n\
        \treturn 0;\n\
        \t_Static_assert(sizeof(*(g)) == 1, \"unreachable\");\n\
        }\n",
    );
}
