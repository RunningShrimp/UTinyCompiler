//! R2-04 (review r2 decision 25): `{}` and `{:?}` must print Rust-faithful floats,
//! not "<value>". Reference: rustc prints "1.5" for f64 1.5, "-0.75" for f32 -0.75.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::workspace_model::{Manifest, TARGET_NATIVE};
use utiny_compiler::{ProjectInput, Session};
use utiny_frontends::profiles::RUST2024_PROFILE;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-r2-04-rust-fmt-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write file");
    }

    fn single_file(tag: &str, src: &str) -> (Self, ProjectInput) {
        let p = Self::new(tag);
        p.write("src/main.rs", src);
        let manifest = Manifest {
            language_profile: RUST2024_PROFILE.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: vec!["src/main.rs".to_owned()],
        };
        let input = ProjectInput::from_manifest(p.0.clone(), manifest);
        (p, input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_stdout(tag: &str, src: &str) -> String {
    let (p, input) = TempProject::single_file(tag, src);
    let exe = p.0.join("app.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend_llvm::spi::EmitKind::Executable,
        cache_dir: Some(p.0.join(".cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| panic!("build failed for {tag}: {:#?}", e.diagnostics));
    let out = std::process::Command::new(&exe)
        .output()
        .unwrap_or_else(|e| panic!("run failed for {tag}: {e}"));
    assert!(out.status.success(), "binary exited with {:?}", out.status);
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

// R2-04: Display `{}` of f64/f32 prints the value, not "<value>".
#[test]
fn r2_04_display_floats_print_values() {
    let src = r#"fn main() {
    let a: f64 = 1.5;
    let b: f32 = -0.75;
    println!("{} {}", a, b);
}
"#;
    let out = build_stdout("display-floats", src);
    assert_eq!(out, "1.5 -0.75\n", "R2-04 Display: got {out:?}");
}

// R2-04: Debug `{:?}` of a float and of a Vec of floats prints values.
#[test]
fn r2_04_debug_floats_print_values() {
    let src = r#"fn main() {
    let x: f64 = 2.25;
    let v = vec![1.5, -0.75];
    println!("{:?}", x);
    println!("{:?}", v);
}
"#;
    let out = build_stdout("debug-floats", src);
    assert_eq!(out, "2.25\n[1.5, -0.75]\n", "R2-04 Debug: got {out:?}");
}
