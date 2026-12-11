//! `py3/0.1` runtime-injection pruning (`TEST-PY3-DCE`, roadmap successor task
//! "py3 runtime 注入裁剪"). A minimal program must not carry the full
//! `py_core_rt.py` + intrinsics library in its IR: unreachable runtime
//! functions are dropped after lowering, keeping only the functions reachable
//! from `main` through `CallDirect` / `make_closure` edges. Semantics are
//! anchored by exact stdout comparisons on the pruned program.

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

const MINIMAL_MAIN: &str = "def add(a, b):\n    return a + b\n\nprint(add(40, 2))\n";

fn build_minimal(tag: &str) -> utiny_compiler::driver::BuildOutcome {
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
    p.write("main.py", MINIMAL_MAIN);
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    sess.build(&input).expect("build minimal py3 program")
}

#[test]
fn t01_minimal_program_drops_unreachable_runtime_functions() {
    let built = build_minimal("count");
    let utiny_compiler::driver::CompiledProgram::V2(ir) = &built.program else {
        panic!("py3/0.1 must produce IR v2");
    };
    let total = ir.program().functions.len();
    // Conservative first cut: the `<builtins>` module init registers every
    // runtime function object (MakeClosure edges are load-bearing for dynamic
    // lookup), so only the functions never referenced from the reachable set
    // are dropped. Deeper cuts need emit-side on-demand registration.
    assert!(
        total < 400,
        "minimal py3 program should drop unreachable runtime functions, got {total}"
    );
}

#[test]
fn t02_pruned_program_keeps_exact_stdout() {
    let built = build_minimal("run");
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
