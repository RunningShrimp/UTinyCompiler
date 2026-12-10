//! Phase 3 P3.1d red tests: utiny build --target native --target-triple
//! <triple> selects and validates a utiny.abi.v1 native target
//! (SPEC-ABI-001 ABI-IDENT-06, SPEC-NATIVE-001 section 3 native toolchain
//! mode). The flag must be refused outside native mode and unknown triples must
//! fail with E-ABI-TARGET-UNSUPPORTED before any toolchain subprocess runs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const HOST_TRIPLE: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "aarch64-apple-darwin"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "x86_64-apple-darwin"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "aarch64-unknown-linux-gnu"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "x86_64-unknown-linux-gnu"
} else {
    ""
};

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
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p31d-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_go_hello(p: &TempProject) {
    p.write("go.mod", "module example.com/p31d\ngo 1.22\n");
    p.write(
        "main.go",
        "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"p31d\")\n}\n",
    );
}

fn write_c_unit(p: &TempProject) {
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}\n",
    );
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

// P3.1d-01: a supported triple is accepted and the native pipeline runs.
#[test]
fn test_p31d_01_supported_triple_emits_llvm_ir() {
    assert!(
        matches!(
            HOST_TRIPLE,
            "aarch64-apple-darwin"
                | "x86_64-apple-darwin"
                | "aarch64-unknown-linux-gnu"
                | "x86_64-unknown-linux-gnu"
        ),
        "host is outside the ABI target table"
    );
    let p = TempProject::new("ok");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--target-triple",
            HOST_TRIPLE,
            "--emit",
            "llvm-ir",
            "--out",
            "app.ll",
        ],
    );
    assert!(
        out.status.success(),
        "--target-triple with a supported triple must succeed: {}",
        stderr_of(&out)
    );
    let ll = fs::read_to_string(p.0.join("app.ll")).expect("read app.ll");
    assert!(ll.contains("target triple"), "must be LLVM IR text");
}

// P3.1d-02: an unknown triple is refused with E-ABI-TARGET-UNSUPPORTED.
#[test]
fn test_p31d_02_unknown_triple_is_rejected() {
    let p = TempProject::new("bad");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target",
            "native",
            "--target-triple",
            "riscv64-unknown-linux-gnu",
            "--emit",
            "llvm-ir",
            "--out",
            "app.ll",
        ],
    );
    assert!(!out.status.success(), "unknown triple must fail");
    assert_eq!(
        out.status.code(),
        Some(1),
        "a diagnostic, not a usage error"
    );
    let err = stderr_of(&out);
    assert!(
        err.contains("E-ABI-TARGET-UNSUPPORTED"),
        "stderr must name the ABI target code: {err}"
    );
    assert!(
        err.contains("riscv64-unknown-linux-gnu"),
        "stderr must name the rejected triple: {err}"
    );
    assert!(!p.0.join("app.ll").exists(), "no artifact on failure");
}

// P3.1d-03: --explain documents the code and both supported triples.
#[test]
fn test_p31d_03_explain_covers_target_code() {
    let p = TempProject::new("explain");
    let out = run_cli(&p.0, &["--explain", "E-ABI-TARGET-UNSUPPORTED"]);
    assert!(
        out.status.success(),
        "--explain must know the new code: {}",
        stderr_of(&out)
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        stderr_of(&out)
    );
    assert!(
        text.contains("aarch64-apple-darwin"),
        "the rule must list the supported triples: {text}"
    );
    assert!(
        text.contains("x86_64-unknown-linux-gnu"),
        "the rule must list the supported triples: {text}"
    );
}

// P3.1d-04: --target-triple without --target native is a usage error.
#[test]
fn test_p31d_04_requires_native_target() {
    let p = TempProject::new("usage");
    write_go_hello(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--root",
            ".",
            "--target-triple",
            HOST_TRIPLE,
            "--out",
            "app.utir",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "usage error, exit code 2");
    let err = stderr_of(&out);
    assert!(
        err.contains("--target-triple requires --target native"),
        "stderr must explain the requirement: {err}"
    );
}

// P3.1d-05: the explicit triple reaches clang. Building the other supported
// target produces that target object format, which only happens when -target
// is forwarded to the compiler.
#[test]
fn test_p31d_05_explicit_triple_reaches_clang() {
    let (other, magic) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        ("x86_64-unknown-linux-gnu", [0x7f, 0x45, 0x4c, 0x46])
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("aarch64-apple-darwin", [0xcf, 0xfa, 0xed, 0xfe])
    } else {
        return;
    };
    let p = TempProject::new("cross");
    write_c_unit(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            other,
            "--emit",
            "obj",
            "--out",
            "app.o",
        ],
    );
    assert!(
        out.status.success(),
        "cross --emit obj must succeed: {}",
        stderr_of(&out)
    );
    let bytes = fs::read(p.0.join("app.o")).expect("read app.o");
    assert!(bytes.len() >= 4, "object must not be empty");
    assert_eq!(
        &bytes[0..4],
        &magic,
        "object must carry the other target format"
    );
}
