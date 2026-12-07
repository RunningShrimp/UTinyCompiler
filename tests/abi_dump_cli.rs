//! P3.1h: the utiny abi dump CLI command (SPEC-ABI-001 ABI-SYM-09).
//!
//! TDD: these tests must fail before the command exists and pass after.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::serde_json::Value;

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

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-abi-dump-{tag}-{}-{}",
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
fn test_abi_dump_cli_01_prints_manifest_to_stdout() {
    let p = TempProject::new("01");
    write_c_module(&p, "c11/0.3");
    let out = run_cli(&p.0, &["abi", "dump", "--root", "."]);
    assert!(out.status.success(), "abi dump failed: {}", stderr_of(&out));
    let value: Value =
        utiny_core::serde_json::from_str(&stdout_of(&out)).expect("stdout must be valid JSON");
    assert_eq!(value["abi"], "utiny.abi.v1");
    let symbols = value["symbols"].as_array().expect("symbols array");
    let names: Vec<&str> = symbols
        .iter()
        .map(|symbol| symbol["symbol"].as_str().expect("symbol"))
        .collect();
    assert_eq!(names, ["add", "main"]);
    assert_eq!(
        symbols[0]["params"],
        Value::Array(vec![Value::from("i32"), Value::from("i32")])
    );
    assert_eq!(
        symbols[0]["results"],
        Value::Array(vec![Value::from("i32")])
    );
}

#[test]
fn test_abi_dump_cli_02_out_file_is_deterministic_and_matches_stdout() {
    let p = TempProject::new("02");
    write_c_module(&p, "c11/0.3");
    let stdout = run_cli(&p.0, &["abi", "dump", "--root", "."]);
    assert!(stdout.status.success(), "{}", stderr_of(&stdout));
    let first = run_cli(&p.0, &["abi", "dump", "--root", ".", "--out", "a/abi.json"]);
    assert!(first.status.success(), "{}", stderr_of(&first));
    let second = run_cli(&p.0, &["abi", "dump", "--root", ".", "--out", "b/abi.json"]);
    assert!(second.status.success(), "{}", stderr_of(&second));
    let a = p.read_bytes("a/abi.json");
    let b = p.read_bytes("b/abi.json");
    assert_eq!(a, b, "two runs must produce identical bytes (ABI-SYM-09)");
    assert_eq!(
        a,
        stdout_of(&stdout).into_bytes(),
        "the file and stdout forms must agree"
    );
}

#[test]
fn test_abi_dump_cli_03_whole_program_profile_is_rejected() {
    let p = TempProject::new("03");
    write_c_module(&p, "c11/0.2");
    let out = run_cli(&p.0, &["abi", "dump", "--root", ".", "--out", "abi.json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr_of(&out));
    assert!(
        stderr_of(&out).contains("E-ABI-MANIFEST-UNSUPPORTED"),
        "{}",
        stderr_of(&out)
    );
    assert!(
        !p.0.join("abi.json").exists(),
        "no manifest must be written"
    );
}

#[test]
fn test_abi_dump_cli_04_unknown_subcommand_is_a_usage_error() {
    let p = TempProject::new("04");
    write_c_module(&p, "c11/0.3");
    let out = run_cli(&p.0, &["abi", "frobnicate"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr_of(&out));
    assert!(
        stderr_of(&out).contains("expected abi header or dump"),
        "{}",
        stderr_of(&out)
    );
}
