//! N-01f red/green suite: same-name file-scope redeclarations after a
//! definition (C11 6.2.7). Regression (N-01d follow-up): the kernel
//! `EXPORT_SYMBOL(sym)` expansion (include/linux/export.h `__EXPORT_SYMBOL`:
//! `extern typeof(sym) sym;`, then `__ADDRESSABLE(sym)`'s static `&sym`
//! initializer) made `utiny check` reject every exporting translation unit
//! with `E-C11-DECLARATION ... unknown identifier`: the trailing extern
//! interface declaration shadowed the definition in the by-name global maps.
//! Expected values are judged against clang `-std=gnu11` (measured
//! 2026-12-18, evidence: /home/admi/utiny-work/fix/n01f/logs/clang.txt).
//!
//! Test IDs: N01F-REDECL-01/02/03/06/07 (defect A) — the adjacent
//! unsized-array length defect (N01F-REDECL-04/05/08) lands with the
//! composite-length follow-up commit.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::native_testkit::run_cli;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-n01f-redecl-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

fn manifest() -> String {
    "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}"
        .to_owned()
}

fn build_outcome(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write("project.json", &manifest());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    match Session::new().build(&input) {
        Ok(outcome) => outcome,
        Err(report) => {
            let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
            panic!(
                "N01F build must succeed, got diagnostics: {codes:?}\n{:#?}",
                report.diagnostics
            );
        }
    }
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("N01F: expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("N01F: VM must run");
    String::from_utf8(exec.stdout).expect("N01F: stdout must be utf-8")
}

// N01F-REDECL-01 (defect A, minimal repro; clang rc=0): array definition,
// `typeof` redeclaration (EXPORT_SYMBOL idiom) and a static initializer
// holding `&tbl[0]` (__ADDRESSABLE idiom). Baseline: E-C11-DECLARATION
// "unknown identifier tbl" at the static initializer.
#[test]
fn typeof_redecl_after_array_definition_keeps_definition() {
    let p = TempProject::new("redecl01");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
const unsigned char tbl[] = {1, 2, 3};
extern typeof(tbl) tbl;
static const void *orch_p = &tbl[0];
int read_tbl(void) { return tbl[1]; }
int main(void) { printf("%d\n", read_tbl()); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "2\n");
}

// N01F-REDECL-02 (regression lock, green on baseline too): scalar definition
// plus `typeof` redeclaration; the definition must stay the storage owner.
#[test]
fn typeof_redecl_after_scalar_definition_stays_mutable() {
    let p = TempProject::new("redecl02");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
static int counter;
extern typeof(counter) counter;
int bump(void) { return ++counter; }
int main(void) { bump(); bump(); printf("%d\n", counter); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "2\n");
}

// N01F-REDECL-03 (regression lock): function definition plus `typeof`
// redeclaration (kernel EXPORT_SYMBOL for functions) still calls the body.
#[test]
fn typeof_redecl_after_function_definition_calls_body() {
    let p = TempProject::new("redecl03");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int helper(int x) { return x + 1; }
extern typeof(helper) helper;
int call(void) { return helper(1); }
int main(void) { printf("%d\n", call()); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "2\n");
}

// N01F-REDECL-06 (defect A, native track; clang rc=0): the EXPORT_SYMBOL-
// shaped TU must still compile to an object and `tbl` must be a DEFINED
// symbol there (not an undefined reference): the extern redeclaration is
// interface, the definition owns the storage. Symbol classes are asserted
// on the llvm-ir backend, which emits named data symbols (`utiny.g.tbl`);
// the c11-emit backend inlines const globals into literals and produces no
// data symbol for them even without the redeclaration (measured 2026-12-18,
// see logs/diag6), so for c11-emit only the successful object build and the
// absence of an undefined `tbl` reference are asserted.
fn native_obj_symbols(backend: &str, tag: &str, src: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    p.write("project.json", &manifest());
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    );
    assert!(
        out.status.success(),
        "N01F: native --emit obj ({backend}) must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let listed = Command::new("nm")
        .arg(p.0.join("app.o"))
        .output()
        .expect("N01F: spawn nm");
    assert!(
        listed.status.success(),
        "N01F: nm must read the object: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8_lossy(&listed.stdout).into_owned()
}

#[test]
fn native_obj_typeof_redecl_tbl_is_defined_symbol() {
    let src = "const unsigned char tbl[] = {1, 2, 3};\n\
               extern typeof(tbl) tbl;\n\
               static const void *orch_p = &tbl[0];\n\
               int user(void) { return tbl[1]; }\n\
               int main(void) { return user() == 2 ? 0 : 1; }\n";
    let c11_syms = native_obj_symbols("c11-emit", "redecl06-c11", src);
    assert!(
        !c11_syms
            .lines()
            .any(
                |l| l.split_whitespace().last().map(|s| s.ends_with("tbl")) == Some(true)
                    && l.split_whitespace().any(|t| t == "U")
            ),
        "N01F: c11-emit must not demote tbl to an undefined reference:\n{c11_syms}"
    );
    let syms = native_obj_symbols("llvm-ir", "redecl06-llvm", src);
    let tbl_lines: Vec<&str> = syms
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .last()
                .map(|s| s.strip_prefix('_').unwrap_or(s).ends_with("tbl"))
                .unwrap_or(false)
        })
        .collect();
    assert_eq!(
        tbl_lines.len(),
        1,
        "N01F: tbl must appear exactly once in the object:\n{syms}"
    );
    let class = tbl_lines[0].split_whitespace().nth(1).unwrap_or("?");
    assert_ne!(class, "U", "N01F: tbl must be a DEFINED symbol:\n{syms}");
}

