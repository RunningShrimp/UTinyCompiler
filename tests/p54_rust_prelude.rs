//! Recon for `rust2024/0.1` prelude pruning (successor to TEST-PY3-DCE).
//! The `__prelude__/std.rs` file is injected unconditionally
//! (`compile_rust_project_fn.rs` L43), so even `fn main() { let x = 1; }`
//! carries its full lowered function set in the IR.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p54-prelude-{tag}-{}-{}",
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

fn build_minimal(tag: &str, src: &str) -> utiny_compiler::driver::BuildOutcome {
    let p = TempProject::new(tag);
    p.write(
        "project.json",
        r#"{
  "language_profile": "rust2024/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.rs"]
}"#,
    );
    p.write("main.rs", src);
    let sess = Session::new();
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    sess.build(&input).expect("build minimal rust program")
}

/// Regression sentinel (TEST-RUST-PRELUDE): the 2026-12-07 lowering-matrix
/// note claimed `rust2024/0.1` embeds the 9-function prelude unconditionally.
/// The live compiler no longer does — a minimal program lowers to `main`
/// alone. This test pins that property so a prelude regression cannot slip
/// back in unnoticed.
#[test]
fn t01_minimal_program_carries_no_prelude_functions() {
    let built = build_minimal("count", "fn main() { let x = 1; }\n");
    let utiny_compiler::driver::CompiledProgram::V2(ir) = &built.program else {
        panic!("rust2024/0.1 must produce IR v2");
    };
    let fns = &ir.program().functions;
    assert!(
        fns.len() <= 2,
        "minimal rust2024 program should not embed prelude functions, got {}",
        fns.len()
    );
    assert!(
        fns.iter().all(|f| !f.name.contains("prelude")),
        "prelude-named function leaked into minimal program IR"
    );
}
