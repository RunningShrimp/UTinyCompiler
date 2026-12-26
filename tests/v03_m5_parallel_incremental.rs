mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp};
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m5-{tag}-{}-{}",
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

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else if let Ok(md) = entry.metadata() {
                total += md.len();
            }
        }
    }
    total
}

#[test]
fn test_v03_m5_capabilities_supported() {
    let registry = FrontendRegistry::builtin();
    for profile in ["c11/0.3", "go1/0.3"] {
        let frontend = registry.get(profile).expect("profile registered");
        assert!(frontend.descriptor().supports_workspace_manifest);
        assert!(frontend.descriptor().supports_parallel_modules);
    }
    let d02 = registry.lookup_descriptor("c11/0.2").expect("c11/0.2");
    assert!(!d02.supports_parallel_modules);
}

#[test]
fn test_v03_m5_c11_parallel_wave_determinism_and_early_cutoff() {
    let p = TempProject::new("c11-par");
    let cache_dir = p.0.join(".utiny-cache");
    p.write(
        "include/api.h",
        r#"#pragma once
int leaf_val(int x);
int mid_a(int x);
int mid_b(int x);
"#,
    );
    p.write(
        "src/leaf.c",
        r#"#include "api.h"
static int helper(int x) { return x + 10; }
int leaf_val(int x) { return helper(x); }
"#,
    );
    p.write(
        "src/mid_a.c",
        r#"#include "api.h"
int mid_a(int x) { return leaf_val(x) * 2; }
"#,
    );
    p.write(
        "src/mid_b.c",
        r#"#include "api.h"
int mid_b(int x) { return leaf_val(x) + 3; }
"#,
    );
    p.write(
        "src/main.c",
        r#"#include "api.h"
int main(void) { return mid_a(5) + mid_b(5); }
"#,
    );
    p.write(
        "project.json",
        r#"{
            "language_profile": "c11/0.3",
            "target": "native",
            "include_dirs": ["include"],
            "files": ["src/leaf.c", "src/mid_a.c", "src/mid_b.c", "src/main.c"],
            "stdlib": true
        }"#,
    );
    let manifest = p.0.join("project.json");

    // 1. Parallel jobs=1, 2, 4, 8 produce byte-identical artifacts!
    let mut artifacts = Vec::new();
    for jobs in [1usize, 2, 4, 8] {
        let sess = Session::new().with_jobs(jobs);
        let inp = ProjectInput::from_manifest_file(&manifest).expect("load");
        let built = sess.build(&inp).expect("build");
        let utiny_compiler::CompiledProgram::V2(ir) = &built.program;
        artifacts.push(
            utiny_backend::codegen::emit_program(
                ir,
                &utiny_backend::spi::CodegenOptions::default(),
            )
            .expect("emit ll")
            .into_bytes(),
        );
    }
    for (idx, bytes) in artifacts.iter().enumerate().skip(1) {
        assert_eq!(
            bytes, &artifacts[0],
            "artifact mismatch for jobs index {idx}"
        );
    }

    // 2. Cold cross-process build populates persistent v3 cache on disk
    let inp1 = ProjectInput::from_manifest_file(&manifest).expect("load");
    let cold_sess = Session::with_cache_dir(cache_dir.clone()).with_jobs(4);
    let cold_res = build_resp(&cold_sess, &inp1);
    assert_eq!(cold_res.status, Status::Ok, "{:#?}", cold_res);
    // leaf(5)=15 -> mid_a(5)=30, mid_b(5)=18 -> 48
    assert_eq!(cold_res.result["language_result"]["value"], 48);
    assert_eq!(cold_res.result["reuse"]["modules"]["misses"], 4);

    // 3. Brand-new Session (simulating separate process) hits disk cache for all 4 modules!
    let warm_sess = Session::with_cache_dir(cache_dir.clone()).with_jobs(4);
    let warm_res = build_resp(&warm_sess, &inp1);
    assert_eq!(warm_res.status, Status::Ok, "{:#?}", warm_res);
    assert_eq!(warm_res.result["language_result"]["value"], 48);
    assert_eq!(warm_res.result["reuse"]["modules"]["hits"], 4);
    assert_eq!(warm_res.result["reuse"]["modules"]["misses"], 0);

    // 4. Private implementation edit in leaf.c (InterfaceDigest UNCHANGED):
    //    Only src/leaf.c recompiles; src/mid_a.c, src/mid_b.c, src/main.c hit disk cache (Early Cutoff)!
    p.write(
        "src/leaf.c",
        r#"#include "api.h"
static int helper(int x) { return x + 20; }
int leaf_val(int x) { return helper(x); }
"#,
    );
    let inp2 = ProjectInput::from_manifest_file(&manifest).expect("load2");
    let ec_sess = Session::with_cache_dir(cache_dir.clone()).with_jobs(4);
    let ec_res = build_resp(&ec_sess, &inp2);
    assert_eq!(ec_res.status, Status::Ok, "{:#?}", ec_res);
    // leaf(5)=25 -> mid_a(5)=50, mid_b(5)=28 -> 78
    assert_eq!(ec_res.result["language_result"]["value"], 78);
    assert_eq!(ec_res.result["reuse"]["modules"]["hits"], 3);
    assert_eq!(ec_res.result["reuse"]["modules"]["misses"], 1);
    assert!(
        ec_res.result["reuse"]["modules"]["early_cutoffs"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "expected early cutoff event: {:#?}",
        ec_res.result["reuse"]
    );

    // 5. Incremental artifact is byte-identical to --full --jobs 1
    let inp_final = ProjectInput::from_manifest_file(&manifest).expect("load");
    let b_inc = Session::with_cache_dir(cache_dir)
        .with_jobs(4)
        .build(&inp_final)
        .expect("inc build");
    let b_full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(&inp_final)
        .expect("full build");
    let utiny_compiler::CompiledProgram::V2(ir_inc) = &b_inc.program;
    let utiny_compiler::CompiledProgram::V2(ir_full) = &b_full.program;
    assert_eq!(
        utiny_backend::codegen::emit_program(
            ir_inc,
            &utiny_backend::spi::CodegenOptions::default()
        )
        .unwrap(),
        utiny_backend::codegen::emit_program(
            ir_full,
            &utiny_backend::spi::CodegenOptions::default()
        )
        .unwrap(),
    );
}

