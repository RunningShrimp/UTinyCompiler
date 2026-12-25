//! r18 card 8: aggregate-returning functions lower to LIR via a caller-provided
//! out-buffer (sret) instead of returning a pointer into the callee frame.

mod common;

use common::lir_testkit::{
    TempProject, build_c11, lir_exit_and_stdout, lower_all, vm_exit_and_stdout,
};
use common::native_testkit::{C11_BACKEND, NativeOutcome, expect_run, native_for};

const SRC: &str = r#"
struct pair { long a; int b; };
static struct pair make(long x, int y)
{
    struct pair p;
    p.a = x * 2;
    p.b = y + 1;
    return p;
}
static long use(struct pair p) { return p.a + p.b; }
int main(void)
{
    struct pair p = make(21, 4);
    struct pair q = make(10, 2);
    int direct = make(3, 6).b;
    if (direct != 7) return 1;
    if (q.a != 20 || q.b != 3) return 2;
    return (int)(use(p) - 47);
}
"#;

#[test]
fn aggregate_return_runs_in_vm_lir_and_c11_emit() {
    let p = TempProject::new("aggret");
    let outcome = build_c11(&p, SRC);
    let (vm_exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(vm_exit, 0, "VM oracle exit");
    let funcs = lower_all(&outcome);
    let (lir_exit, _) = lir_exit_and_stdout(&funcs);
    assert_eq!(lir_exit, 0, "LIR interpreter exit");
    match native_for(&p, C11_BACKEND, 0, false, "aggret") {
        NativeOutcome::Run(run) => assert_eq!(run.exit_code, 0, "stderr={}", run.stderr),
        NativeOutcome::Failed(diag) => panic!("c11-emit failed: {} {}", diag.code, diag.message),
    }
    let native = expect_run(native_for(&p, C11_BACKEND, 0, true, "aggret"), "aggret");
    assert_eq!(native.exit_code, 0);
}
