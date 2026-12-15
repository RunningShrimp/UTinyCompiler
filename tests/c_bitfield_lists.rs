//! C11 6.7.2.1 struct-declarator lists: a `,` after a bit-field
//! declarator continues the member list sharing the base type
//! (`u32 stepping : 4, base_model : 4;`). Real-world driver: the
//! kernel's arch/x86 cpuid leaf_types.h, which writes every CPUID leaf
//! as comma-separated bit-fields with trailing line comments.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-bf-list-{tag}-{}", std::process::id()));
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
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, src: &str, expected: &str) {
    let outcome = build(p, src).unwrap_or_else(|e| panic!("bit-field list must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// Named bit-fields separated by commas with trailing line comments, the
/// exact shape of leaf_types.h CPUID leaf structures.
#[test]
fn comma_separated_named_bitfields_with_comments() {
    let p = TempProject::new("named");
    let src = [
        "#include <stdio.h>",
        "typedef unsigned int u32;",
        "struct CPU { u32 stepping : 4, // Stepping ID",
        "                  base_model : 4; // Base CPU model ID",
        "             u32 model : 8, family : 8; };",
        "int main(void) { struct CPU c = {0}; c.stepping = 3; c.base_model = 1;",
        "                 c.model = 150; c.family = 6;",
        "                 printf(\"%d\\n\", c.stepping + c.base_model * 10 + c.family * 100);",
        "                 return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, &src, "613\n");
}

/// An anonymous zero-width-adjacent bit-field may also precede a comma
/// and the next struct-declarator (`int : 3, named : 4;`).
#[test]
fn anonymous_bitfield_then_comma_named() {
    let p = TempProject::new("anon");
    let src = [
        "#include <stdio.h>",
        "struct Flags { int : 3, named : 4; };",
        "int main(void) { struct Flags f = {0}; f.named = 5;",
        "                 printf(\"%d\\n\", (int)sizeof(struct Flags) + f.named);",
        "                 return 0; }",
    ]
    .join("\n");
    // 7 bits pack into one 4-byte int storage unit: sizeof == 4.
    run_expect_stdout(&p, &src, "9\n");
}