#[test]
fn test_v03_m5_go1_parallel_wave_determinism_and_early_cutoff() {
    let p = TempProject::new("go1-par");
    let cache_dir = p.0.join(".utiny-cache");
    p.write("go.mod", "module example.com/waves\ngo 1.22\n");
    p.write(
        "leaf/leaf.go",
        r#"package leaf
func secret(x int) int { return x + 7 }
func Value(x int) int { return secret(x) }
"#,
    );
    p.write(
        "mida/mida.go",
        r#"package mida
import "example.com/waves/leaf"
func CalcA(x int) int { return leaf.Value(x) * 3 }
"#,
    );
    p.write(
        "midb/midb.go",
        r#"package midb
import "example.com/waves/leaf"
func CalcB(x int) int { return leaf.Value(x) + 4 }
"#,
    );
    p.write(
        "main.go",
        r#"package main
import (
    "fmt"
    "example.com/waves/mida"
    "example.com/waves/midb"
)
func main() {
    fmt.Println(mida.CalcA(3) + midb.CalcB(3))
}
"#,
    );

    // 1. Parallel jobs=1, 2, 4, 8 produce byte-identical Go1 artifacts
    let manifest_path = p.0.join("project.json");
    p.write(
        "project.json",
        r#"{
            "language_profile": "go1/0.3",
            "target": "native",
            "discovery": "go_mod",
            "stdlib": true
        }"#,
    );
    let mut arts = Vec::new();
    for jobs in [1usize, 2, 4, 8] {
        let inp = ProjectInput::from_manifest_file(&manifest_path).expect("load");
        let built = Session::new()
            .with_jobs(jobs)
            .build(&inp)
            .expect("build go");
        let utiny_compiler::CompiledProgram::V2(ir) = &built.program;
        arts.push(
            utiny_backend::codegen::emit_program(
                ir,
                &utiny_backend::spi::CodegenOptions::default(),
            )
            .unwrap()
            .into_bytes(),
        );
    }
    for (idx, b) in arts.iter().enumerate().skip(1) {
        assert_eq!(b, &arts[0], "go artifact mismatch for jobs idx {idx}");
    }

    // 2. Cold build (Process 1) populates disk cache
    let inp1 = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    let cold = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    assert_eq!(cold.status, Status::Ok, "{:#?}", cold);
    // leaf(3)=10 -> mida=30, midb=14 -> 44
    assert_eq!(cold.result["stdout"], "44\n");

    // 3. Brand-new Session (Process 2): full cross-process disk cache hit!
    let warm = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    assert_eq!(warm.status, Status::Ok, "{:#?}", warm);
    assert_eq!(warm.result["stdout"], "44\n");
    assert!(
        warm.result["reuse"]["bodies"]["hits"].as_u64().unwrap() >= 4,
        "expected cross-process body hits: {:#?}",
        warm.result["reuse"]
    );
    assert_eq!(warm.result["reuse"]["bodies"]["misses"], 0);

    // 4. Edit private implementation inside leaf/leaf.go (exported signature Value(int) int UNCHANGED)
    //    Early Cutoff: mida, midb, main bodies are reused from disk cache without recompiling!
    p.write(
        "leaf/leaf.go",
        r#"package leaf
func secret(x int) int { return x + 17 }
func Value(x int) int { return secret(x) }
"#,
    );
    let inp2 = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover2");
    let ec = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp2,
    );
    assert_eq!(ec.status, Status::Ok, "{:#?}", ec);
    // leaf(3)=20 -> mida=60, midb=24 -> 84
    assert_eq!(ec.result["stdout"], "84\n");
    assert!(
        ec.result["reuse"]["modules"]["early_cutoffs"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "expected Go early cutoff: {:#?}",
        ec.result["reuse"]
    );
    assert!(
        ec.result["reuse"]["bodies"]["hits"].as_u64().unwrap() >= 3,
        "expected downstream packages mida/midb/main reused via Early Cutoff: {:#?}",
        ec.result["reuse"]
    );
}

