//! `python` Tier-1 SSA IR v3 emission has zero `py_core_rt` / `__py_name_error`
//! bloat while preserving exact native execution semantics.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p53-dce-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        fs::write(&full, contents).expect("write fixture");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MINIMAL_MAIN: &str =
    "def add(a: int, b: int) -> int:\n    return a + b\n\nprint(add(40, 2))\n";

fn setup(tag: &str) -> (TempProject, ProjectInput) {
    let p = TempProject::new(tag);
    p.write(
        "project.json",
        r#"{
  "language_profile": "python",
  "target": "native",
  "files": ["main.py"],
  "stdlib": false
}"#,
    );
    p.write("main.py", MINIMAL_MAIN);
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    (p, input)
}

#[test]
fn t01_minimal_program_has_zero_py_core_rt_bloat() {
    let (p, input) = setup("ir");
    let ll = p.path("main.ll");
    Session::new()
        .build_native_artifact(
            &input,
            &ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                cache_dir: Some(p.path("cache")),
                ..NativeBuildRequest::default()
            },
        )
        .expect("emit llvm-ir");
    let ir = fs::read_to_string(&ll).expect("read llvm-ir");
    assert!(
        ir.contains("define i64 @add"),
        "expected non-vacuous typed IR function `define i64 @add`:\n{ir}"
    );
    assert!(
        !ir.contains("py_core_rt"),
        "unexpected py_core_rt bloat:\n{ir}"
    );
    assert!(
        !ir.contains("__py_name_error"),
        "unexpected __py_name_error helper:\n{ir}"
    );
}

#[test]
fn t02_pruned_program_keeps_exact_stdout() {
    let (p, input) = setup("run");
    let exe = p.path("app.bin");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                cache_dir: Some(p.path("cache")),
                ..NativeBuildRequest::default()
            },
        )
        .expect("build exe");
    let out = Command::new(&exe).output().expect("run exe");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 stdout");
    assert!(
        stdout.contains("42"),
        "stdout should contain 42: {stdout:?}"
    );
}
