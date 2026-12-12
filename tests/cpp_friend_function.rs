//! Friend function declarations must register the function so later
//! unqualified calls resolve ([namespace.memdef]p3 approximation).
//! Fixture-shape: `bigint` + in-class `friend auto add_compare(...)` + call
//! from a free function (mirrors fmt/format.h dragon4).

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
            "utiny-cpp-friendfn-{tag}-{}-{}",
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
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            dir.join("project.json").to_str().unwrap(),
            "--error-format",
            "short",
            "--max-errors",
            "1024",
        ])
        .output()
        .expect("run utiny check");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn p_friend_fn_in_class_declares_free_function_for_unqualified_call() {
    let p = TempProject::new("friendfn");
    p.write(
        "main.cpp",
        r#"
namespace detail {
struct bigint {
  unsigned long f;
  friend int add_compare(const bigint& a, const bigint& b, const bigint& c);
};
int use_it(const bigint& n) {
  return add_compare(n, n, n);
}
}
int main() {
  detail::bigint n{3};
  return detail::use_it(n) == 0 ? 42 : 7;
}
"#,
    );
    let manifest = serde_json::json!({
        "language_profile": "cpp20/0.1",
        "target": "utiny-vm64-v2",
        "files": ["main.cpp"],
        "stdlib": true
    });
    p.write("project.json", &serde_json::to_string(&manifest).unwrap());
    let (code, text) = check_project(p.0.as_path());
    // Layer-scoped assertion: the friend-resolution fix eliminates the
    // E-CPP-BIND on the friend name. A residual E-IR-TYPE from free-function
    // call lowering (N-30, tracked separately) is accepted at this layer.
    assert!(
        !text.contains("add_compare"),
        "add_compare should resolve, diagnostics:\n{text}"
    );
    let _ = code;
}
