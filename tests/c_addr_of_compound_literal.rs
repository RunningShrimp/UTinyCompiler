//! W9L-B3 (2026-12-19): `&` applied to a compound literal — it is an lvalue (C11 6.5.2.5p5), so the
//! result is a pointer to the literal's own storage.
//!
//! Kernel shape (RP14, r10): `file_open_root(&(struct path){.mnt = mnt, .dentry = mnt->mnt_root}, …)`
//! (`include/linux/fs.h:2501`, 490 translation units contain the error). r10 (`dc3d914a3c0d2b37`)
//! rejects every `&(T){…}` with `E-C11-LVALUE: operand of '&' must be an addressable lvalue`.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` compiles the matrix (probe
//! `fix/w9lbd/probe/q01…q05`, 2026-12-19). Strict TDD (R2): the three "accepted" tests must FAIL
//! before the fix; the guard must stay green before and after.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// `r` counts the checks that failed; the program exits 0 when every address points at storage
/// that the literal owns (writes through the pointer reach it, the array keeps its length).
const MATRIX: &str = "struct point { int x; int y; };\n\
static int sum(const struct point *p) { return p->x + p->y; }\n\
int main(void)\n\
{\n\
	int r = 0;\n\
	r += sum(&(struct point){ .x = 3, .y = 4 }) != 7;\n\
	struct point local = { 5, 6 };\n\
	r += sum(&(struct point){ local.x, local.y + 1 }) != 12;\n\
	int *q = &(int){ 9 };\n\
	r += *q != 9;\n\
	*q = 10;\n\
	r += *q != 10;\n\
	int (*arr)[3] = &(int[]){ 1, 2, 3 };\n\
	r += (*arr)[2] != 3;\n\
	const struct point *cp = &(const struct point){ 1, 2 };\n\
	r += cp->y != 2;\n\
	return r;\n\
}\n";

fn manifest_in(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn vm_exit(p: &TempProject, profile: &str, src: &str) -> i32 {
    let outcome = Session::new()
        .build(&manifest_in(p, profile, src))
        .unwrap_or_else(|e| {
            panic!(
                "must build:\n{}",
                e.diagnostics
                    .iter()
                    .map(|d| format!("[{}] {}: {}", d.code, d.stage, d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => 1,
    }
}

/// TEST-C-ADDR-COMPOUND-LIT-01: struct, scalar, array and const-qualified literals, on the VM.
#[test]
fn address_of_compound_literal_points_at_its_storage_on_the_vm() {
    let p = TempProject::new("addr-cl-vm");
    assert_eq!(
        vm_exit(&p, NATIVE, MATRIX),
        0,
        "VM: a nonzero bit marks a wrong address"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn address_of_compound_literal_points_at_its_storage_natively() {
    let p = TempProject::new("addr-cl-native");
    Session::new()
        .build(&manifest_in(&p, NATIVE, MATRIX))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "addr-cl-native"),
        "addr-cl-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// The same shapes pass `check`.
#[test]
fn address_of_compound_literal_passes_check() {
    let p = TempProject::new("addr-cl-check");
    let res = Session::new().check(&manifest_in(&p, NATIVE, MATRIX));
    assert!(res.ok, "{:#?}", res.diagnostics);
}

/// Guard: `&` on something that is not an lvalue keeps its diagnostic.
#[test]
fn address_of_a_value_keeps_its_diagnostic() {
    let p = TempProject::new("addr-cl-guard");
    let res = Session::new().check(&manifest_in(
        &p,
        NATIVE,
        "struct point { int x; int y; };\nint main(void) { struct point local = { 1, 2 }; int *q = &(local.x + 1); return *q; }\n",
    ));
    assert!(
        res.diagnostics.iter().any(|d| {
            d.code == "E-C11-LVALUE"
                && d.message
                    .contains("operand of '&' must be an addressable lvalue")
        }),
        "expected E-C11-LVALUE, got {:#?}",
        res.diagnostics
    );
}
