//! W9-J1: the asm register clause of a block-scope register variable
//! (`register long v asm("rdx");`, GNU C; 2026-12-19). Root cause: the
//! file-scope declarator loop consumed `asm("...")` after a declarator name
//! (W5-B: kernel `register unsigned long current_stack_pointer asm("rsp")`),
//! but the block-scope loop stopped after the trailing GNU attributes and
//! reported `expected symbol ;` at `asm`. The kernel declares the value
//! registers of `get_user`/`put_user` (`arch/x86/include/asm/uaccess.h`)
//! this way inside functions.
//!
//! Scope, on purpose: parsing only. No codegen honors the register pin yet
//! (neither for W5-B's file-scope form nor here) — the variable is an
//! ordinary local — so the pin is an open codegen gap that must be closed
//! before an L3 boot may trust `get_user` (kernel-l2 gap list).
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 compiles and
//! runs every positive program below and rejects both negative ones with
//! `expected '(' after 'asm'` / `expected ')'` (probe 2026-12-19).
//! `utiny-r9` (4684ad43a6d06399) reported `expected symbol ;` at each
//! clause.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

const PINNED: &str = r#"static int pinned(void)
{
    register long v1 asm("rdx");
    register long v2 asm("%rdx");
    register unsigned long long v3 asm("%""rdx"), v4 asm("rcx");
    v1 = 5;
    v2 = v1 + 1;
    v3 = (unsigned long long)v2 + 1;
    v4 = v3 + 1;
    return (v1 == 5 && v2 == 6 && v3 == 7 && v4 == 8) ? 0 : 1;
}
int main(void) { return pinned(); }
"#;

/// The kernel's shape: `typeof` base type, concatenated register string, and
/// the variable used by the asm statement that follows.
const GET_USER: &str = r#"typedef unsigned long long u64;
static unsigned long w9_csp;
static int w9_probe2(char *p)
{
	register __typeof__(u64) __val_gu asm("%""rdx");
	asm volatile("call __" "get_user" "_%c[size]" : "=r" (__val_gu), "+r" (w9_csp) : "0" (p), [size] "i" (sizeof(*(p))));
	return (int)__val_gu;
}
int main(void) { return w9_probe2("x"); }
"#;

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
fn check_in(tag: &str, profile: &str, src: &str) -> (bool, Vec<String>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let res = Session::new().check(&manifest_in(&p, profile, false));
    (
        res.ok,
        res.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect(),
    )
}

/// Builds for `utiny-vm64-v2` and runs in the VM: `main`'s return value.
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

/// A pinned local is an ordinary local: the clause changes no value.
#[test]
fn local_register_variables_with_an_asm_clause_keep_their_values() {
    assert_eq!(
        vm_run_in("j1_vm", NATIVE, PINNED),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn local_register_variables_with_an_asm_clause_run_natively() {
    let p = TempProject::new("j1_native");
    p.write("main.c", PINNED);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j1_native"),
        "j1-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The kernel's `get_user` register variable passes `check`.
#[test]
fn kernel_get_user_register_variable_passes_check() {
    let (ok, diags) = check_in("j1_gu", NATIVE, GET_USER);
    assert!(ok, "get_user shape must pass check:\n{}", diags.join("\n"));
}

/// The clause is parsed, not skipped: a missing `(` or `)` is still an error
/// at the clause.
#[test]
fn the_clause_is_parsed_not_skipped() {
    for (tag, src, needle) in [
        (
            "j1_bad1",
            "int main(void) { register long v asm; v = 1; return (int)v; }\n",
            "expected symbol (",
        ),
        (
            "j1_bad2",
            "int main(void) { register long v asm(\"rdx\"; v = 1; return (int)v; }\n",
            "expected symbol )",
        ),
    ] {
        let (ok, diags) = check_in(tag, NATIVE, src);
        assert!(!ok, "{tag} must fail check");
        assert!(
            diags
                .iter()
                .any(|d| d.starts_with("[E-C11-SYNTAX]") && d.contains(needle)),
            "{tag}: expected an [E-C11-SYNTAX] diagnostic mentioning {needle:?}; got:\n{}",
            diags.join("\n")
        );
    }
}

/// `c11/0.3` has no `asm` keyword: the GNU clause stays a syntax error.
#[test]
fn strict_profile_still_rejects_the_gnu_clause() {
    let (ok, diags) = check_in("j1_strict", STRICT, PINNED);
    assert!(
        !ok,
        "strict profile must not accept the clause:\n{}",
        diags.join("\n")
    );
    assert!(
        diags.iter().any(|d| d.starts_with("[E-C11-SYNTAX]")),
        "{diags:?}"
    );
}
