//! r14 card 1: an expression operand that contains a GNU statement expression
//! with control flow is a branch point. Lowering must spill pending operands
//! (binary left operands, earlier call arguments) into temporaries before the
//! branch, or the IR verifier reports `E-IR-SHAPE: operand stack does not
//! match the instructions or terminator` (the kernel's `1UL & smp_load_acquire(p)`
//! and `i + xadd(...)`: `compiletime_assert_atomic_type` is a statement
//! expression with a runtime `if`). Every snippet below was checked with
//! `clang -std=gnu11 -fsyntax-only` (rc=0) and runs natively with the expected
//! exit code.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_in(tag: &str, src: &str) -> utiny_compiler::CheckOutcome {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    Session::new().check(&manifest_in(&p))
}

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

fn assert_clean(tag: &str, src: &str) {
    let out = check_in(tag, src);
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
    assert!(
        !msgs.iter().any(|m| m.contains("E-IR-SHAPE")),
        "{tag}: no E-IR-SHAPE allowed: {msgs:?}"
    );
}

/// Binary right operand is a statement expression with an `if` (the kernel
/// `smp_load_acquire` / `xadd` shape): the pending left operand must survive
/// the branch.
#[test]
fn binary_right_operand_statement_expression_with_if() {
    let src = "\
int f(int c) { return 1 + ({ int v; if (c) v = 2; else v = 3; v; }); }
int main(void) { return f(1) - 3; }
";
    assert_clean("sp1", src);
    assert_eq!(native_exit("sp1", src), 0);
}

/// Both operands are branchy statement expressions.
#[test]
fn two_statement_expression_operands() {
    let src = "\
int f(int c) {
    return ({ int v; if (c) v = 2; else v = 3; v; })
         + ({ int w; if (c) w = 4; else w = 5; w; });
}
int main(void) { return f(1) - 6; }
";
    assert_clean("sp7", src);
    assert_eq!(native_exit("sp7", src), 0);
}

/// A later call argument contains a statement expression: earlier arguments
/// must be spilled into temporaries before its branch.
#[test]
fn later_call_argument_statement_expression() {
    let src = "\
int g(int a, int b) { return a + b; }
int f(int c) { return g(1, ({ int v; if (c) v = 2; else v = 3; v; })); }
int main(void) { return f(1) - 3; }
";
    assert_clean("sp2", src);
    assert_eq!(native_exit("sp2", src), 0);
}

/// A branchy statement expression under a cast and inside a bitwise-and
/// operand (both triggers seen in the kernel inline functions).
#[test]
fn cast_and_bitwise_operand_statement_expression() {
    let src = "\
unsigned long f(int c) {
    unsigned long x = ({ unsigned long v; if (c) v = 0x80UL; else v = 0x40UL; v; });
    return (unsigned long)(1UL & (x >> 6));
}
int main(void) { return (int)f(1) + (int)f(0) - 1; }
";
    assert_clean("sp8", src);
    assert_eq!(native_exit("sp8", src), 0);
}

/// A struct / array initializer list whose second element is a branchy
/// statement expression: earlier element values must not sit on the IR stack
/// across the branch.
#[test]
fn struct_and_array_initializer_lists_with_branchy_element() {
    let src = "\
struct S { int a; int b; };
int f(int c) {
    struct S s = { 1, ({ int v; if (c) v = 2; else v = 3; v; }) };
    int a[2] = { 4, ({ int w; if (c) w = 5; else w = 6; w; }) };
    return s.a + s.b + a[0] + a[1];
}
int main(void) { return f(1) - 12; }
";
    assert_clean("sp9", src);
    assert_eq!(native_exit("sp9", src), 0);
}

/// r16 card 2: an array compound literal whose initializer has a branchy
/// element (the kernel vma_flags_t compound literal with `TASK_EXEC_BIT`'s
/// ternary): the destination pointer must be stored before the branch, not
/// left pending across it.
#[test]
fn array_compound_literal_branchy_element_keeps_stack_clean() {
    let src = "\
typedef int vma_flag_t;
static int first(const vma_flag_t *p) { return p[0] + p[1] + p[2]; }
int f(int c) { return first((const vma_flag_t[]){ 1, c ? 2 : 3, 4 }); }
int main(void) { return f(1) - 7 + f(0) - 8; }
";
    assert_clean("sp10", src);
    assert_eq!(native_exit("sp10", src), 0);
}

/// r16 card 22: a switch in unreachable code still emits case-test blocks
/// that read the scrutinee slot; alloc_slot must declare the slot somewhere
/// even when current is None (blk-settings / topology_common E-IR-LOCAL).
#[test]
fn unreachable_switch_keeps_scrutinee_slot_declared() {
    let src = "\
int f(int x) {
    return 1;
    switch (x) {
    case 1:
        return 2;
    case 2:
        return 3;
    default:
        return 4;
    }
}
int main(void) { return f(1) - 1; }
";
    assert_clean("sp11", src);
    assert_eq!(native_exit("sp11", src), 0);
}
