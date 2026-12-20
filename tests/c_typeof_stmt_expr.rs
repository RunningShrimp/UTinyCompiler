//! W9L-A2 (W9K recon k23; RP13 cluster "sched/signal.h:739:44 expected
//! expression in typeof(...)": 27 kernel TUs first-blocked, 545 containing
//! it, 2026-12-19): `typeof(({ ... }))`, a GNU statement expression as the
//! `typeof` operand. Root cause: `typeof_expr_paren` only knew a cast or a
//! parenthesized expression after `(`, so `({` fell through to
//! `typeof_expr_primary`'s "expected expression" arm. The kernel reaches it
//! through `container_of(READ_ONCE(ptr), type, member)`, whose expansion
//! ends in `typeof(({ ... (type *)((void *)(ptr) - offsetof(type, member)); }))`.
//!
//! GNU semantics (GCC manual, "Statement Exprs"): the operand is not
//! evaluated; its type is the type of the block's last expression statement,
//! `void` for an empty block or a last statement of another kind.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19, fix/w9la/probe/p8_k2_run.c and probe/k2/e*.c): the program
//! compiles without a diagnostic and exits 0; a last declaration makes the
//! statement expression `void` (`variable has incomplete type`), a missing
//! `;` is `expected ';' after expression`, and a statement expression is
//! rejected at file scope, so the `_Static_assert` sits inside a function.
//! `utiny-r10` (debug build of 3a57d52, sha16 dc3d914a3c0d2b37) reported
//! the K2 error at the first `typeof(({`.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// The `container_of(ptr, type, member)` expansion without its
/// `static_assert` (the list_entry_rcu(READ_ONCE(ptr), type, member) chain).
const CONTAINER_OF: &str = "struct list_head { struct list_head *prev, *next; };\n\
struct task_struct { struct list_head thread_node; };\n\
static inline struct task_struct *co(struct list_head *node)\n\
{\n\
    typeof(({ (struct task_struct *)((void *)(node) - __builtin_offsetof(struct task_struct, thread_node)); })) p =\n\
        (struct task_struct *)node;\n\
    return p;\n\
}\n";

/// Bit `n` of the exit status marks a wrong check `n`.
const PROGRAM: &str = r#"typedef int myint;
int main(void)
{
    int r = 0;
    typeof(({ int t = 1; t + 1; })) v = 7;
    r |= (v != 7) << 0;
    r |= (sizeof(v) != sizeof(int)) << 1;
    typeof(({ 1.0; })) d = 2.5;
    r |= (sizeof(d) != 8) << 2;
    typeof(({ myint t = 1; typedef char c8; c8 *p = 0; struct s { int q; } s; t + s.q + *p; })) w = 9;
    r |= (w != 9) << 3;
    r |= (sizeof(w) != sizeof(int)) << 9;
    _Static_assert(sizeof(typeof(({ 1.0; }))) == 8, "k2sa");
    r |= (sizeof(typeof(({ 1.0; }))) != 8) << 4;
    typeof(({ int a[3]; a[1]; })) u = 5;
    r |= (u != 5) << 5;
    typeof(({ if (1) { } 2L; })) l = 3;
    r |= (sizeof(l) != sizeof(long)) << 6;
    typeof(({ int t = 1; t, 1L; })) c = 4;
    r |= (sizeof(c) != sizeof(long)) << 7;
    struct task_struct ts;
    r |= (co(&ts.thread_node) != &ts) << 8;
    return r;
}
"#;

fn manifest_in(p: &TempProject, stdlib: bool) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":{stdlib}}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

/// `[CODE] line:column message`, one entry per diagnostic.
fn diag_lines(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .map(|d| {
            let at = d
                .location
                .as_ref()
                .map(|l| format!("{}:{}", l.line, l.column))
                .unwrap_or_default();
            format!("[{}] {at} {}", d.code, d.message)
        })
        .collect()
}

fn check_in(tag: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, false));
    (res.ok, diag_lines(&res.diagnostics))
}

