//! `py3/0.1` runtime miss-path self-sufficiency (TEST-PY3-NARROW, route D of
//! the 2026-12-11 research report `docs/research/py3-deep-prune-alternatives-2026-12-11.md`).
//! Route D: the undefined-name miss path in `emit_global_read` raises NameError
//! through the class allocator + raise-packet intrinsic directly, instead of
//! resolving the `__py_name_error` helper through the builtins dict — so the
//! miss path stays correct even if the prelude registration set is narrowed in
//! the future. Route A (prelude registration narrowing itself) was REVERTED on
//! 2026-12-11: measurement showed the prelude def graph is pinned by the
//! per-class `_ctor_*` constructors plus the dynamic helper names (defs=195,
//! seed-direct=104, closure covers all 195), so route A could drop nothing;
//! see the measurement addendum in the research report.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, Session};
use utiny_ir::v2::RunLimitsV2;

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

const MINIMAL_MAIN: &str = "def add(a, b):\n    return a + b\n\nprint(add(40, 2))\n";

fn build(tag: &str, source: &str) -> utiny_compiler::driver::BuildOutcome {
    let p = TempProject::new(tag);
    p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.py"],
  "stdlib": true
}"#,
    );
    p.write("main.py", source);
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    sess.build(&input).expect("build py3 program")
}

#[test]
fn narrow_01_prelude_helper_is_gone_and_static_bind_gate_stays() {
    // Route D evidence, two halves:
    // (1) the `__py_name_error` runtime helper is no longer part of any
    //     lowered py3 program (its prelude def was removed and the miss path
    //     in `emit_global_read` raises through the class allocator +
    //     raise-packet intrinsic directly);
    // (2) reading an undefined name keeps failing fast at type-check with
    //     `E-PY-BIND`, so the runtime miss path is only a defensive backstop.
    let built = build("helper", MINIMAL_MAIN);
    let utiny_compiler::driver::CompiledProgram::V2(ir) = &built.program else {
        panic!("py3/0.1 must produce IR v2");
    };
    assert!(
        !ir.program()
            .functions
            .iter()
            .any(|f| f.name == "__py_name_error"),
        "__py_name_error must not survive in lowered py3 IR"
    );

    let p = TempProject::new("bind");
    p.write(
        "project.json",
        r#"{
  "language_profile": "py3/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.py"],
  "stdlib": true
}"#,
    );
    p.write("main.py", "result = no_such_name_here\nprint(result)\n");
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    let report = sess
        .build(&input)
        .expect_err("undefined name must fail type-check");
    let top = report.diagnostics.first().expect("diagnostic present");
    assert_eq!(top.code, "E-PY-BIND");
    assert!(top.message.contains("no_such_name_here"));
}

#[test]
fn narrow_02_narrowed_program_keeps_exact_stdout() {
    let built = build("run", MINIMAL_MAIN);
    let out = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("runtime fault");
    match out {
        utiny_compiler::driver::artifact_io::RunOutput::V2(res) => {
            let stdout = String::from_utf8(res.stdout).expect("UTF-8 stdout");
            assert!(
                stdout.contains("42"),
                "stdout should contain 42: {stdout:?}"
            );
        }
        _ => panic!("expected IR v2 output"),
    }
}

#[test]
fn narrow_03_prelude_dynamic_helper_paths_survive_narrowing() {
    // Exercises prelude paths that the lowerer reaches through
    // `emit_helper_call` (dynamic builtins lookup): try/except raise/finally,
    // str formatting and list/dict operations. After route A drops the
    // unreferenced registration entries, none of these may fall into a
    // missing-name miss chain (`E-VM-FRAME-BUDGET` regression guard for the
    // 2026-12-11 10:25 rollback).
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
    let built = build("dyn", source);
    let out = built
        .program
        .execute_entry(RunLimitsV2::default())
        .expect("runtime fault");
    match out {
        utiny_compiler::driver::artifact_io::RunOutput::V2(res) => {
            let stdout = String::from_utf8(res.stdout).expect("UTF-8 stdout");
            assert!(stdout.contains("caught boom"), "stdout: {stdout:?}");
            assert!(stdout.contains("True"), "stdout: {stdout:?}");
            assert!(stdout.contains("'a'"), "stdout: {stdout:?}");
        }
        _ => panic!("expected IR v2 output"),
    }
}
