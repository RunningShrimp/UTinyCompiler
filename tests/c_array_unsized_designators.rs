//! W9-J5: the length of an unsized array whose initializer uses designators
//! (`int a[] = { [5] = 1 };`, 2026-12-19). Root cause: the item counter
//! counted items only — one for `{ [5] = 1 }` — so the array got length 1
//! and the initializer lowering, which positions the items correctly,
//! rejected the valid designator: `E-TYPE-ARRAY-INIT: array designator
//! index 5 out of bounds for length 1`. C11 6.7.9p22: the length is one
//! past the highest position an item touches; `[n] =` moves the position.
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below exits 0. `utiny-r9` (4684ad43a6d06399)
//! reported the out-of-bounds designator at the first definition.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// File-scope objects are `const`: the native lane's LIR lowering rejects
/// mutable file-scope cells (`E-LIR-UNSUPPORTED-INST`), unrelated to the
/// designators.
const PROGRAM: &str = r#"static const int a[] = { [5] = 1 };
static const int b[] = { [2] = 1, 2 };
static const char c[] = { [3] = 'x' };
enum { X = 2, Y };
static const int d[] = { [X] = 7, 8 };
static const int e[] = { 1, [0] = 2 };
typedef char Row[4];
static const Row rows[] = { "ab", "cd" };
int main(void) {
    int r = 0;
    r += sizeof(a) != 24; r += a[5] != 1; r += a[4] != 0;
    r += sizeof(b) != 16; r += b[2] != 1; r += b[3] != 2;
    r += sizeof(c) != 4; r += c[3] != 'x';
    r += sizeof(d) != 16; r += d[2] != 7; r += d[3] != 8;
    r += sizeof(e) != 4; r += e[0] != 2;
    r += sizeof(rows) != 8; r += rows[1][0] != 'c';
    return r;
}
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

/// The length is one past the highest position an item touches, the items
/// land where their designators say, and the holes are zero.
#[test]
fn designated_items_set_the_length() {
    assert_eq!(
        vm_run_in("j5_vm", NATIVE, PROGRAM),
        0,
        "VM: a nonzero bit marks a wrong sizeof or value"
    );
}

/// The length is already fixed at `check` time.
#[test]
fn designated_lengths_pass_check() {
    let (ok, diags) = check_in(
        "j5_check",
        NATIVE,
        "static int a[] = { [5] = 1 };\n\
         static int b[] = { [2] = 1, 2 };\n\
         _Static_assert(sizeof(a) == 24, \"six elements\");\n\
         _Static_assert(sizeof(b) == 16, \"four elements\");\n",
    );
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// A designator that names no position the array reaches is still an error
/// at the initializer, not a silently longer array.
#[test]
fn an_out_of_range_designator_is_still_rejected() {
    let (ok, diags) = check_in(
        "j5_bad",
        NATIVE,
        "static int a[2] = { [3] = 1 };\nint main(void) { return a[0]; }\n",
    );
    assert!(!ok, "check must fail");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-TYPE-ARRAY-INIT]") && d.contains("out of bounds")),
        "{diags:?}"
    );
}

/// ... and through the `c11-emit` backend.
#[test]
fn designated_items_run_natively() {
    let p = TempProject::new("j5_native");
    p.write("main.c", PROGRAM);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j5_native"),
        "j5-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}
