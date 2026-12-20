//! r14 card 10: constant-condition ternaries and short-circuit logicals do
//! not evaluate or diagnose their unselected arm (the kernel's
//! `_calc_vm_trans` expands nested constant ternaries whose unselected arm
//! computes `((bit1) / (bit2))` = 0 as a divisor; include/linux/mman.h:156,
//! 26 RP17 containing TUs).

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

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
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

fn diagnostics(tag: &str, src: &str) -> Vec<String> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    out.diagnostics.iter().map(|d| d.code.clone()).collect()
}

#[test]
fn kernel_calc_vm_trans_dead_arm_divisor_is_not_evaluated() {
    let src = "\
#define _calc_vm_trans(x, bit1, bit2) \\
  ((!(bit1) || !(bit2)) ? 0 : \\
  ((bit1) <= (bit2) ? ((x) & (bit1)) * ((bit2) / (bit1)) \\
   : ((x) & (bit1)) / ((bit1) / (bit2))))
static unsigned long pick(unsigned long flags) {
    return _calc_vm_trans(flags, 0x2000, 0x4000) |
           _calc_vm_trans(flags, 0, 0x100);
}
int main(void) { return pick(0x2000) == 0x4000 ? 0 : 1; }
";
    check_clean("calc-vm", src);
    assert_eq!(native_exit("calc-vm", src), 0);
}

#[test]
fn constant_ternary_and_short_circuit_skip_dead_arm() {
    let src = "\
static int first(void) { return 1 ? 5 : 1 / 0; }
static int second(int x) {
    return (0 && (1 / 0)) + (1 || (1 / 0)) + (x && 0);
}
int main(void) {
    if (first() != 5) return 1;
    if (second(5) != 1) return 2;
    return 0;
}
";
    check_clean("dead-arms", src);
    assert_eq!(native_exit("dead-arms", src), 0);
}

#[test]
fn live_or_nonconstant_division_by_zero_still_reports() {
    let direct = "int f(void) { return 1 / 0; } int main(void) { return 0; }";
    assert!(
        diagnostics("div-direct", direct)
            .iter()
            .any(|c| c == "E-CHECK-DIV-ZERO"),
        "direct constant division by zero must stay diagnosed"
    );
    let live = "int f(int x) { return x && (1 / 0); } int main(void) { return 0; }";
    assert!(
        diagnostics("div-live", live)
            .iter()
            .any(|c| c == "E-CHECK-DIV-ZERO"),
        "non-constant short-circuit RHS must stay diagnosed"
    );
}
