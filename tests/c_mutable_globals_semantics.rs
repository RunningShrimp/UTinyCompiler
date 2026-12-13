//! Real mutable file-scope globals for the C11 lane (R2-01 rework). The
//! 2026-12-13 stopgap (commit 97e35d4) rejected them because the VM
//! materialized a private stack copy per function. With program-level global
//! cells the cross-function semantics must hold. Strict TDD: this suite must
//! FAIL before the GlobalCell path exists and PASS after.
//!
//! Cases cover: cross-function mutation visibility, initializer replay,
//! self-referential init (n = n_value), multi-global independence, and the
//! const-global regression guard (the stopgap's allowed surface).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-globals-{tag}-{}", std::process::id()));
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

fn build_c11(p: &TempProject, src: &str) -> BuildOutcome {
    p.write("main.c", src);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn vm_stdout(outcome: &BuildOutcome) -> String {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("stdout must be utf-8")
}

#[test]
fn cross_function_increment_is_visible() {
    let p = TempProject::new("counter");
    let src = "#include <stdio.h>\n\
int counter;\n\
void bump(void) { counter = counter + 1; }\n\
int main(void) { bump(); bump(); bump(); printf(\"%d\\n\", counter); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "3\n");
}

#[test]
fn initializer_runs_and_write_is_visible() {
    let p = TempProject::new("init");
    let src = "#include <stdio.h>\n\
int total = 10;\n\
void add(int v) { total = total + v; }\n\
int main(void) { add(5); add(2); printf(\"%d\\n\", total); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "17\n");
}

#[test]
fn self_referential_initializer_uses_init_order() {
    let p = TempProject::new("selfinit");
    let src = "#include <stdio.h>\n\
int n_value = 4;\n\
int n = 4 * n_value;\n\
int main(void) { printf(\"%d\\n\", n); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "16\n");
}

#[test]
fn two_globals_stay_independent() {
    let p = TempProject::new("two");
    let src = "#include <stdio.h>\n\
int a = 1;\n\
int b = 100;\n\
void swap_step(void) { int t = a; a = b; b = t + 1; }\n\
int main(void) { swap_step(); swap_step(); printf(\"%d\\n\", a); printf(\"%d\\n\", b); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "2\n101\n");
}

#[test]
fn const_global_regression_guard() {
    let p = TempProject::new("const");
    let src = "#include <stdio.h>\n\
const int limit = 7;\n\
int main(void) { printf(\"%d\\n\", limit); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "7\n");
}

#[test]
fn mixed_const_and_mutable() {
    let p = TempProject::new("mixed");
    let src = "#include <stdio.h>\n\
const int base = 100;\n\
int offset = 3;\n\
int main(void) { offset = offset + base; printf(\"%d\\n\", offset); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "103\n");
}

#[test]
fn static_local_scalar_persists_across_calls() {
    let p = TempProject::new("sl-scalar");
    let src = "#include <stdio.h>\n\
int bump(void) { static int c; c = c + 1; return c; }\n\
int main(void) { bump(); bump(); printf(\"%d\\n\", bump()); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "3\n");
}

#[test]
fn static_local_array_zero_filled_and_persistent() {
    let p = TempProject::new("sl-array");
    let src = "#include <stdio.h>\n\
void mark(void) { static char buf[4]; if (buf[0] == 0) { buf[0] = 'x'; } else { buf[0] = 'y'; } printf(\"%d\\n\", buf[0]); }\n\
int main(void) { mark(); mark(); mark(); return 0; }\n";
    assert_eq!(vm_stdout(&build_c11(&p, src)), "120\n121\n121\n");
}
