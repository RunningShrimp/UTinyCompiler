//! r18 card 13: function-pointer / null-pointer-constant ternaries (C11
//! 6.5.15) and GNU `cond ? void_expr : scalar_expr` statements (kernel
//! pgd_clear macro, PM ops `PTR_IF(cond, function)`).

mod common;

use common::lir_testkit::{TempProject, build_c11, build_manifest, vm_exit_and_stdout};

const FN_PTR_SRC: &str = r#"
static int f1(int x) { return x + 1; }
static int f2(int x) { return x + 2; }
static int call_pick(int which, int x)
{
    int (*fp)(int) = which ? f1 : (void *)0;
    int (*fp2)(int) = which ? (void *)0 : f2;
    if (!fp && which) return -1;
    if (!fp2 && !which) return -2;
    return which ? fp(x) : fp2(x);
}
int main(void)
{
    if (call_pick(1, 4) != 5) return 1;
    if (call_pick(0, 4) != 6) return 2;
    return 0;
}
"#;

const VOID_SCALAR_SRC: &str = r#"
static int state;
static void set_state(void) { state = 7; }
static void clear_state(void) { state = 0; }
static void conditional(int c)
{
    c ? set_state() : 0;
    c ? 0 : clear_state();
    if (c) state += 1;
}
int main(void)
{
    conditional(1);
    if (state != 8) return 1;
    0 ? set_state() : 0;
    1 ? 0 : set_state();
    if (state != 8) return 3;
    int z = 0;
    z ? set_state() : 0;
    if (state != 8) return 2;
    return 0;
}
"#;

#[test]
fn function_pointer_null_constant_ternary_runs() {
    let p = TempProject::new("ternary-fnptr");
    let outcome = build_c11(&p, FN_PTR_SRC);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(exit, 0, "VM exit");
}

#[test]
fn gnu_void_scalar_conditional_statement_runs() {
    let p = TempProject::new("ternary-void");
    p.write("main.c", VOID_SCALAR_SRC);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}",
    );
    let outcome = build_manifest(&p);
    let (exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(exit, 0, "VM exit");
}