// N01F-REDECL-07 (defect A value semantics): a definition followed by an
// extern interface declaration must keep BOTH the storage value (s.a == 5)
// and the resolvable name. Baseline: the interface shadows the definition,
// the init-segment run drops it and the VM reads 0.
#[test]
fn extern_redecl_after_struct_definition_keeps_initializer() {
    let p = TempProject::new("redecl07");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
struct S { int a; };
struct S s = {5};
extern struct S s;
int main(void) { printf("%d\n", s.a); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "5\n");
}

// N01F-REDECL-04 (defect B, clang judge: tbl[2]==3, sizeof==3): an unsized
// `extern` redeclaration after the definition must NOT shrink the known
// length to the unsized-fallback placeholder (1). Baseline:
// E-CHECK-ARRAY-BOUNDS "constant index 2 out of bounds for array length 1".
#[test]
fn unsized_extern_redecl_after_definition_keeps_length() {
    let p = TempProject::new("redecl04");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
const unsigned char tbl[] = {1, 2, 3};
extern const unsigned char tbl[];
int main(void) { printf("%d\n", tbl[2]); printf("%d\n", (int)sizeof(tbl)); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "3\n3\n");
}

// N01F-REDECL-05 (declaration-before-definition order; clang judge:
// tbl[1]==20, sizeof==6): `extern T x[];` first, sized definition after.
#[test]
fn unsized_extern_decl_before_sized_definition() {
    let p = TempProject::new("redecl05");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
extern const unsigned short tbl[];
const unsigned short tbl[] = {10, 20, 30};
int main(void) { printf("%d\n", tbl[1]); printf("%d\n", (int)sizeof(tbl)); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "20\n6\n");
}

// N01F-REDECL-08 (defect B composite; clang judge: sizeof==20, tbl[4]==0):
// a sized extern declaration followed by an unsized tentative definition —
// the composite type keeps the known length (C11 6.2.7). Baseline degraded
// to the length-1 placeholder.
#[test]
fn sized_extern_then_unsized_tentative_keeps_length() {
    let p = TempProject::new("redecl08");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
extern const int tbl[5];
const int tbl[];
int main(void) { printf("%d\n", (int)sizeof(tbl)); printf("%d\n", tbl[4]); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "20\n0\n");
}
