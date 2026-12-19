//! W9-J4: an unsized OUTER array dimension in front of sized inner ones
//! (`static const char t[][10] = { "ab", "cd" };`, 2026-12-19). Two root
//! causes: (1) the file-scope declarator loop consumed a leading `[]` as
//! the whole unsized-array marker and never parsed the inner dimensions, so
//! the next `[` ended the declarator (`expected symbol ;`); (2) the item
//! counter treated a brace-wrapped run of string literals as ONE `char`
//! array (7 for `{ "ab", "cd" }`), right for `char t[]` and wrong when the
//! elements are arrays themselves (two elements).
//!
//! Reference: clang 21.1.8 `-std=gnu11 -Wall -Wextra` x86_64 (probe
//! 2026-12-19): the program below exits 0, i.e. every `sizeof` and value
//! matches. `utiny-r9` (4684ad43a6d06399) stopped at the first `[10]`.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";

/// File-scope objects are `const`: the native lane's LIR lowering rejects
/// mutable file-scope cells (`E-LIR-UNSUPPORTED-INST`), unrelated to the
/// array shape.
const TABLES: &str = r#"static const char t[][10] = { "ab", "cd" };
static const unsigned short m[][4] = { { 1, 2, 3, 4 }, { 5, 6, 7, 8 } };
static const char d[][10] = { [0] = "unknown", [1] = "near ret", [2] = "far/iret" };
enum { LAT, GRAF };
static const unsigned short tr[][4] = { [LAT] = { 1, 2 }, [GRAF] = { 3, 4 } };
int main(void) {
    int r = 0;
    r += sizeof(t) != 20; r += sizeof(t[0]) != 10; r += t[1][0] != 'c'; r += t[1][2] != 0;
    r += sizeof(m) != 16; r += m[1][2] != 7;
    r += sizeof(d) != 30; r += d[2][0] != 'f'; r += d[0][1] != 'n';
    r += sizeof(tr) != 16; r += tr[1][1] != 4;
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

/// The outer length is one per top-level item and the inner dimension
/// stays with the element type; values land in the right element.
#[test]
fn unsized_outer_dimension_takes_its_length_from_the_items() {
    assert_eq!(
        vm_run_in("j4_vm", NATIVE, TABLES),
        0,
        "VM: a nonzero bit marks a wrong sizeof or value"
    );
}

/// The outer length is already fixed at `check` time. (`sizeof(t[0])` in a
/// top-level `_Static_assert` is a separate, older gap of the constant
/// contexts; the VM test covers it inside a function.)
#[test]
fn unsized_outer_dimension_sizes_pass_check() {
    let (ok, diags) = check_in(
        "j4_check",
        NATIVE,
        "static const char t[][10] = { \"ab\", \"cd\" };\n\
         static const char d[][10] = { [0] = \"a\", [1] = \"b\", [2] = \"c\" };\n\
         enum { LAT, GRAF };\n\
         static const unsigned short tr[][4] = { [LAT] = { 1, 2 }, [GRAF] = { 3, 4 } };\n\
         _Static_assert(sizeof(t) == 20, \"two elements of 10\");\n\
         _Static_assert(sizeof(d) == 30, \"three designated elements\");\n\
         _Static_assert(sizeof(tr) == 16, \"two elements of four unsigned short\");\n",
    );
    assert!(ok, "check must pass:\n{}", diags.join("\n"));
}

/// ... and through the `c11-emit` backend.
#[test]
fn unsized_outer_dimension_runs_natively() {
    let p = TempProject::new("j4_native");
    p.write("main.c", TABLES);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j4_native"),
        "j4-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}
