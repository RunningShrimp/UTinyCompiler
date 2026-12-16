//! FIX-K-05 red A: a doubling object-like macro chain is an expansion bomb.
//! Each level doubles the produced text (`B_k` expands to `2^k` copies of
//! `x`), so cumulative expansion work grows exponentially while the line
//! never completes — the old 16 MiB *final output* budget cannot fire and
//! the process used to grow past any memory cap and abort with
//! `memory allocation of ... failed` and zero diagnostics.
//!
//! The expansion-cost budget charges every expansion input/output, every
//! substituted body and every rescan/join rewrite; once it trips, the
//! preprocessor reports the structured `E-PP-BUDGET` diagnostic instead of
//! being killed by the allocator.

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
    if !p.exists() {
        let st = Command::new("cargo")
            .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
            .status()
            .expect("cargo build utiny");
        assert!(st.success(), "failed to build utiny CLI");
    }
    p
}

fn bomb_source(levels: u32) -> String {
    let mut src = String::from("#define B0 x\n");
    for k in 1..=levels {
        let prev = k - 1;
        src.push_str(&format!("#define B{k} B{prev} B{prev}\n"));
    }
    // `B{levels}` expands to 2^levels copies of `x`.
    src.push_str(&format!("B{levels}\nint stop(void) {{ return 0; }}\n"));
    src
}

#[test]
fn expansion_bomb_reports_budget_diagnostic_instead_of_oom_abort() {
    let dir = std::env::temp_dir().join(format!("utiny-k05-bomb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("main.c"), bomb_source(31)).expect("write source");
    std::fs::write(
        dir.join("project.json"),
        "{\"language_profile\":\"c11-native/0.5\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}",
    )
    .expect("write manifest");

    // 512 MiB virtual memory cap: the unbounded expansion used to be killed
    // by the allocator (exit 134, no diagnostics) inside this budget.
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
    let _ = std::fs::write(
        std::env::temp_dir().join("utiny-k05-bomb-last.log"),
        format!("rc={:?}\nSTDERR:\n{stderr}", out.status.code()),
    );

    assert_ne!(
        out.status.code(),
        Some(134),
        "expansion bomb must not abort on OOM"
    );
    assert!(
        !stderr.contains("memory allocation of"),
        "allocator abort leaked through the budget: {stderr}"
    );
    assert!(
        stderr.contains("E-PP-BUDGET"),
        "expansion bomb must surface a structured E-PP-BUDGET diagnostic; stderr: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
