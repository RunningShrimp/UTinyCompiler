//! Workspace-level forced includes (`forced_includes` in project.json), the
//! utiny equivalent of clang/gcc's `-include` flag. Kernel-style builds force
//! `kconfig.h` into every translation unit before its first line; without
//! this the translation unit cannot see CONFIG_* macros or IS_ENABLED.
//! Strict TDD: this suite must FAIL (manifest rejects the unknown key) before
//! the loader/plumbing exists and PASS after.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-forced-{tag}-{}", std::process::id()));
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

fn manifest(forced: Option<&str>) -> String {
    let forced_field = match forced {
        Some(list) => format!(",\"forced_includes\":{list}"),
        None => String::new(),
    };
    format!(
        "{{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true{forced_field}}}"
    )
}

fn build_with(p: &TempProject) -> Result<BuildOutcome, String> {
    let input =
        ProjectInput::from_manifest_file(p.0.join("project.json")).map_err(|e| format!("{e:?}"))?;
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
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
fn forced_include_defines_macro() {
    let p = TempProject::new("config");
    p.write("config.h", "#define CONFIG_HZ 250\n");
    p.write("main.c", "#include <stdio.h>\n#if CONFIG_HZ != 250\n#error wrong HZ\n#endif\nint main(void) { printf(\"%d\\n\", CONFIG_HZ); return 0; }\n");
    p.write("project.json", &manifest(Some("[\"config.h\"]")));
    let outcome = build_with(&p).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "250\n");
}

#[test]
fn forced_include_function_like_macro() {
    let p = TempProject::new("isenabled");
    p.write(
        "kconfig.h",
        "#define IS_ENABLED(opt) 1\n#define CONFIG_FOO 1\n",
    );
    p.write("main.c", "#include <stdio.h>\n#if !IS_ENABLED(CONFIG_FOO)\n#error foo missing\n#endif\nint main(void) { printf(\"ok\\n\"); return 0; }\n");
    p.write("project.json", &manifest(Some("[\"kconfig.h\"]")));
    let outcome = build_with(&p).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "ok\n");
}

#[test]
fn forced_include_order_is_declaration_order() {
    let p = TempProject::new("order");
    p.write("a.h", "#define BASE 10\n");
    p.write("b.h", "#define TWICE (BASE * 2)\n");
    p.write(
        "main.c",
        "#include <stdio.h>\nint main(void) { printf(\"%d\\n\", TWICE); return 0; }\n",
    );
    p.write("project.json", &manifest(Some("[\"a.h\",\"b.h\"]")));
    let outcome = build_with(&p).expect("build must succeed");
    assert_eq!(vm_stdout(&outcome), "20\n");
}

#[test]
fn forced_include_missing_file_reports_error() {
    let p = TempProject::new("missing");
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write("project.json", &manifest(Some("[\"nope.h\"]")));
    let err = build_with(&p).expect_err("build must fail");
    assert!(
        err.contains("nope.h"),
        "error must name the missing forced include: {err}"
    );
}

#[test]
fn no_forced_include_keeps_old_behavior() {
    let p = TempProject::new("noinject");
    p.write("config.h", "#define CONFIG_HZ 250\n");
    p.write("main.c", "#if CONFIG_HZ != 250\n#error config leaked without forced_includes\n#endif\nint main(void) { return 0; }\n");
    p.write("project.json", &manifest(None));
    let err = build_with(&p).expect_err("macro must not leak without forced_includes");
    assert!(
        err.contains("CONFIG_HZ"),
        "expected the #if to fail on undefined CONFIG_HZ: {err}"
    );
}
