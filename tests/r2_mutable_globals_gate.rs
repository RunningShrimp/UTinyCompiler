//! R2 stopgap status after the R2-01 rework (2026-12-13): mutable file-scope
//! globals are REAL storage in the C11 lane (shared GlobalCell cells, entry
//! prologue initialization) and must be accepted by `utiny check`; runtime
//! semantics are covered by tests/c_mutable_globals_semantics.rs. The C++20
//! lane and mutable `static` locals (R2-02) keep the original
//! `E-UNSUPPORTED-FEATURE` stopgaps until their own rework. Read-only
//! `const` globals and `static const` lookup tables stay accepted.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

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

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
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
        r#"{ "language_profile": "cpp20/0.1", "target": "utiny-vm64-v2", "files": ["main.cpp"] }"#,
    );
    dir
}

fn c_project(tag: &str, source: &str) -> TempProject {
    let dir = TempProject::new(tag);
    dir.write("main.c", source);
    dir.write(
        "project.json",
        r#"{ "language_profile": "c11/0.3", "target": "utiny-vm64-v2", "files": ["main.c"] }"#,
    );
    dir
}

#[test]
fn cpp_mutable_global_is_rejected() {
    let dir = cpp_project(
        "cpp-mut-g",
        "int g = 0;\nvoid setg() { g = 42; }\nint main() { setg(); return g; }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_ne!(code, 0, "mutable global must fail check: {text}");
    assert!(
        text.contains("E-UNSUPPORTED-FEATURE"),
        "expected E-UNSUPPORTED-FEATURE, got: {text}"
    );
}

#[test]
fn cpp_mutable_static_local_is_rejected() {
    let dir = cpp_project(
        "cpp-mut-sl",
        "int bump() { static int c = 0; c++; return c; }\nint main() { bump(); bump(); return bump(); }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_ne!(code, 0, "mutable static local must fail check: {text}");
    assert!(
        text.contains("E-UNSUPPORTED-FEATURE"),
        "expected E-UNSUPPORTED-FEATURE, got: {text}"
    );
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
fn c_mutable_static_local_is_rejected() {
    // R2 baseline moved by W4-B2 B1 (commit 70fc322): a mutable static local
    // with a constant initializer is C11 6.2.4p4 storage and must pass check
    // (host clang accepts the same fragment). The rejection path stays for
    // non-constant initializers (E-C11-STATIC-INIT), locked by
    // tests/c_static_local_init.rs.
    let dir = c_project(
        "c-mut-sl",
        "int bump(void) { static int c = 0; c++; return c; }\nint main(void) { bump(); bump(); return bump(); }\n",
    );
    let (code, text) = check_project(&dir.0);
    assert_eq!(
        code, 0,
        "mutable static local with a constant initializer is C11 6.2.4p4 and must pass check: {text}"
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
