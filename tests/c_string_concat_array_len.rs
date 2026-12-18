//! W5-R (2026-12-18): a C11 initializer defect where `clang -std=gnu11 -O0`
//! (Ubuntu clang 21.1.8, x86_64) accepts and utiny rejected or silently
//! mis-derived, pinned through the VM channel: an unsized `char` array
//! initialized by a run of ADJACENT string literals must take its length
//! (C11 6.4.5p4 + 6.7.9p15) and its data from ALL the concatenated literals.
//! Baseline r7 derived the block-scope length from the FIRST literal only
//! (silent wrong sizeof, wrong bounds) and the file-scope length from
//! nothing at all (length 1).
//!
//! TEST-C-INIT-01 — block-scope concat array: sizeof + every byte.
//! TEST-C-INIT-02 — file-scope static concat array: sizeof + bytes.
//! TEST-C-INIT-03 — concat data predicate; bounds check stays enforced.
//! TEST-C-INIT-04 — static local, line-split literal run (16 bytes).
//! TEST-C-INIT-05 — pointer positions unchanged (regression pin).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-w5r-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":true}"#;
    p.write("project.json", manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn expect_stdout(p: &TempProject, src: &str, expected: &str) {
    // The VM stdio shim takes at most one variadic printf argument per call
    // (one value per line); stdio.h comes from the stdlib virtual headers.
    let src = format!("#include <stdio.h>\n{src}");
    let outcome = build(p, &src).unwrap_or_else(|e| panic!("TU must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

fn expect_build_error(p: &TempProject, src: &str, needle: &str) {
    let err = build(p, src).expect_err("TU must be rejected");
    assert!(
        err.contains(needle),
        "diagnostic must mention {needle:?}, got: {err}"
    );
}

/// TEST-C-INIT-01: block scope `const char s[] = "ab" "cde"` — clang:
/// sizeof(s)==6 and the bytes are a b c d e NUL. Baseline r7 derived
/// sizeof 3 (first literal only) and rejected s[3] as out of bounds.
#[test]
fn block_scope_concat_array_length_and_bytes() {
    let p = TempProject::new("blk");
    expect_stdout(
        &p,
        r#"int main(void) {
    const char s[] = "ab" "cde";
    printf("%d\n", (int)sizeof(s));
    printf("%d\n", s[0]);
    printf("%d\n", s[1]);
    printf("%d\n", s[2]);
    printf("%d\n", s[3]);
    printf("%d\n", s[4]);
    printf("%d\n", s[5]);
    return 0;
}
"#,
        "6\n97\n98\n99\n100\n101\n0\n",
    );
}

/// TEST-C-INIT-02: file-scope `static const char g[] = "ab" "cde"` — clang:
/// sizeof(g)==6, g[4]=='e' (101). Baseline r7 reported E-CHECK-ARRAY-BOUNDS
/// "index 4 out of bounds for array length 1".
#[test]
fn file_scope_static_concat_array_length_and_bytes() {
    let p = TempProject::new("file");
    expect_stdout(
        &p,
        r#"static const char g[] = "ab" "cde";
int main(void) {
    printf("%d\n", (int)sizeof(g));
    printf("%d\n", g[0]);
    printf("%d\n", g[2]);
    printf("%d\n", g[4]);
    printf("%d\n", g[5]);
    return 0;
}
"#,
        "6\n97\n99\n101\n0\n",
    );
}

/// TEST-C-INIT-03: the concatenated data is real (clang: 1) and the bounds
/// check still fires against the CORRECTED length (g[6] must stay rejected).
#[test]
fn concat_data_predicate_and_bounds_still_enforced() {
    let p = TempProject::new("pred");
    expect_stdout(
        &p,
        r#"int main(void) {
    const char s[] = "ab" "cde";
    printf("%d\n", s[3] == 'd' && s[4] == 'e');
    return 0;
}
"#,
        "1\n",
    );
    let p2 = TempProject::new("bnd");
    expect_build_error(
        &p2,
        r#"static const char g[] = "ab" "cde";
int main(void) { return g[6]; }
"#,
        "E-CHECK-ARRAY-BOUNDS",
    );
}

/// TEST-C-INIT-04: static local over a line-split literal run — clang:
/// sizeof(usage)==16, bytes 8..14 are " [opts]" and usage[15] is the NUL.
/// Baseline r7 derived sizeof 1 at file scope and 9 at block scope.
#[test]
fn static_local_line_split_literal_run() {
    let p = TempProject::new("usage");
    expect_stdout(
        &p,
        r#"int main(void) {
    static const char usage[] = "usage: x"
        " [opts]";
    printf("%d\n", (int)sizeof(usage));
    printf("%d\n", usage[8]);
    printf("%d\n", usage[9]);
    printf("%d\n", usage[14]);
    printf("%d\n", usage[15]);
    return 0;
}
"#,
        "16\n32\n91\n93\n0\n",
    );
}

/// TEST-C-INIT-05: pointer positions keep their already-correct behavior
/// (clang: 101, 6, 100, 101, 120) — the fix must not break them.
#[test]
fn pointer_positions_unchanged() {
    let p = TempProject::new("ptr");
    expect_stdout(
        &p,
        r#"static const char *names[] = { "ab" "cde", "x" };
int main(void) {
    const char *p = "ab" "cde";
    printf("%d\n", p[4]);
    printf("%d\n", (int)sizeof("ab" "cde"));
    printf("%d\n", names[0][3]);
    printf("%d\n", names[0][4]);
    printf("%d\n", names[1][0]);
    return 0;
}
"#,
        "101\n6\n100\n101\n120\n",
    );
}
