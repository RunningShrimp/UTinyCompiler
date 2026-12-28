//! Friend function declarations must register the function so later
//! unqualified calls resolve ([namespace.memdef]p3 approximation).
//! Fixture-shape: `bigint` + in-class `friend auto add_compare(...)` + call
//! from a free function (mirrors fmt/format.h dragon4).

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
int add_compare(const bigint& a, const bigint& b, const bigint& c) {
  return (int)(a.f + b.f - 2 * c.f);
}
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
        "target": "native",
        "files": ["main.cpp"],
        "stdlib": true
    });
    p.write("project.json", &serde_json::to_string(&manifest).unwrap());
    let (code, text) = check_project(p.0.as_path());
    assert_eq!(code, 0, "check failed:\n{text}");
    let exe = p.0.join("friendfn.bin");
    let bld = Command::new(utiny_bin())
        .args([
            "build",
            "--manifest",
            p.0.join("project.json").to_str().unwrap(),
            "--out",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("run utiny build");
    assert!(
        bld.status.success(),
        "build failed:\n{}{}",
        String::from_utf8_lossy(&bld.stdout),
        String::from_utf8_lossy(&bld.stderr)
    );
    let run = Command::new(&exe).output().expect("run friendfn binary");
    assert_eq!(run.status.code(), Some(42));
}
