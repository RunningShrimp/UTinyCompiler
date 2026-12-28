//! R2 stopgap status after the R2-01 rework (2026-12-13): mutable file-scope
//! globals are REAL storage in the C11 lane (shared GlobalCell cells, entry
//! prologue initialization) and must be accepted by `utiny check`; runtime
//! semantics are covered by tests/c_mutable_globals_semantics.rs. The C++20
//! lane and mutable `static` locals (R2-02) keep the original
//! `E-UNSUPPORTED-FEATURE` stopgaps until their own rework. Read-only
//! `const` globals and `static const` lookup tables stay accepted.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("utiny-r2-gate-{tag}-{}", std::process::id()));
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

fn check_project(dir: &Path) -> (i32, String) {
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            dir.join("project.json").to_str().unwrap(),
            "--error-format",
            "short",
            "--max-errors",
            "1024",
        ])
        .output()
        .expect("run utiny check");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

fn cpp_project(tag: &str, source: &str) -> TempProject {
    let dir = TempProject::new(tag);
    dir.write("main.cpp", source);
    dir.write(
        "project.json",
        r#"{ "language_profile": "cpp20/0.1", "target": "native", "files": ["main.cpp"] }"#,
    );
    dir
}

fn c_project(tag: &str, source: &str) -> TempProject {
    let dir = TempProject::new(tag);
    dir.write("main.c", source);
    dir.write(
        "project.json",
        r#"{ "language_profile": "c11/0.3", "target": "native", "files": ["main.c"] }"#,
    );
    dir
}

fn build_and_run_cpp(dir: &Path) -> i32 {
    let exe = dir.join("app.bin");
    let out = Command::new(utiny_bin())
        .args([
            "build",
            "--manifest",
            dir.join("project.json").to_str().unwrap(),
            "--out",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("run utiny build");
    assert!(
        out.status.success(),
        "cpp native build failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Command::new(&exe)
        .output()
        .expect("run cpp native binary")
        .status
        .code()
        .unwrap_or(-1)
}

#[test]
fn cpp_mutable_global_is_accepted_and_runs() {
    let dir = cpp_project(
        "cpp-mut-g",
        "int g = 0;\nvoid setg() { g = 42; }\nint main() { setg(); return g; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(code, 0, "mutable global must pass check: {text}");
    assert_eq!(build_and_run_cpp(&dir.0), 42);
}

#[test]
fn cpp_mutable_static_local_is_accepted_and_persists() {
    let dir = cpp_project(
        "cpp-mut-sl",
        "int bump() { static int c = 0; c++; return c; }\nint main() { bump(); bump(); return bump(); }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(code, 0, "mutable static local must pass check: {text}");
    assert_eq!(build_and_run_cpp(&dir.0), 3);
}

#[test]
fn cpp_const_scalar_global_still_accepted() {
    let dir = cpp_project(
        "cpp-const-g",
        "const int G = 7;\nint main() { return G; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(code, 0, "const scalar global must stay accepted: {text}");
}

#[test]
fn c_mutable_global_is_accepted() {
    let dir = c_project(
        "c-mut-g",
        "int g = 0;\nvoid setg(void) { g = 42; }\nint main(void) { setg(); return g; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "mutable file-scope globals are real storage after the R2-01 rework: {text}"
    );
    assert!(
        !text.contains("mutable.global"),
        "mutable.global stopgap must not fire anymore: {text}"
    );
}

#[test]
fn c_mutable_static_local_is_accepted_and_persists() {
    let dir = c_project(
        "c-mut-sl",
        "int bump(void) { static int c = 0; c++; return c; }\nint main(void) { bump(); bump(); return bump(); }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "c_v2 supports mutable static locals; expected check success, got: {text}"
    );
    let input = utiny_compiler::ProjectInput::from_manifest_file(dir.0.join("project.json"))
        .expect("load project.json");
    let built = utiny_compiler::Session::new()
        .build(&input)
        .expect("build mutable static local");
    let exec = native_oracle::run_compiled_program_native(&built.program, None, &[], true)
        .expect("run native");
    assert_eq!(
        exec.values,
        vec![native_oracle::ScalarVal::Int {
            width: utiny_ir::v2::types::IntWidth::I32,
            signed: true,
            bits: 3,
        }],
        "static local must persist across calls and return 3"
    );
}

#[test]
fn c_const_static_table_still_accepted() {
    let dir = c_project(
        "c-const-tbl",
        "static const int table[3] = {1, 2, 3};\nint main(void) { return table[1]; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(code, 0, "const static table must stay accepted: {text}");
}

#[test]
fn cpp_extern_declaration_accepted() {
    let dir = cpp_project(
        "cpp-extern-ok",
        "extern int declared_not_defined;\nint main() { return 0; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "extern declaration without initializer is interface, not storage: {text}"
    );
}

#[test]
fn c_extern_declaration_accepted() {
    let dir = c_project(
        "c-extern-ok",
        "extern int declared_not_defined;\nint main(void) { return 0; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "extern declaration without initializer is interface, not storage: {text}"
    );
}

#[test]
fn c_function_tentative_declaration_accepted() {
    // A bare-name file-scope declarator whose type is a function typedef
    // (`typedef int F(void); static F f;`) is a tentative declaration of a
    // function (C11 6.9.2), not data storage - the R2-01 mutable-global gate
    // must not reject it (expat-style `static Processor prologProcessor;`).
    let dir = c_project(
        "c-fn-tentative",
        "typedef int F(void);\nstatic F step_fwd;\nstatic int step_fwd(void) { return 7; }\nint main(void) { return 0; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "function tentative declaration is code, not mutable storage: {text}"
    );
}
