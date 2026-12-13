//! Action 10 (review r2, decision 31a, R2-41): the by-value aggregate size
//! cap was raised from 64 KiB to 16 MiB so lz4-style lookup tables compile;
//! aggregates above the new cap are still rejected with a positioned
//! E-IR-AGGREGATE-SIZE diagnostic that carries a help hint.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn utiny_bin() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(path);
    }
    let mut p = std::env::current_exe().expect("current_exe");
    p.pop(); // deps
    p.pop(); // debug
    p.push("utiny");
    if !p.exists() {
        let st = Command::new("cargo")
            .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
            .status()
            .expect("cargo build utiny");
        assert!(st.success(), "failed to build utiny CLI");
    }
    p
}

fn write_project(dir: &std::path::Path, profile: &str, file: &str, source: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("mkdir");
    let src = dir.join(file);
    std::fs::write(&src, source).expect("write source");
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{file}\"]}}"
    );
    let manifest_path = dir.join("project.json");
    std::fs::write(&manifest_path, manifest).expect("write manifest");
    manifest_path
}

fn check_project(manifest: &std::path::Path) -> (i32, String) {
    let out = Command::new(utiny_bin())
        .arg("check")
        .arg("--manifest")
        .arg(manifest)
        .arg("--error-format")
        .arg("short")
        .arg("--max-errors")
        .arg("1024")
        .output()
        .expect("run utiny check");
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "utiny-aggsize-{}-{}-{}",
        tag,
        std::process::id(),
        id
    ))
}

#[test]
fn c_lz4_style_large_aggregates_accepted() {
    let dir = temp_dir("c-accept");
    // Mirrors lz4hc.h shapes: chainTable 128 KiB and the 262 200-byte stream
    // union member that used to trip the 64 KiB cap (R2-41).
    let source = [
        "struct HC {",
        "    unsigned int hash[16384];",
        "    unsigned short chain[65536];",
        "};",
        "struct Stream { char minStateSize[262200]; };",
        "int main(void) {",
        "    struct HC hc;",
        "    hc.hash[0] = 1u;",
        "    hc.chain[65535] = 2u;",
        "    struct Stream s;",
        "    s.minStateSize[0] = (char)hc.hash[0] + (char)hc.chain[65535];",
        "    return s.minStateSize[0];",
        "}",
    ]
    .join("\n");
    let manifest = write_project(&dir, "c11/0.3", "main.c", &source);
    let (exit, text) = check_project(&manifest);
    assert_eq!(exit, 0, "lz4-style aggregates must compile now: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_aggregate_over_16mib_still_rejected_with_help() {
    let dir = temp_dir("c-reject");
    let source = [
        "struct Huge { char a[17000000]; };",
        "int main(void) { struct Huge h; h.a[0] = 1; return h.a[0]; }",
    ]
    .join("\n");
    let manifest = write_project(&dir, "c11/0.3", "main.c", &source);
    let (exit, text) = check_project(&manifest);
    assert_eq!(exit, 1, ">16 MiB aggregate must stay rejected: {text}");
    assert!(
        text.contains("E-IR-AGGREGATE-SIZE"),
        "diagnostic code missing: {text}"
    );
    assert!(
        text.contains("16 MiB"),
        "limit must be named in the diagnostic: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn go_oversized_array_still_rejected() {
    let dir = temp_dir("go-reject");
    let source = [
        "package main",
        "",
        "func main() {",
        "    var big [17000000]byte",
        "    _ = big",
        "}",
    ]
    .join("\n");
    let manifest = write_project(&dir, "go1/0.3", "main.go", &source);
    let (exit, text) = check_project(&manifest);
    assert_eq!(exit, 1, ">16 MiB Go array must stay rejected: {text}");
    assert!(
        text.contains("E-IR-AGGREGATE-SIZE"),
        "diagnostic code missing: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
