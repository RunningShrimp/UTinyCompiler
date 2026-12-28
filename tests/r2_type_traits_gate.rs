//! R2-03 type_traits approximation stopgap (r2 action 11, decision 27).
//! The bundled virtual <type_traits> carries deliberately wrong bodies for
//! std::conditional / std::make_unsigned(_t) / std::remove_reference /
//! std::is_unsigned; instantiating any of them must be rejected with
//! E-UNSUPPORTED-FEATURE instead of silently propagating a wrong value.
//! std::is_same is a real specialization and must stay usable.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-r2-ttrait-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_project(dir: &Path) -> (i32, String) {
    let manifest = dir.join("project.json").to_str().unwrap().to_owned();
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            &manifest,
            "--error-format",
            "short",
            "--max-errors",
            "1024",
        ])
        .output()
        .expect("run utiny check");
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn write_trait_project(dir: &Path, body: &str) {
    let src = format!("#include <type_traits>\n\nint main() {{\n{}\n}}\n", body);
    fs::write(dir.join("main.cpp"), src).expect("write main.cpp");
    let manifest = r#"{"language_profile": "cpp20/0.1", "target": "native", "files": ["main.cpp"], "stdlib": true}"#;
    fs::write(dir.join("project.json"), manifest).expect("write manifest");
}

fn build_and_run_trait_project(tag: &str, body: &str) -> i32 {
    let dir = TempProject::new(tag);
    write_trait_project(&dir.0, body);
    let (exit, text) = check_project(&dir.0);
    assert_eq!(exit, 0, "[{tag}] check failed:\n{text}");
    let manifest = dir.0.join("project.json").to_str().unwrap().to_owned();
    let exe = dir.0.join("trait.bin");
    let bld = Command::new(utiny_bin())
        .args([
            "build",
            "--manifest",
            &manifest,
            "--out",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("run utiny build");
    assert!(
        bld.status.success(),
        "[{tag}] build failed:\n{}{}",
        String::from_utf8_lossy(&bld.stdout),
        String::from_utf8_lossy(&bld.stderr)
    );
    Command::new(&exe)
        .output()
        .expect("run trait binary")
        .status
        .code()
        .unwrap_or(-1)
}

#[test]
fn r2_03_conditional_real_libstdcxx() {
    let rc = build_and_run_trait_project(
        "cond",
        "static_assert(std::is_same_v<std::conditional_t<true, int, double>, int>);\n    static_assert(std::is_same_v<std::conditional_t<false, int, double>, double>);\n    std::conditional_t<true, int, double> x = 42;\n    return x;",
    );
    assert_eq!(rc, 42);
}

#[test]
fn r2_03_make_unsigned_real_libstdcxx() {
    let rc = build_and_run_trait_project(
        "mkun",
        "static_assert(std::is_unsigned_v<std::make_unsigned_t<int>>);\n    std::make_unsigned_t<int> u = 42u;\n    return static_cast<int>(u);",
    );
    assert_eq!(rc, 42);
}

#[test]
fn r2_03_remove_reference_real_libstdcxx() {
    let rc = build_and_run_trait_project(
        "rmref",
        "static_assert(std::is_same_v<std::remove_reference_t<int&>, int>);\n    std::remove_reference_t<int&> r = 42;\n    return r;",
    );
    assert_eq!(rc, 42);
}

#[test]
fn r2_03_is_unsigned_real_libstdcxx() {
    let rc = build_and_run_trait_project(
        "isun",
        "static_assert(!std::is_unsigned_v<int>);\n    static_assert(std::is_unsigned_v<unsigned int>);\n    return std::is_unsigned_v<unsigned int> ? 42 : 0;",
    );
    assert_eq!(rc, 42);
}

#[test]
fn r2_03_is_same_real_specialization_still_works() {
    let rc = build_and_run_trait_project(
        "issame",
        "static_assert(std::is_same_v<int, int>);\n    static_assert(!std::is_same_v<int, long>);\n    return std::is_same<int, int>::value ? 1 : 0;",
    );
    assert_eq!(rc, 1);
}
