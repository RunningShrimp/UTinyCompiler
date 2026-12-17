//! K-14 companion suite: block-scope `typedef` (C11 6.7p1, 6.2.1 block
//! scoping) plus block-scope storage-class regression guards (`auto`,
//! `register`, `_Alignas`, `static _Thread_local`). Baseline rejects
//! block-scope `typedef` with `E-C11-SYNTAX: expected expression`; the other
//! storage classes already parse and these tests pin them.
//!
//! Test IDs: K14-TD-01..K14-TD-04.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-k14-typedef-{tag}-{}", std::process::id()));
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
            panic!("K14-TD: build must succeed, got diagnostics: {codes:?}");
        }
    }
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("K14-TD: expected a V2 program"),
    };
    let exec =
        execute_v2_with_output(verified, RunLimitsV2::default()).expect("K14-TD: VM must run");
    String::from_utf8(exec.stdout).expect("K14-TD: stdout must be utf-8")
}

// K14-TD-01: a block-scope typedef names a type usable in its block.
#[test]
fn block_scope_typedef_object() {
    let p = TempProject::new("obj");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int h(int x) { typedef int ti; ti v = x * 2; return v + 1; }
int main(void) { printf("%d\n", h(5)); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "11\n");
}

// K14-TD-02: block typedefs of array and pointer types resolve to layouts.
#[test]
fn block_scope_typedef_array_and_pointer() {
    let p = TempProject::new("arr");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int h(void) {
    typedef int arr[2];
    typedef int *p;
    arr a;
    a[0] = 3;
    a[1] = 4;
    p q = &a[1];
    return *q + a[0];
}
int main(void) { printf("%d\n", h()); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "7\n");
}

// K14-TD-03: scoping guard — the typedef must die with its block; using the
// name outside must stay a syntax error (guards a global-leak rework).
#[test]
fn block_typedef_scoped_to_block() {
    let p = TempProject::new("leak");
    p.write(
        "main.c",
        "int h(int x) { { typedef int ti; ti v = x; return v + 1; } }\n\
         ti outer(void) { return 0; }\n\
         int main(void) { return 0; }\n",
    );
    p.write("project.json", &manifest());
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    assert!(
        Session::new().build(&input).is_err(),
        "K14-TD: block typedef must not leak past its block"
    );
}

// K14-TD-04: regression guards — `auto`, `register`, `_Alignas` and
// `static _Thread_local` object declarations at block scope.
#[test]
fn register_auto_alignas_thread_local_build() {
    let p = TempProject::new("storage");
    let outcome = build_outcome(
        &p,
        r#"#include <stdio.h>
int h(int x) {
    auto int a = x;
    register int r = x;
    _Alignas(8) int al = x;
    static _Thread_local int t;
    t = a + r + al;
    return t;
}
int main(void) { printf("%d\n", h(2)); return 0; }
"#,
    );
    assert_eq!(vm_stdout(&outcome), "6\n");
}
