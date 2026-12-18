//! W4-C: GNU case ranges `case LOW ... HIGH:` (closed interval of integer
//! constant expressions; every value in the interval acts as a case label).
//! Kernel blocker: include/linux/printk.h:25 (`case '0' ... '7':` followed by
//! `case 'c':` in printk_get_level).
//! Expected values measured with Ubuntu clang 21.1.8 `-std=gnu11 -O0`
//! (probes re-run 2026-12-18; exit codes wrap mod 256, printed values do not):
//!   endpoint/negative/default/mixed program: 1 1 1 0 | 99 10 10 20 99 30 40
//!   40 99 | 1 2 | 1 2 3 3 (probes p1/p6/p7/p8)
//!   printk label shape: 51 99 0
//!   empty range `case 5 ... 3:`: build rc=0 with "warning: empty case range
//!   specified", runtime 0 0 (probe p2)
//! Clang diagnostics: overlapping ranges/singles and duplicate singles are
//! ERRORS ("duplicate case value", rc=1, probes p3/p4); non-constant endpoints
//! are ERRORS ("expression is not an integer constant expression", rc=1,
//! probe p5); ISO `-std=c11` rejects the `...` syntax itself.
//! The VM stdio shim accepts at most one variadic printf argument per call
//! (lower_stdio_call_fn), so the expected stdout lists one value per line.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w4c-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome = build(p, profile, src).unwrap_or_else(|e| panic!("case-range must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Endpoints hit, one-past-end misses, negative range, `default` interplay,
/// and mixed range+single labels in one switch. Values: clang-measured
/// (probes p1/p6/p7/p8, 2026-12-18).
#[test]
fn case_range_endpoints_negatives_default_mixed() {
    let p = TempProject::new("main");
    let src = "\
#include <stdio.h>
int fr(char c) { switch (c) { case '0' ... '7': return 1; } return 0; }
int fn(int v) {
    switch (v) {
    case -5 ... -1: return 10;
    case 0: return 20;
    case 3: return 30;
    case 5 ... 9: return 40;
    default: return 99;
    }
}
int fdef(int v) { switch (v) { case 1 ... 4: return 1; default: return 2; } }
int fm(int v) { switch (v) { case 2 ... 4: return 1; case 9: return 2; } return 3; }
int main(void) {
    printf(\"%d\\n\", fr('0'));
    printf(\"%d\\n\", fr('3'));
    printf(\"%d\\n\", fr('7'));
    printf(\"%d\\n\", fr('8'));
    printf(\"%d\\n\", fn(-6));
    printf(\"%d\\n\", fn(-5));
    printf(\"%d\\n\", fn(-1));
    printf(\"%d\\n\", fn(0));
    printf(\"%d\\n\", fn(1));
    printf(\"%d\\n\", fn(3));
    printf(\"%d\\n\", fn(5));
    printf(\"%d\\n\", fn(9));
    printf(\"%d\\n\", fn(10));
    printf(\"%d\\n\", fdef(2));
    printf(\"%d\\n\", fdef(7));
    printf(\"%d\\n\", fm(4));
    printf(\"%d\\n\", fm(9));
    printf(\"%d\\n\", fm(5));
    printf(\"%d\\n\", fm(1));
    return 0;
}
";
    run_expect_stdout(
        &p,
        "c11-native/0.5",
        &src,
        "1\n1\n1\n0\n99\n10\n10\n20\n99\n30\n40\n40\n99\n1\n2\n1\n2\n3\n3\n",
    );
}

/// The exact printk_get_level label shape (include/linux/printk.h:25): an
/// empty-body range case falling through into a single-char case.
#[test]
fn printk_level_label_shape() {
    let p = TempProject::new("printk");
    let src = "\
#include <stdio.h>
int gl(char c) { switch (c) { case '0' ... '7': case 'c': return c; } return 0; }
int main(void) {
    printf(\"%d\\n\", gl('3'));
    printf(\"%d\\n\", gl('c'));
    printf(\"%d\\n\", gl('x'));
    return 0;
}
";
    run_expect_stdout(&p, "c11-native/0.5", &src, "51\n99\n0\n");
}

/// LOW > HIGH: clang only warns ("empty case range specified", build rc=0)
/// and the label never matches at runtime (probe p2 printed 0 0).
#[test]
fn empty_range_warns_and_never_matches() {
    let p = TempProject::new("empty");
    let src = "\
#include <stdio.h>
int f(int v) { switch (v) { case 5 ... 3: return 1; } return 0; }
int main(void) {
    printf(\"%d\\n\", f(5));
    printf(\"%d\\n\", f(3));
    return 0;
}
";
    let outcome = build(&p, "c11-native/0.5", &src)
        .unwrap_or_else(|e| panic!("empty case range must build like clang (warning only): {e}"));
    assert!(
        outcome
            .warnings
            .iter()
            .any(|w| w.message.contains("empty case range")),
        "empty case range must produce a warning, got: {:?}",
        outcome
            .warnings
            .iter()
            .map(|w| &w.message)
            .collect::<Vec<_>>()
    );
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, "0\n0\n");
}

/// Duplicate single case values are rejected in the GNU dialect like clang
/// ("error: duplicate case value").
#[test]
fn duplicate_single_case_is_rejected() {
    let p = TempProject::new("dup");
    let src = "\
int f(int v) { switch (v) { case 1: return 1; case 1: return 2; } return 0; }
int main(void) { return f(0); }
";
    let err = build(&p, "c11-native/0.5", &src).expect_err("duplicate case must be rejected");
    assert!(err.contains("duplicate case"), "got: {err}");
}

/// A range that overlaps an earlier single case is rejected (clang: "error:
/// duplicate case value").
#[test]
fn range_overlapping_earlier_single_is_rejected() {
    let p = TempProject::new("ovl1");
    let src = "\
int f(int v) { switch (v) { case 3: return 2; case 1 ... 5: return 1; } return 0; }
int main(void) { return f(0); }
";
    let err = build(&p, "c11-native/0.5", &src)
        .expect_err("range overlapping a single case must be rejected");
    assert!(err.contains("duplicate case"), "got: {err}");
}

/// Two overlapping ranges are rejected (clang probe p4: "error: duplicate
/// case value '5'").
#[test]
fn overlapping_ranges_are_rejected() {
    let p = TempProject::new("ovl2");
    let src = "\
int f(int v) { switch (v) { case 1 ... 5: return 1; case 4 ... 9: return 2; } return 0; }
int main(void) { return f(0); }
";
    let err = build(&p, "c11-native/0.5", &src).expect_err("overlapping ranges must be rejected");
    assert!(err.contains("duplicate case"), "got: {err}");
}

/// A single case falling inside an earlier range is rejected (clang probe p3:
/// "error: duplicate case value '3'").
#[test]
fn single_case_inside_earlier_range_is_rejected() {
    let p = TempProject::new("inrng");
    let src = "\
int f(int v) { switch (v) { case 1 ... 5: return 1; case 3: return 2; } return 0; }
int main(void) { return f(0); }
";
    let err =
        build(&p, "c11-native/0.5", &src).expect_err("single case inside a range must be rejected");
    assert!(err.contains("duplicate case"), "got: {err}");
}

/// A non-constant endpoint is rejected (clang probe p5: "error: expression is
/// not an integer constant expression").
#[test]
fn non_constant_endpoint_is_rejected() {
    let p = TempProject::new("varep");
    let src = "\
int f(int v, int a) { switch (v) { case a ... 5: return 1; } return 0; }
int main(void) { return f(0, 1); }
";
    let err = build(&p, "c11-native/0.5", &src)
        .expect_err("non-constant case-range endpoint must be rejected");
    assert!(err.contains("constant"), "got: {err}");
}

/// Status-quo guard: the ISO `c11/0.3` profile keeps rejecting the `...`
/// label syntax exactly as before (the case parse still demands `:`).
#[test]
fn iso_profile_still_rejects_range_syntax() {
    let p = TempProject::new("iso");
    let src = "\
int f(char c) { switch (c) { case '0' ... '7': return 1; } return 0; }
int main(void) { return f('3'); }
";
    let err =
        build(&p, "c11/0.3", &src).expect_err("ISO profile must keep rejecting case-range syntax");
    assert!(err.contains("expected symbol"), "got: {err}");
}