fn vm_run_in(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let outcome = Session::new()
        .build(&manifest_in(&p, true))
        .unwrap_or_else(|e| {
            panic!(
                "{tag} must build:\n{}",
                diag_lines(&e.diagnostics).join("\n")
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

/// The kernel shape: `typeof` of a statement expression whose last
/// statement is a cast expression over a parameter.
#[test]
fn container_of_statement_expression_passes_check() {
    let (ok, diags) = check_in(
        "l2_check",
        &format!("{CONTAINER_OF}int main(void) {{ return co(0) == 0 ? 0 : 1; }}\n"),
    );
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// Declared objects, sizes and the `_Static_assert` inside a function, in
/// the VM.
#[test]
fn statement_expression_types_run_in_the_vm() {
    let r = vm_run_in("l2_vm", &format!("{CONTAINER_OF}{PROGRAM}"));
    assert_eq!(r, 0, "VM: bit n set means check n is wrong");
}

/// ... and through the `c11-emit` backend.
#[test]
fn statement_expression_types_run_natively() {
    let p = TempProject::new("l2_native");
    p.write("main.c", &format!("{CONTAINER_OF}{PROGRAM}"));
    Session::new()
        .build(&manifest_in(&p, true))
        .unwrap_or_else(|e| {
            panic!(
                "native channel must build:\n{}",
                diag_lines(&e.diagnostics).join("\n")
            )
        });
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "l2_native"),
        "l2-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// A last declaration gives `void`, so the object declared with it is
/// rejected (clang: `variable has incomplete type`).
#[test]
fn a_statement_expression_ending_in_a_declaration_is_void() {
    let (ok, diags) = check_in(
        "l2_lastdecl",
        "int main(void) { typeof(({ int t = 1; })) v = 0; return v; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.contains("E-TYPE-INCOMPLETE") && d.contains("void")),
        "{diags:?}"
    );
}

/// The last expression statement keeps its `;`.
#[test]
fn a_missing_semicolon_before_the_closing_brace_is_an_error() {
    let (ok, diags) = check_in(
        "l2_nosemi",
        "int main(void) { typeof(({ 1 })) v = 0; return v; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-SYNTAX]") && d.contains("expected symbol ;")),
        "{diags:?}"
    );
}

/// The block's names live in the throwaway layer only: nothing declared in
/// the statement expression is visible after the `typeof` (had the typedef
/// leaked, `c8 z;` would be a plain declaration and `check` would pass).
#[test]
fn names_declared_inside_do_not_leak() {
    for (tag, src, needle) in [
        (
            "l2_leak_obj",
            "int main(void) { typeof(({ int hidden = 1; hidden; })) v = 1; return hidden; }\n",
            "unknown identifier hidden",
        ),
        (
            "l2_leak_typedef",
            "int main(void) { typeof(({ typedef char c8; c8 *p = 0; p; })) v = 0; c8 z; return v + z; }\n",
            "identifier z",
        ),
    ] {
        let (ok, diags) = check_in(tag, src);
        assert!(!ok, "{tag}: check must fail");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-C11-") && d.contains(needle)),
            "{tag}: expected an E-C11-* diagnostic naming {needle}; got:\n{}",
            diags.join("\n")
        );
    }
}

/// r16 card 17: GNU `__auto_type` declarations inside a typeof statement
/// expression (kernel min/max __careful_cmp inside typeof) must be mirrored
/// with the initializer's static type.
#[test]
fn typeof_statement_expr_auto_type_declarations() {
    let src = "\
#define U(x) typeof(({ __auto_type __u_x = (x); __auto_type __u_y = (x); \
__u_x < __u_y ? __u_x : __u_y; }))
int f(int x) { U(x) y = 0; return y; }
int main(void) { return f(3); }
";
    let (ok, diags) = check_in("stmt-expr-auto-type", src);
    assert!(ok, "auto_type in typeof must pass: {diags:?}");
}
