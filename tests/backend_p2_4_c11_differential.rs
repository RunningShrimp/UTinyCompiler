//! Phase 2 P2-4 red tests (2/2): `VM(Oracle) == Native(-O0) == Native(-O2)`
//! through the `c11-emit` backend (`ADR-018` Phase 2 pillar 2) for the whole
//! LIR corpus - normal exits and runtime faults alike - with safety checks on,
//! and with them off for the programs that never execute an unsafe operation.

mod common;

use common::lir_corpus::{RETURNING, TRAPPING};
use common::lir_testkit::{TempProject, VmOutcome, build_c11, vm_outcome};
use common::native_testkit::{
    C11_BACKEND, LLVM_IR_BACKEND, NATIVE_TRAP_EXIT, NativeRun, expect_run, native_for,
    native_trap_code,
};
use utiny_compiler::BuildOutcome;

/// utiny `-O` levels whose native output must both match the VM.
const OPT_LEVELS: [u8; 2] = [0, 2];
/// Corpus programs both backends can compile: they must agree with each other.
const DUAL_TAGS: [&str; 3] = ["scalar-loop", "branch-phi", "recursion"];

fn same_as_vm(run: &NativeRun, exit: i32, stdout: &[u8], tag: &str) {
    assert!(
        !run.stderr.contains("utiny runtime trap"),
        "{tag} must not fault: {}",
        run.stderr
    );
    assert_eq!(run.exit_code, exit & 0xff, "exit status for {tag}");
    assert_eq!(
        run.stdout,
        stdout,
        "stdout for {tag}: {:?}",
        String::from_utf8_lossy(&run.stdout)
    );
}

fn vm_exit(outcome: &BuildOutcome, tag: &str) -> (i32, Vec<u8>) {
    let VmOutcome::Exit(exit, stdout) = vm_outcome(outcome) else {
        panic!("{tag} returns normally in the VM")
    };
    (exit, stdout)
}

// P2-4-10: ADR-018 pillar 2 - every program that returns in the VM returns the
// same status and prints the same bytes natively at -O0 and at -O2.
#[test]
fn test_backend_p2_4_10_vm_equals_native_o0_equals_native_o2() {
    for (tag, src, pinned) in RETURNING {
        let p = TempProject::new(&format!("p24-10-{tag}"));
        let outcome = build_c11(&p, src);
        let (exit, stdout) = vm_exit(&outcome, tag);
        assert_eq!(exit, *pinned, "VM oracle exit status for {tag}");
        for level in OPT_LEVELS {
            let name = format!("{tag} at -O{level}");
            same_as_vm(
                &expect_run(native_for(&p, C11_BACKEND, level, true, tag), &name),
                exit,
                &stdout,
                &name,
            );
        }
    }
}

// P2-4-11: a program that faults in the VM faults natively with the same
// `E-VM-*` code, at -O0 and at -O2 - optimization never removes a fault.
#[test]
fn test_backend_p2_4_11_vm_faults_equal_native_faults() {
    for (tag, src, code) in TRAPPING {
        let p = TempProject::new(&format!("p24-11-{tag}"));
        let outcome = build_c11(&p, src);
        assert_eq!(
            vm_outcome(&outcome),
            VmOutcome::Trap((*code).to_owned()),
            "{tag}"
        );
        for level in OPT_LEVELS {
            let name = format!("{tag} at -O{level}");
            let run = expect_run(native_for(&p, C11_BACKEND, level, true, tag), &name);
            assert_eq!(run.exit_code, NATIVE_TRAP_EXIT, "exit status for {name}");
            assert_eq!(
                native_trap_code(&run.stderr),
                Some(*code),
                "{name}: native stderr {:?}",
                run.stderr
            );
        }
    }
}

// P2-4-12: safety checks off drop the guards; for a program that never
// executes an unsafe operation the results are the ones the VM gives.
#[test]
fn test_backend_p2_4_12_safety_off_keeps_results_for_safe_programs() {
    for (tag, src, _) in RETURNING {
        let p = TempProject::new(&format!("p24-12-{tag}"));
        let outcome = build_c11(&p, src);
        let (exit, stdout) = vm_exit(&outcome, tag);
        for level in OPT_LEVELS {
            let name = format!("{tag} safety off at -O{level}");
            same_as_vm(
                &expect_run(native_for(&p, C11_BACKEND, level, false, tag), &name),
                exit,
                &stdout,
                &name,
            );
        }
    }
}

// P2-4-13: two backends, one verified program - on the C-family core the
// stack-IR `llvm-ir` backend and the SSA-LIR `c11-emit` backend agree.
#[test]
fn test_backend_p2_4_13_both_backends_agree_on_the_c_core() {
    for (tag, src, _) in RETURNING.iter().filter(|(t, ..)| DUAL_TAGS.contains(t)) {
        let p = TempProject::new(&format!("p24-13-{tag}"));
        let outcome = build_c11(&p, src);
        let (exit, stdout) = vm_exit(&outcome, tag);
        for level in OPT_LEVELS {
            for backend in [LLVM_IR_BACKEND, C11_BACKEND] {
                let name = format!("{tag} {backend} at -O{level}");
                same_as_vm(
                    &expect_run(native_for(&p, backend, level, true, tag), &name),
                    exit,
                    &stdout,
                    &name,
                );
            }
        }
    }
}
