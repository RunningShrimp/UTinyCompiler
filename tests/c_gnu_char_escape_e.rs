//! W9-J3: the GNU `\e` escape in character constants (`'\e'` is ESC, 27;
//! 2026-12-19). Root cause: the string-literal decoder already accepted
//! `\e` (`"\e[0m"`), but `decode_char_literal` keeps a table of its own
//! without it, so `char c = '\e';` failed with `invalid character literal`.
//!
//! Reference: clang 21.1.8 x86_64 (probe 2026-12-19): `-std=gnu11 -Wall
//! -Wextra` compiles and runs the program below; only `-pedantic-errors`
//! objects (`use of non-standard escape character '\e'`). The escape stays
//! accepted in the strict profile exactly like its string-literal form is
//! today; tightening both is a separate decision. `utiny-r9`
//! (4684ad43a6d06399) reported `invalid character literal` at each use.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

const NATIVE: &str = "c11-native/0.5";
const STRICT: &str = "c11/0.3";

/// Objects are locals: the native lane's LIR lowering rejects mutable
/// file-scope cells (`E-LIR-UNSUPPORTED-INST`), which has nothing to do
/// with the escape.
const ESC: &str = "\
int main(void) {\n\
\tchar c = '\\e';\n\
\tchar s[] = \"\\e[0m\";\n\
\treturn (c == 27 && '\\e' == '\\x1b' && s[0] == c && s[2] == '0' && sizeof(s) == 5) ? 0 : 1;\n\
}\n";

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

/// `'\e'` is 27 in both profiles, and the string form is unchanged.
#[test]
fn char_constant_e_is_esc() {
    assert_eq!(
        vm_run_in("j3_vm", NATIVE, ESC),
        0,
        "VM: a nonzero bit marks a wrong value"
    );
    assert_eq!(
        vm_run_in("j3_strict", STRICT, ESC),
        0,
        "VM (strict): a nonzero bit marks a wrong value"
    );
}

/// ... through the `c11-emit` backend.
#[test]
fn char_constant_e_is_esc_natively() {
    let p = TempProject::new("j3_native");
    p.write("main.c", ESC);
    Session::new()
        .build(&manifest_in(&p, NATIVE, true))
        .unwrap_or_else(|e| panic!("native channel must build: {e:?}"));
    let run = expect_run(
        native_for(&p, C11_BACKEND, 0, true, "j3_native"),
        "j3-native",
    );
    assert_eq!(run.exit_code, 0, "native: {run:?}");
}

/// Only `\e` is added: an escape without any meaning is still rejected
/// (clang warns and reads `'\q'` as `'q'`; that leniency is not adopted).
#[test]
fn an_unknown_escape_in_a_char_constant_is_still_rejected() {
    let (ok, diags) = check_in(
        "j3_bad",
        NATIVE,
        "int main(void) { char c = '\\q'; return c; }\n",
    );
    assert!(!ok, "'\\q' must fail check");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("[E-C11-SYNTAX]") && d.contains("invalid character literal")),
        "{diags:?}"
    );
}
