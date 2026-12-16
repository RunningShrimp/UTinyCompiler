//! FIX-K-05: the C11 front end used to clone the whole file-scope signature
//! map into every parsed `FunctionDecl` (`visible.clone()` in
//! `parse_top_level`), so peak memory grew quadratically with the number of
//! declarations in one translation unit. A kernel-header-sized TU (~2.6k
//! static inline functions) reached ~1 GB of live snapshot memory and
//! aborted with `memory allocation of ... failed` before any diagnostic was
//! produced.
//!
//! Declarations now record `(unit_log, visible_upto)` slices of an
//! append-only signature log and each body folds its own borrowed view, so
//! name-resolution state stays linear in TU size. This test keeps the
//! translation unit under a hard `ulimit -v` and asserts the check completes
//! with a real exit status instead of an OOM abort.

#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

fn utiny_bin() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(path);
    }
    let mut p = std::env::current_exe().expect("current_exe");
    p.pop(); // deps
    p.pop(); // debug
    p.push("utiny");
    // Always (re)build: a stale binary from an earlier run would silently
    // keep asserting the pre-fix behavior.
    let st = Command::new("cargo")
        .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
        .status()
        .expect("cargo build utiny");
    assert!(st.success(), "failed to build utiny CLI");
    p
}

/// N static-inline functions, each calling the previous one, so every later
/// body must resolve names declared before it (visibility semantics).
fn gen_source(n: usize) -> String {
    let mut src = String::from("static inline int f0(void) { return 0; }\n");
    for i in 1..n {
        src.push_str(&format!(
            "static inline int f{i}(void) {{ return f{}() + 1; }}\n",
            i - 1
        ));
    }
    src.push_str(&format!("int main(void) {{ return f{}(); }}\n", n - 1));
    src
}

#[test]
fn tu_with_many_inline_functions_stays_within_bounded_memory() {
    let dir = std::env::temp_dir().join(format!("utiny-k05-declscale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let n = 2600;
    std::fs::write(dir.join("main.c"), gen_source(n)).expect("write source");
    std::fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}",
    )
    .expect("write manifest");

    // 512 MiB virtual memory cap. The quadratic snapshot clone allocates
    // ~1 GB for this TU, so a regressed binary aborts here (exit 134).
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "ulimit -v 524288 && exec '{}' check --manifest '{}/project.json' --error-format json --max-errors 200",
            utiny_bin().display(),
            dir.display()
        ))
        .output()
        .expect("run utiny under ulimit");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let _ = std::fs::write(
        std::env::temp_dir().join("utiny-k05-declscale-last.log"),
        format!(
            "rc={:?}\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}",
            out.status.code()
        ),
    );

    assert!(
        !stderr.contains("memory allocation of"),
        "front end must not abort on OOM; stderr head: {}",
        &stderr[..stderr.len().min(2000)]
    );
    assert_ne!(out.status.code(), Some(134), "OOM abort (SIGABRT) detected");
    assert!(
        out.status.success(),
        "valid TU must check cleanly; stdout: {stdout}; stderr: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
