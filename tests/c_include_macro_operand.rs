//! `#include` operands that are macro invocations (C11 6.10.2p4): when the
//! line does not match the literal `#include <...>` / `#include "..."`
//! forms, the operand tokens must be macro-expanded and the directive
//! reprocessed. linux/7.3.8 `include/trace/define_trace.h:115`
//! (`#include TRACE_INCLUDE(TRACE_INCLUDE_FILE)`) depends on this; every
//! kernel TU including `<trace/define_trace.h>` stopped at E-PP-DIRECTIVE.
//!
//! Strict TDD: TEST-PP-INCLUDE-01..04 must FAIL with E-PP-DIRECTIVE before
//! the expansion fix and PASS after; TEST-PP-INCLUDE-05..06 are guardrails
//! that must hold both before and after (unexpandable operands keep
//! E-PP-DIRECTIVE; literal forms are never macro-expanded).
//!
//! Fixture note: headers live at the top level of the include dir so the
//! workspace capture surface covers them; this suite exercises the
//! preprocessor semantics, not header discovery (see K-01 follow-up).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-inc-macro-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        fs::create_dir_all(path.join("inc")).expect("create include dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(profile: &str) -> String {
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"include_dirs\":[\"inc\"],\"files\":[\"main.c\"],\"stdlib\":true}}"
    )
}

fn prepare(p: &TempProject, profile: &str, src: &str) -> ProjectInput {
    p.write("main.c", src);
    p.write("project.json", &manifest(profile));
    ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest")
}

/// Builds, runs the unit in the VM and asserts the captured stdout.
fn build_and_run(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let input = prepare(p, profile, src);
    let outcome: BuildOutcome = Session::new()
        .build(&input)
        .unwrap_or_else(|e| panic!("must build: {e:?}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Builds expecting failure and returns the first diagnostic code.
fn first_diag_code(p: &TempProject, profile: &str, src: &str) -> String {
    let input = prepare(p, profile, src);
    let report = Session::new().build(&input).expect_err("must fail");
    report
        .diagnostics
        .first()
        .map(|d| d.code.clone())
        .expect("at least one diagnostic")
}

const CFG_H: &str = "#define CFG_VAL 42\n";
const MAIN_RET_CFG: &str = r#"#include <stdio.h>
int main(void) { printf("%d\n", CFG_VAL); return 0; }
"#;

/// TEST-PP-INCLUDE-01: object-like macro spelling an angle header
/// (`#define HDR <cfg.h>` + `#include HDR`).
#[test]
fn test_include_macro_operand_01_angle_object_macro() {
    let p = TempProject::new("01-angle-object");
    p.write("inc/cfg.h", CFG_H);
    build_and_run(
        &p,
        "c11/0.3",
        &format!("#define HDR <cfg.h>\n#include HDR\n{MAIN_RET_CFG}"),
        "42\n",
    );
}

/// TEST-PP-INCLUDE-02: nested expansion then concatenation
/// (`#define NAME cfg.h` + `#define WRAP(n) <n>` + `#include WRAP(NAME)`).
#[test]
fn test_include_macro_operand_02_nested_wrap_concat() {
    let p = TempProject::new("02-nested-wrap");
    p.write("inc/cfg.h", CFG_H);
    build_and_run(
        &p,
        "c11/0.3",
        &format!("#define NAME cfg.h\n#define WRAP(n) <n>\n#include WRAP(NAME)\n{MAIN_RET_CFG}"),
        "42\n",
    );
}

/// TEST-PP-INCLUDE-03: quoted form spelled by an object-like macro
/// (`#define Q "cfg.h"` + `#include Q`).
#[test]
fn test_include_macro_operand_03_quoted_macro() {
    let p = TempProject::new("03-quoted");
    p.write("inc/cfg.h", CFG_H);
    build_and_run(
        &p,
        "c11/0.3",
        &format!("#define Q \"cfg.h\"\n#include Q\n{MAIN_RET_CFG}"),
        "42\n",
    );
}

/// TEST-PP-INCLUDE-04: the linux/7.3.8 define_trace.h shape
/// (`#include TRACE_INCLUDE(TRACE_INCLUDE_FILE)` under c11-native/0.5).
#[test]
fn test_include_macro_operand_04_kernel_trace_shape() {
    let p = TempProject::new("04-trace-shape");
    p.write("inc/cfg.h", CFG_H);
    build_and_run(
        &p,
        "c11-native/0.5",
        &format!(
            "#define TRACE_INCLUDE_FILE cfg\n#define TRACE_INCLUDE(x) <x.h>\n#include TRACE_INCLUDE(TRACE_INCLUDE_FILE)\n{MAIN_RET_CFG}"
        ),
        "42\n",
    );
}

/// TEST-PP-INCLUDE-05: operands that still do not form a literal header
/// after expansion keep the historical E-PP-DIRECTIVE diagnostic
/// (undefined macro / bare filename without brackets).
#[test]
fn test_include_macro_operand_05_unexpanded_operand_still_directive_error() {
    let p = TempProject::new("05-undefined");
    assert_eq!(
        first_diag_code(
            &p,
            "c11/0.3",
            "#include UNDEFINED_HDR\nint main(void) { return 0; }\n"
        ),
        "E-PP-DIRECTIVE"
    );
    let p2 = TempProject::new("05-bare-name");
    assert_eq!(
        first_diag_code(
            &p2,
            "c11/0.3",
            "#define HDR cfg.h\n#include HDR\nint main(void) { return 0; }\n"
        ),
        "E-PP-DIRECTIVE"
    );
}

/// TEST-PP-INCLUDE-06: literal forms take priority and are never
/// macro-expanded — a macro named like the header spelling must not
/// distort a literal operand, and a quoted operand whose inside names a
/// macro must look for that file name, not for the macro's value.
#[test]
fn test_include_macro_operand_06_literal_form_not_expanded() {
    let p = TempProject::new("06a-literal-angle");
    p.write("inc/cfg.h", CFG_H);
    build_and_run(
        &p,
        "c11/0.3",
        &format!("#define cfg 2\n#include <cfg.h>\n{MAIN_RET_CFG}"),
        "42\n",
    );

    let p2 = TempProject::new("06b-literal-quoted");
    p2.write(
        "inc/trap.h",
        "#error \"literal form must not be macro-expanded\"\n",
    );
    assert_eq!(
        first_diag_code(
            &p2,
            "c11/0.3",
            "#define HDR <trap.h>\n#include \"HDR\"\nint main(void) { return 0; }\n"
        ),
        "E-PP-INCLUDE-NOT-FOUND"
    );
}
