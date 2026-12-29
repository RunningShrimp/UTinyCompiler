//! Wave 5 Track 5E end-to-end C11 `-O0` vs `-O2` differential & IR reduction test.
//!
//! Covers:
//! - `TEST-V2-W5-PASS-04`: Compile a real C11 program with constant branches, constant switch,
//!   dead pure arithmetic, and loops via `utiny build --emit llvm-ir --opt-level 0` vs `2`.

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
        let dir = std::env::temp_dir().join(format!(
            "utiny-w5e-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_artifact(p: &TempProject, emit: &str, opt_level: &str, out_name: &str) -> PathBuf {
    let out = p.path(out_name);
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--emit",
        emit,
        "--opt-level",
        opt_level,
        "--out",
        out_name,
    ];
    if emit == "exe" && cfg!(target_os = "linux") && Path::new("/usr/bin/gcc").is_file() {
        args.extend(["--linker", "/usr/bin/gcc"]);
    }
    let res = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args(&args)
        .output()
        .expect("spawn utiny build");
    assert!(
        res.status.success(),
        "utiny build --emit {emit} --opt-level {opt_level} failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

fn count_ir_blocks(ir: &str) -> usize {
    ir.lines()
        .filter(|line| {
            let t = line.trim_start();
            !t.is_empty() && t.ends_with(':') && !t.starts_with(';')
        })
        .count()
}

fn count_ir_insts(ir: &str) -> usize {
    ir.lines()
        .filter(|line| line.starts_with("  ") && !line.trim_start().starts_with(';'))
        .count()
}

// TEST-V2-W5-PASS-04
#[test]
fn test_v2_w5_pass_04_o0_vs_o2_differential_and_ir() {
    let p = TempProject::new("o0-o2");
    let src = r#"
#include <stdio.h>

extern int dead_branch_marker(void);
int dead_branch_marker(void) { return -999; }

int compute(int n) {
    int dead_a = 10 + 20;
    int dead_b = dead_a * 3;
    int dead_c = dead_b ^ 0x55;
    (void)dead_c;

    int acc = 0;
    if (1) {
        acc += 7;
    } else {
        acc += dead_branch_marker();
    }
    if (0) {
        acc += dead_branch_marker();
    }
    switch (2) {
        case 1:
            acc += dead_branch_marker();
            break;
        case 2:
            acc += 35;
            break;
        default:
            acc += dead_branch_marker();
            break;
    }
    for (int i = 0; i < n; i++) {
        int unused = i * 1 + 0;
        (void)unused;
        acc += i;
    }
    return acc;
}

int main(void) {
    int r = compute(10);
    printf("result=%d\n", r);
    return r == 87 ? 0 : 1;
}
"#;
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );

    let ir_o0 = fs::read_to_string(build_artifact(&p, "llvm-ir", "0", "out_o0.ll"))
        .expect("read O0 llvm ir");
    let ir_o2 = fs::read_to_string(build_artifact(&p, "llvm-ir", "2", "out_o2.ll"))
        .expect("read O2 llvm ir");

    let compute_o0 = ir_o0
        .split("define ")
        .find(|chunk| chunk.contains("@compute("))
        .expect("compute in O0 IR");
    let compute_o2 = ir_o2
        .split("define ")
        .find(|chunk| chunk.contains("@compute("))
        .expect("compute in O2 IR");

    assert!(
        compute_o0.contains("call i32 @dead_branch_marker()"),
        "O0 IR must retain unoptimized dead branch marker call:\n{compute_o0}"
    );
    assert!(
        !compute_o2.contains("call i32 @dead_branch_marker()"),
        "O2 IR must eliminate dead branch marker call:\n{compute_o2}"
    );

    let blocks_o0 = count_ir_blocks(compute_o0);
    let blocks_o2 = count_ir_blocks(compute_o2);
    let insts_o0 = count_ir_insts(compute_o0);
    let insts_o2 = count_ir_insts(compute_o2);
    assert!(
        blocks_o2 < blocks_o0,
        "expected O2 blocks ({blocks_o2}) < O0 blocks ({blocks_o0})"
    );
    assert!(
        insts_o2 < insts_o0,
        "expected O2 insts ({insts_o2}) < O0 insts ({insts_o0})"
    );

    let exe_o0 = build_artifact(&p, "exe", "0", "app_o0");
    let exe_o2 = build_artifact(&p, "exe", "2", "app_o2");
    let out_o0 = Command::new(&exe_o0).output().expect("run O0 exe");
    let out_o2 = Command::new(&exe_o2).output().expect("run O2 exe");
    assert_eq!(out_o0.status.code(), Some(0));
    assert_eq!(out_o0.status.code(), out_o2.status.code());
    assert_eq!(out_o0.stdout, b"result=87\n");
    assert_eq!(out_o0.stdout, out_o2.stdout);
    assert_eq!(out_o0.stderr, out_o2.stderr);
}
