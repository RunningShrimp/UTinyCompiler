//! R2-06/R2-07 overload resolution ([over.match.best]).
//! Review: docs/reviews/2026-12-13-multiagent-readonly-review-r2.md R2-06, R2-07.
//! R2-06: an exact-match function template specialization must beat a
//! non-template overload that requires a conversion (probe ov3).
//! R2-07: receiver tie-break keys on the receiver constness, not the value
//! category (probes tb1/tb2).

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
            "utiny-r2-overload-{tag}-{}-{}",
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

fn write_cpp_project(dir: &Path) {
    let manifest =
        r#"{"language_profile": "cpp20/0.1", "target": "native", "files": ["main.cpp"]}"#;
    fs::write(dir.join("project.json"), manifest).expect("write manifest");
}

fn build_and_run_exit(dir: &Path) -> i32 {
    let manifest = dir.join("project.json").to_str().unwrap().to_owned();
    let exe = dir.join("out.bin");
    let build = Command::new(utiny_bin())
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
        build.status.success(),
        "BUILD FAILED: {}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run native binary");
    run.status.code().unwrap_or(-1)
}

// R2-06 [over.match.best]: an exact-match function template specialization
// must beat a non-template overload that requires a conversion.
#[test]
fn r2_06_exact_template_beats_converted_nontemplate() {
    let dir = TempProject::new("r2-06");
    let src = r##"template <typename T> T f(T a) { return 1; }
int f(long a) { return 2; }
int main() { return f(1); }"##;
    dir.write("main.cpp", src);
    write_cpp_project(dir.0.as_path());
    let code = build_and_run_exit(dir.0.as_path());
    assert_eq!(code, 1, "exact template should win (return 1)");
}

// R2-07 [over.match.best] receiver tie-break: a const object must pick the
// const member.
#[test]
fn r2_07_const_receiver_picks_const_member() {
    let dir = TempProject::new("r2-07a");
    let src = r##"struct S {
    int f() { return 10; }
    int f() const { return 22; }
};
int main() { const S s; return s.f(); }"##;
    dir.write("main.cpp", src);
    write_cpp_project(dir.0.as_path());
    let code = build_and_run_exit(dir.0.as_path());
    assert_eq!(code, 22, "const object should pick const member");
}

// R2-07 receiver tie-break: a prvalue must pick the non-const member.
#[test]
fn r2_07_prvalue_receiver_picks_nonconst_member() {
    let dir = TempProject::new("r2-07b");
    let src = r##"struct S {
    int f() { return 11; }
    int f() const { return 20; }
};
int main() { return S{}.f(); }"##;
    dir.write("main.cpp", src);
    write_cpp_project(dir.0.as_path());
    let code = build_and_run_exit(dir.0.as_path());
    assert_eq!(code, 11, "prvalue should pick non-const member");
}