#[test]
fn test_v03_m5_cache_corruption_recovery_and_quota_eviction() {
    let p = TempProject::new("corrupt");
    let cache_dir = p.0.join(".utiny-cache");
    p.write("a.c", "int add(int x, int y) { return x + y; }\n");
    p.write(
        "main.c",
        "int add(int x, int y);\nint main(void) { return add(19, 23); }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","main.c"],"stdlib":false}"#,
    );
    let manifest = p.0.join("project.json");
    let inp = ProjectInput::from_manifest_file(&manifest).expect("load");

    // Populate cache
    let r1 = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(2),
        &inp,
    );
    assert_eq!(r1.status, Status::Ok, "{:#?}", r1);
    assert_eq!(r1.result["language_result"]["value"], 42);

    // Corrupt every cached file in v3/
    let v3_dir = cache_dir.join("v3");
    assert!(v3_dir.exists(), "expected v3 cache directory");
    let mut corrupted = 0usize;
    for sub in ["mod", "iface", "body", "lex"] {
        let d = v3_dir.join(sub);
        if let Ok(rd) = fs::read_dir(&d) {
            for entry in rd.flatten() {
                if entry.path().is_file() {
                    fs::write(entry.path(), b"{corrupted-truncated-bytes").unwrap();
                    corrupted += 1;
                }
            }
        }
    }
    assert!(corrupted >= 2, "expected cached entries to corrupt");

    // Next build safely recovers from corruption & matches full build byte-for-byte
    let b_rec = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(2)
        .build(&inp)
        .expect("recover from corrupted cache");
    let b_full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build(&inp)
        .expect("full build");
    let utiny_compiler::CompiledProgram::V2(ir_rec) = &b_rec.program;
    let utiny_compiler::CompiledProgram::V2(ir_full) = &b_full.program;
    assert_eq!(
        utiny_backend::codegen::emit_program(
            ir_rec,
            &utiny_backend::spi::CodegenOptions::default()
        )
        .unwrap(),
        utiny_backend::codegen::emit_program(
            ir_full,
            &utiny_backend::spi::CodegenOptions::default()
        )
        .unwrap(),
    );

    // Quota eviction: tiny quota (4 KiB) evicts deterministically without failing
    let r_small = build_resp(
        &Session::with_cache_dir(cache_dir.clone())
            .with_cache_max_bytes(4096)
            .with_jobs(2),
        &inp,
    );
    assert_eq!(r_small.status, Status::Ok, "{:#?}", r_small);
    assert!(
        dir_size(&v3_dir) <= 4096 * 2,
        "expected quota eviction to bound v3 cache dir, got {} bytes",
        dir_size(&v3_dir)
    );
}
