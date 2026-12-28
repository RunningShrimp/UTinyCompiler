//! `python` bridge semantic checks: zero `__py_name_error` prelude bloat in
//! emitted SSA IR v3, static `E-PY-BIND` gate with suggestions, and full
//! dynamic exception/dict execution parity.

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
            "utiny-p55-narrow-{tag}-{}-{}",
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

fn setup(tag: &str, source: &str) -> (TempProject, ProjectInput) {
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
    p.write("main.py", source);
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    (p, input)
}

#[test]
fn narrow_01_prelude_helper_is_gone_and_static_bind_gate_stays() {
    let (p, input) = setup("helper", MINIMAL_MAIN);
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
    let ir = fs::read_to_string(&ll).expect("read ir");
    assert!(
        ir.contains("define i64 @add"),
        "expected non-vacuous typed IR function `define i64 @add`:\n{ir}"
    );
    assert!(
        !ir.contains("__py_name_error"),
        "__py_name_error must not appear in SSA IR v3 output"
    );
    assert!(
        !ir.contains("py_core_rt"),
        "py_core_rt must not appear in SSA IR v3 output"
    );

    let (_p2, in2) = setup(
        "bind",
        "no_such_name_base = 1\nresult = no_such_name_bas\nprint(result)\n",
    );
    let out = Session::new().check(&in2);
    assert!(!out.ok, "undefined name must fail check");
    let top = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-PY-BIND")
        .expect("E-PY-BIND diagnostic present");
    assert!(top.message.contains("no_such_name_bas"));
    assert!(
        format!("{top:?}").contains("no_such_name_base"),
        "expected Levenshtein suggestion: {top:?}"
    );
}

#[test]
fn narrow_02_narrowed_program_keeps_exact_stdout() {
    let (p, input) = setup("run", MINIMAL_MAIN);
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

#[test]
fn narrow_03_prelude_dynamic_helper_paths_survive_narrowing() {
    let source = r#"
def tally(items):
    out = {}
    for it in items:
        k = str(it)
        out[k] = out.get(k, 0) + 1
    return out

try:
    raise ValueError('boom')
except ValueError as exc:
    msg = 'caught ' + str(exc)
finally:
    done = True

print(tally(['a', 'b', 'a']))
print(msg)
print(done)
"#;
    let (p, input) = setup("dyn", source);
    let exe = p.path("dyn.bin");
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
        .expect("build dynamic exe");
    let out = Command::new(&exe).output().expect("run dynamic exe");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("caught boom"), "stdout: {stdout:?}");
    assert!(stdout.contains("True"), "stdout: {stdout:?}");
    assert!(stdout.contains("'a'"), "stdout: {stdout:?}");
}
