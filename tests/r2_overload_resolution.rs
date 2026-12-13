//! R2-06/R2-07 overload resolution ([over.match.best]).
//! Review: docs/reviews/2026-12-13-multiagent-readonly-review-r2.md R2-06, R2-07.
//! R2-06: an exact-match function template specialization must beat a
//! non-template overload that requires a conversion (probe ov3).
//! R2-07: receiver tie-break keys on the receiver constness, not the value
//! category (probes tb1/tb2).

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

fn write_cpp_project(dir: &Path) {
    let manifest =
        r#"{"language_profile": "cpp20/0.1", "target": "utiny-vm64-v2", "files": ["main.cpp"]}"#;
    fs::write(dir.join("project.json"), manifest).expect("write manifest");
}

fn build_and_run(dir: &Path) -> String {
    let manifest = dir.join("project.json").to_str().unwrap().to_owned();
    let build = Command::new(utiny_bin())
        .args([
            "build",
            "--manifest",
            &manifest,
            "--out",
            dir.join("out.utir").to_str().unwrap(),
        ])
        .output()
        .expect("run utiny build");
    if !build.status.success() {
        return format!(
            "BUILD FAILED: {}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
    }
    let artifact = dir.join("out.utir").to_str().unwrap().to_owned();
    let run = Command::new(utiny_bin())
        .args(["run", "--artifact", &artifact])
        .output()
        .expect("run utiny run");
    format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    )
}

// R2-06 [over.match.best]: an exact-match function template specialization
// must beat a non-template overload that requires a conversion.
// Probe ov3: utiny currently prints 2 (picks f(long)); clang++ prints 1.
#[test]
fn r2_06_exact_template_beats_converted_nontemplate() {
    let dir = TempProject::new("r2-06");
    let src = r##"template <typename T> T f(T a) { return 1; }
int f(long a) { return 2; }
int main() { return f(1); }"##;
    dir.write("main.cpp", src);
    write_cpp_project(dir.0.as_path());
    let out = build_and_run(dir.0.as_path());
    assert!(
        out.contains("language_result: 1"),
        "exact template should win (return 1), got: {out}"
    );
}

// R2-07 [over.match.best] receiver tie-break: a const object must pick the
// const member (probe tb1: utiny currently prints 10, clang++ prints 22).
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
    let out = build_and_run(dir.0.as_path());
    assert!(
        out.contains("language_result: 22"),
        "const object should pick const member, got: {out}"
    );
}

// R2-07 receiver tie-break: a prvalue must pick the non-const member
// (probe tb2: utiny currently prints 20, clang++ prints 11).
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
    let out = build_and_run(dir.0.as_path());
    assert!(
        out.contains("language_result: 11"),
        "prvalue should pick non-const member, got: {out}"
    );
}
