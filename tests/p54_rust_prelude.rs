//! Verifies `utiny-bridge-rust` injects zero fake `__prelude__` functions.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;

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

#[test]
fn t01_minimal_program_carries_no_prelude_functions() {
    let p = TempProject::new("count");
    p.write(
        "project.json",
        r#"{
  "language_profile": "rust2024/0.1",
  "target": "native",
  "files": ["main.rs"]
}"#,
    );
    p.write("main.rs", "fn main() { let _x = 1; }\n");
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    let ll = p.path("main.ll");
    let req = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &ll, &req)
        .expect("llvm-ir emit via rustc bridge must succeed");
    let ir_text = fs::read_to_string(&ll).expect("read emitted llvm ir");
    assert!(
        !ir_text.contains("__prelude__") && !ir_text.contains("utiny_prelude"),
        "fake prelude leaked into emitted LLVM IR"
    );
    let bridge_manifest = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/crates/utiny-bridge-rust/Cargo.toml"
    ))
    .expect("read bridge manifest");
    assert!(
        !bridge_manifest.contains("utiny-stdlib"),
        "utiny-bridge-rust must not depend on utiny-stdlib"
    );
}
