//! P3.1f red tests: the utiny abi header CLI command
//! (SPEC-ABI-001 section 10 TEST-ABI-LAYOUT-08, section 13 P3.1 leftover).
//!
//! TDD: these tests must fail before the command exists and pass after.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-abi-header-{tag}-{}-{}",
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

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).expect("read generated file")
    }

    fn read_bytes(&self, rel: &str) -> Vec<u8> {
        fs::read(self.0.join(rel)).expect("read generated file")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_c_module(p: &TempProject, profile: &str) {
    p.write(
        "main.c",
        "int add(int a, int b) { return a + b; }\nint main(void) { return add(1, 2); }\n",
    );
    // Only v3 profiles accept workspace fields; c11/0.2 is a files-only manifest.
    let stdlib_field = if profile == "c11/0.2" {
        ""
    } else {
        ",\"stdlib\":true"
    };
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]{stdlib_field}}}"
        ),
    );
}

#[test]
fn test_abi_header_cli_01_emits_header_for_a_c_module() {
    let p = TempProject::new("01");
    write_c_module(&p, "c11/0.3");
    let out = run_cli(
        &p.0,
        &["abi", "header", "--root", ".", "--out", "build/utiny_abi.h"],
    );
    assert!(
        out.status.success(),
        "abi header must succeed: status {:?} stderr {}",
        out.status,
        stderr_of(&out)
    );
    let header = p.read("build/utiny_abi.h");
    for needle in [
        "#ifndef UTINY_ABI_H",
        "typedef struct utiny_string { const char *ptr; uint64_t len; } utiny_string;",
        "int32_t add(int32_t arg0, int32_t arg1);",
        "int32_t main(void);",
        "#endif /* UTINY_ABI_H */",
    ] {
        assert!(header.contains(needle), "missing {needle:?} in:\n{header}");
    }
    assert!(
        !header.contains("utiny_rt_"),
        "the header must list project modules only, not the stdlib archive:\n{header}"
    );
    assert!(header.ends_with("#endif /* UTINY_ABI_H */\n"), "{header}");
}

#[test]
fn test_abi_header_cli_02_output_is_byte_deterministic() {
    let p = TempProject::new("02");
    write_c_module(&p, "c11/0.3");
    for out in ["a/utiny_abi.h", "b/utiny_abi.h"] {
        let run = run_cli(
            &p.0,
            &["abi", "header", "--manifest", "project.json", "--out", out],
        );
        assert!(
            run.status.success(),
            "abi header run for {out} must succeed: {}",
            stderr_of(&run)
        );
    }
    let first = p.read_bytes("a/utiny_abi.h");
    let second = p.read_bytes("b/utiny_abi.h");
    assert_eq!(
        first, second,
        "ABI-LAYOUT-08: the same IR must render byte-identical headers"
    );
    assert!(
        String::from_utf8_lossy(&first).contains("int32_t add("),
        "the fixture export must appear in the header"
    );
}

#[test]
fn test_abi_header_cli_03_whole_project_profile_is_rejected() {
    let p = TempProject::new("03");
    write_c_module(&p, "c11/0.2");
    let out = run_cli(
        &p.0,
        &[
            "abi",
            "header",
            "--manifest",
            "project.json",
            "--out",
            "utiny_abi.h",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "stderr {}", stderr_of(&out));
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("E-ABI-HEADER-UNSUPPORTED"),
        "expected the header diagnostic, got: {stderr}"
    );
    assert!(
        !p.0.join("utiny_abi.h").exists(),
        "no header may be written when the profile carries no per-module export list"
    );
}

// Superseded by T19 (OPT-06): a missing `--out` is no longer an error — the
// header now prints to stdout by default. The old error-path assertion
// (exit 2 + stderr "--out") was replaced by the stdout contract below.
#[test]
fn test_abi_header_cli_04_defaults_to_stdout_without_out() {
    let p = TempProject::new("04");
    write_c_module(&p, "c11/0.3");
    let out = run_cli(&p.0, &["abi", "header", "--manifest", "project.json"]);
    assert_eq!(out.status.code(), Some(0), "stderr {}", stderr_of(&out));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        !stdout.trim().is_empty(),
        "abi header without --out must print the header to stdout"
    );
    let _ = run_cli(
        &p.0,
        &[
            "abi",
            "header",
            "--manifest",
            "project.json",
            "--out",
            "hdr.h",
        ],
    );
    assert_eq!(
        stdout,
        p.read("hdr.h"),
        "stdout form and --out file form must carry the same header bytes"
    );
}

#[test]
fn test_abi_header_cli_05_rejects_unknown_subcommand() {
    let p = TempProject::new("05");
    write_c_module(&p, "c11/0.3");
    let out = run_cli(&p.0, &["abi", "frobnicate", "--manifest", "project.json"]);
    assert_eq!(out.status.code(), Some(2), "stderr {}", stderr_of(&out));
    assert!(
        stderr_of(&out).contains("expected abi header or dump"),
        "unknown abi subcommands must be a usage error: {}",
        stderr_of(&out)
    );
}
