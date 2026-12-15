//! GNU double-underscore keyword spellings (`__signed__`, `__const__`,
//! `__volatile__`, `__inline__`) must parse as their canonical keywords in
//! every C profile: real kernel headers typedef the fixed-width types with
//! `typedef __signed__ char __s8;` and everything downstream cascades from
//! that single line.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-gnu-kw-{tag}-{}", std::process::id()));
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

#[test]
fn gnu_signed_spelling_typedefs_cascade() {
    let p = TempProject::new("signed");
    let src = [
        "#include <stdio.h>",
        "typedef __signed__ char __s8;",
        "typedef unsigned char __u8;",
        "typedef __s8 s8;",
        "static __inline__ __const__ char *pick(__u8 v) { (void)v; return \"ok\"; }",
        "int main(void) { s8 v = -3; printf(\"%d\\n\", v == -3 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    let outcome = build(&p, "c11/0.3", &src).expect("gnu spellings must build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, "7\n");
}

/// `__extension__` is GCC's pedantic-warning switch and must tokenize as
/// nothing: the kernel wraps `typedef __signed__ long long __s64;` in it
/// under `#ifdef __GNUC__`, and the fixed-width typedefs cascade from that.
#[test]
fn extension_qualifier_is_transparent() {
    let p = TempProject::new("extq");
    let src = [
        "#include <stdio.h>",
        "__extension__ typedef __signed__ long long __s64;",
        "typedef __s64 s64;",
        "int main(void) { s64 v = -9; printf(\"%d\\n\", v == -9 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    let outcome = build(&p, "c11/0.3", &src).expect("__extension__ typedef must build");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, "7\n");
}
