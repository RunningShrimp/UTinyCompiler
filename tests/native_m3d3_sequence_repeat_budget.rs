//! M3-D3: sequence repetition (`seq * n`, `n * seq`) with a count whose result
//! cannot exist must fail the same way on both paths instead of corrupting
//! memory, aborting or hanging (`SPEC-NATIVE-001`, ADR-017 §2.2):
//!
//! - a result whose element count or byte size overflows, or that exceeds the
//!   memory budget: the VM reports `E-VM-MEMORY-BUDGET`, the native binary
//!   traps with `out of memory` and exits with status 1;
//! - a count outside the 64-bit range: the VM reports `E-VM-DYN-TYPE`, the
//!   native binary traps;
//! - an empty sequence is free whatever the count;
//! - a large result that fits the budget is still built.
//!
//! Strict TDD (AGENTS.md R2): the huge-count cases FAIL before the fix. The VM
//! panicked (`capacity overflow`) or aborted inside the allocation, the native
//! binary wrote past its heap, `[] * huge` never returned on either path, and
//! the native binary printed `0` for a count beyond 64 bits.

mod common;

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::lir_testkit::TempProject;
use common::native_testkit::{LLVM_IR_BACKEND, NATIVE_TRAP_EXIT, native_request};
use utiny_compiler::ir::v2::vm::RunLimitsV2;
use utiny_compiler::{ProjectInput, RunOutput, Session};

/// Wall-clock ceiling for one build-and-run, native build included. The
/// programs finish in seconds, so reaching the ceiling means a count was
/// iterated instead of being rejected.
const RUN_LIMIT: Duration = Duration::from_secs(60);

const TRAP_MARKER: &str = "utiny runtime trap: ";

/// How one run ended.
#[derive(Debug, PartialEq, Eq)]
enum Run {
    /// Exit status 0 and the program's stdout.
    Output(String),
    /// A VM fault code, or the message of a native runtime trap.
    Fault(String),
    /// Any other end: a signal, or a non-zero status without a trap.
    Crashed(String),
    /// No result within `RUN_LIMIT`.
    Hung,
}

/// A py3 project whose `main.py` evaluates `expr` and prints `len(x)`.
fn project(tag: &str, src: &str) -> TempProject {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let p = TempProject::new(&format!(
        "m3d3-{tag}-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    p.write("main.py", src);
    p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.py"]
}"#,
    );
    p
}

fn repeat_len(expr: &str) -> String {
    format!("{expr}\nprint(len(x))\n")
}

fn vm_run(src: &str) -> Run {
    let p = project("vm", src);
    let (tx, rx) = mpsc::channel();
    // The VM runs inside this process: a count that is iterated instead of
    // rejected would take the whole test binary with it, so the result is
    // collected under a deadline.
    let worker = std::thread::spawn(move || {
        let _ = tx.send(vm_run_in_process(&p));
    });
    match rx.recv_timeout(RUN_LIMIT) {
        Ok(run) => run,
        // The worker stopped before reporting (a panic inside the VM): raise
        // that panic here so the failure shows its message.
        Err(mpsc::RecvTimeoutError::Disconnected) => match worker.join() {
            Ok(()) => Run::Crashed("VM worker ended without a result".to_owned()),
            Err(payload) => std::panic::resume_unwind(payload),
        },
        Err(mpsc::RecvTimeoutError::Timeout) => Run::Hung,
    }
}

fn vm_run_in_process(p: &TempProject) -> Run {
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let built = Session::new()
        .build(&input)
        .expect("py3 frontend build must succeed");
    match built.program.execute_entry(RunLimitsV2::default()) {
        Ok(RunOutput::V2(exec)) => Run::Output(String::from_utf8_lossy(&exec.stdout).into_owned()),
        Ok(_) => panic!("expected an IR v2 program"),
        Err(diag) => Run::Fault(diag.code.clone()),
    }
}

fn native_run(src: &str) -> Run {
    let p = project("native", src);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let exe = p.0.join("app.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &native_request(LLVM_IR_BACKEND, 0, true, &p.0.join("cache")),
        )
        .expect("native build must succeed");
    native_binary_run(&exe)
}

