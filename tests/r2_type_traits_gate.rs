//! R2-03 type_traits approximation stopgap (r2 action 11, decision 27).
//! The bundled virtual <type_traits> carries deliberately wrong bodies for
//! std::conditional / std::make_unsigned(_t) / std::remove_reference /
//! std::is_unsigned; instantiating any of them must be rejected with
//! E-UNSUPPORTED-FEATURE instead of silently propagating a wrong value.
//! std::is_same is a real specialization and must stay usable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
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

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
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
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny bin");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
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
    let manifest = r#"{"language_profile": "cpp20/0.1", "target": "utiny-vm64-v2", "files": ["main.cpp"], "stdlib": true}"#;
    fs::write(dir.join("project.json"), manifest).expect("write manifest");
}

fn assert_rejected(tag: &str, body: &str) {
    let dir = TempProject::new(tag);
    write_trait_project(&dir.0, body);
    let (exit, text) = check_project(&dir.0);
    assert_ne!(
        exit, 0,
        "[{tag}] approximation must not compile cleanly; got exit 0 with:\n{text}"
    );
    assert!(
        text.contains("E-UNSUPPORTED-FEATURE"),
        "[{tag}] expected E-UNSUPPORTED-FEATURE, got:\n{text}"
    );
}

#[test]
fn r2_03_conditional_instantiation_rejected() {
    assert_rejected(
        "cond",
        "std::conditional<true, int, double>::type x = 1;\n    return x;",
    );
}

#[test]
fn r2_03_make_unsigned_instantiation_rejected() {
    assert_rejected(
        "mkun",
        "std::make_unsigned<int>::type u = 1;\n    return (int)u;",
    );
}

#[test]
fn r2_03_remove_reference_instantiation_rejected() {
    assert_rejected(
        "rmref",
        "std::remove_reference<int&>::type r = 1;\n    return r;",
    );
}

#[test]
fn r2_03_is_unsigned_instantiation_rejected() {
    assert_rejected(
        "isun",
        "int v = std::is_unsigned<int>::value;\n    return v;",
    );
}

#[test]
fn r2_03_is_same_real_specialization_still_works() {
    let dir = TempProject::new("issame");
    write_trait_project(
        &dir.0,
        "int ok = std::is_same<int, int>::value;\n    return ok;",
    );
    let (exit, text) = check_project(&dir.0);
    assert_eq!(
        exit, 0,
        "[issame] real specialization must stay usable; got:\n{text}"
    );
}