/// Runs a linked native binary under `RUN_LIMIT`. The programs here print a
/// few bytes at most, so their output is read after the exit status.
fn native_binary_run(exe: &Path) -> Run {
    let mut child = Command::new("/usr/bin/env")
        .arg(exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the native binary");
    let deadline = Instant::now() + RUN_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => panic!("wait for the native binary: {err}"),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Run::Hung;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = child.wait_with_output().expect("collect the native output");
    let stderr = String::from_utf8_lossy(&out.stderr);
    if status.code() == Some(NATIVE_TRAP_EXIT) {
        if let Some((_, message)) = stderr
            .lines()
            .find(|line| line.contains(TRAP_MARKER))
            .and_then(|line| line.split_once(TRAP_MARKER))
        {
            return Run::Fault(message.trim().to_owned());
        }
    }
    match status.code() {
        Some(0) => Run::Output(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => Run::Crashed(status.to_string()),
    }
}

// M3-D3-01: a repetition whose element count does not fit is a memory-budget
// fault, not a panic inside the allocation.
#[test]
fn test_native_m3d3_01_vm_overflowing_count_is_memory_budget_fault() {
    for src in [
        "x = [1, 2] * (2 ** 62 + 1)",
        "x = (2 ** 62 + 1) * [1, 2]",
        "x = [1] * (2 ** 62)",
        "x = (1, 2) * (2 ** 62 + 1)",
    ] {
        let src = repeat_len(src);
        assert_eq!(
            vm_run(&src),
            Run::Fault("E-VM-MEMORY-BUDGET".to_owned()),
            "{src}"
        );
    }
}

// M3-D3-02: a count that fits but exceeds the budget is the same fault.
#[test]
fn test_native_m3d3_02_vm_huge_count_is_memory_budget_fault() {
    for src in [
        "x = [1, 2] * (2 ** 50)",
        "x = (1, 2) * (2 ** 50)",
        "x = [0] * (1 << 21)",
    ] {
        let src = repeat_len(src);
        assert_eq!(
            vm_run(&src),
            Run::Fault("E-VM-MEMORY-BUDGET".to_owned()),
            "{src}"
        );
    }
}

// M3-D3-03: natively an overflowing count traps instead of writing past the heap.
#[test]
fn test_native_m3d3_03_native_overflowing_count_traps() {
    for src in [
        "x = 'ab' * (2 ** 62 + 1)",
        "x = 'a' * 9223372036854775807",
        "x = [1, 2] * (2 ** 62 + 1)",
        "x = [1] * (2 ** 62)",
        "x = (2 ** 62 + 1) * (1, 2)",
    ] {
        let src = repeat_len(src);
        assert_eq!(
            native_run(&src),
            Run::Fault("out of memory".to_owned()),
            "{src}"
        );
    }
}

// M3-D3-04: a count that fits but cannot be allocated traps the same way.
#[test]
fn test_native_m3d3_04_native_huge_count_traps() {
    for src in [
        "x = 'ab' * (2 ** 50)",
        "x = [1, 2] * (2 ** 50)",
        "x = (1, 2) * (2 ** 50)",
    ] {
        let src = repeat_len(src);
        assert_eq!(
            native_run(&src),
            Run::Fault("out of memory".to_owned()),
            "{src}"
        );
    }
}

// M3-D3-05: both paths reject a count outside the 64-bit range.
#[test]
fn test_native_m3d3_05_count_beyond_64_bits_is_rejected() {
    for src in [
        "x = 'ab' * (2 ** 64)",
        "x = [1, 2] * (2 ** 64)",
        "x = (1, 2) * (2 ** 64)",
    ] {
        let src = repeat_len(src);
        assert_eq!(
            vm_run(&src),
            Run::Fault("E-VM-DYN-TYPE".to_owned()),
            "{src}"
        );
        assert_eq!(
            native_run(&src),
            Run::Fault("integer index out of 64-bit range".to_owned()),
            "{src}"
        );
    }
}

// M3-D3-06: an empty sequence is free whatever the count - the count itself is
// never iterated. (The count is on the right throughout: `n * ()` is the
// int x tuple form the VM does not support yet, see M3-D3-07.)
#[test]
fn test_native_m3d3_06_empty_sequence_repeat_is_free() {
    for src in [
        "x = [] * (2 ** 62 + 1)",
        "x = () * (2 ** 62 + 1)",
        "x = '' * (2 ** 62 + 1)",
    ] {
        let src = repeat_len(src);
        assert_eq!(vm_run(&src), Run::Output("0\n".to_owned()), "{src}");
        assert_eq!(native_run(&src), Run::Output("0\n".to_owned()), "{src}");
    }
}

// M3-D3-07: ordinary repetition keeps its meaning, and the budget check does
// not reject a large result that fits: the text is CPython's. `2 * t`
// (int x tuple) is left out: the VM has no such arm yet, a separate
// divergence from the native runtime that this change does not touch.
#[test]
fn test_native_m3d3_07_ordinary_repeat_matches_python() {
    let src = r#"xs = [1, 2]
print(xs * 3, 3 * xs, xs * 0, 0 * xs, xs * -2)
t = (1, 2)
print(t * 2, t * 0)
print("ab" * 3, 3 * "ab", "ab" * 0, "" * 5, [] * 5, () * 5)
print([0] * 4, len([7] * 1000))
print(len([0] * 500000), len("ab" * 200000))
"#;
    let expected = "[1, 2, 1, 2, 1, 2] [1, 2, 1, 2, 1, 2] [] [] []\n\
                    (1, 2, 1, 2) ()\n\
                    ababab ababab   [] ()\n\
                    [0, 0, 0, 0] 1000\n\
                    500000 400000\n";
    assert_eq!(vm_run(src), Run::Output(expected.to_owned()));
    assert_eq!(native_run(src), Run::Output(expected.to_owned()));
}
