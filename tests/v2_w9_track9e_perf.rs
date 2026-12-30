//! Wave 9 Track 9E (`TEST-V2-W9-9E-PERF-01`):
//! End-to-end determinism, macro-provenance fidelity (up to and past
//! `MAX_PROVENANCE_DEPTH = 8`), and strict `--full --jobs 1` vs incremental vs
//! `--jobs 4` equivalence (emitted `.o` bytes + full diagnostics incl. warnings)
//! covering the Track 9E `set_expansion_from` / `set_expansion_from_cached`
//! provenance-sharing optimization.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w9e-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("create parent dir");
        }
        fs::write(&p, contents).expect("write file");
        p
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_build(
    manifest: &Path,
    out_obj: &Path,
    cache_dir: &Path,
    full: bool,
    jobs: &str,
) -> (Vec<u8>, Vec<serde_json::Value>) {
    let mut cmd = Command::new(utiny_bin());
    cmd.args([
        "build",
        "--manifest",
        manifest.to_str().expect("manifest utf8"),
        "--target",
        "native",
        "--std",
        "gnu11",
        "--emit",
        "obj",
        "--opt-level",
        "2",
        "--error-format",
        "json",
        "--max-errors",
        "50",
        "--jobs",
        jobs,
        "--cache-dir",
        cache_dir.to_str().expect("cache utf8"),
        "--out",
        out_obj.to_str().expect("out utf8"),
    ]);
    if full {
        cmd.arg("--full");
    }
    let out = cmd.output().expect("spawn utiny build");
    assert!(
        out.status.success(),
        "utiny build (full={full}, jobs={jobs}) failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let obj_bytes = fs::read(out_obj).expect("read emitted object");
    assert!(!obj_bytes.is_empty(), "emitted object must be non-empty");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut diags: Vec<serde_json::Value> = stderr
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('{') {
                serde_json::from_str::<serde_json::Value>(trimmed).ok()
            } else {
                None
            }
        })
        .collect();
    diags.sort_by_key(|v| serde_json::to_string(v).unwrap_or_default());
    (obj_bytes, diags)
}

#[test]
fn test_v2_w9_9e_perf_01_macro_provenance_and_parallel_incremental_equivalence() {
    let dir = TempDir::new("perf-01");
    dir.write(
        "include/nested.h",
        r#"#ifndef W9E_NESTED_H
#define W9E_NESTED_H

#define PASTE_INNER(a, b) a##b
#define PASTE(a, b) PASTE_INNER(a, b)
#define STR_INNER(x) #x
#define STR(x) STR_INNER(x)

/* Depth 1..12 macro forwarding to exercise both cached spine sharing (<8)
 * and capped provenance depth (>=8) without losing inner provenance or bytes. */
#define L1(x) ((x) + 1)
#define L2(x) L1((x) + 2)
#define L3(x) L2((x) + 3)
#define L4(x) L3((x) + 4)
#define L5(x) L4((x) + 5)
#define L6(x) L5((x) + 6)
#define L7(x) L6((x) + 7)
#define L8(x) L7((x) + 8)
#define L9(x) L8((x) + 9)
#define L10(x) L9((x) + 10)
#define L11(x) L10((x) + 11)
#define L12(x) L11((x) + 12)

/* Multi-token argument expansion shared across repeated macro uses. */
#define DUP_SUM(expr) ((expr) + (expr) + (expr))
#define NARROW_AT_DEPTH3(wide_v) L3(wide_v)
#define NARROW_AT_DEPTH12(wide_v) L12(wide_v)

#define MAKE_FN(prefix, n) \
    int PASTE(prefix, n)(int unused_arg, long long wide_arg) { \
        signed char c1 = (signed char)0; \
        unsigned char c2 = NARROW_AT_DEPTH3(wide_arg); \
        unsigned char c3 = NARROW_AT_DEPTH12(wide_arg); \
        const char *tag = STR(PASTE(prefix, n)); \
        int acc = DUP_SUM(L12(c1 + (int)tag[0])); \
        return acc + (int)c2 + (int)c3; \
    }

#endif
"#,
    );

    dir.write(
        "tu_a.c",
        r#"#include "nested.h"
MAKE_FN(alpha_, 1)
MAKE_FN(alpha_, 2)
"#,
    );
    dir.write(
        "tu_b.c",
        r#"#include "nested.h"
MAKE_FN(beta_, 1)
int beta_chain(int x, long long w) {
    unsigned char narrowed = L10(w + x);
    return (int)narrowed + DUP_SUM(L8(x));
}
"#,
    );
    dir.write(
        "tu_c.c",
        r#"#include "nested.h"
extern int alpha_1(int, long long);
extern int alpha_2(int, long long);
extern int beta_1(int, long long);
extern int beta_chain(int, long long);
int combine_all(int unused_top, long long w) {
    return alpha_1(1, w) + alpha_2(2, w) + beta_1(3, w) + beta_chain(4, w);
}
"#,
    );
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"include_dirs":["include"],"files":["tu_a.c","tu_b.c","tu_c.c"]}"#,
    );

    let cache_j1 = dir.path("cache-j1");
    let cache_j4_cold = dir.path("cache-j4-cold");
    fs::create_dir_all(&cache_j1).expect("mkdir cache-j1");
    fs::create_dir_all(&cache_j4_cold).expect("mkdir cache-j4-cold");

    let out_full_1 = dir.path("full_j1_a.o");
    let out_full_2 = dir.path("full_j1_b.o");
    let out_inc = dir.path("inc_j1.o");
    let out_j4_cold = dir.path("full_j4_cold.o");
    let out_j4_warm = dir.path("inc_j4_warm.o");

    let (bytes_full_1, diags_full_1) = run_build(&manifest, &out_full_1, &cache_j1, true, "1");
    let (bytes_full_2, diags_full_2) = run_build(&manifest, &out_full_2, &cache_j1, true, "1");
    let (bytes_inc, diags_inc) = run_build(&manifest, &out_inc, &cache_j1, false, "1");
    let (bytes_j4_cold, diags_j4_cold) =
        run_build(&manifest, &out_j4_cold, &cache_j4_cold, true, "4");
    let (bytes_j4_warm, diags_j4_warm) = run_build(&manifest, &out_j4_warm, &cache_j1, false, "4");

    // Must emit warnings (including macro provenance entries) and never drop them.
    let warnings_full_1: Vec<_> = diags_full_1
        .iter()
        .filter(|d| d.get("level").and_then(|v| v.as_str()) == Some("warning"))
        .collect();
    assert!(
        warnings_full_1
            .iter()
            .any(|d| d.get("code").and_then(|v| v.as_str()) == Some("W-UNUSED-PARAM")),
        "expected W-UNUSED-PARAM warnings in diagnostics: {diags_full_1:?}"
    );
    assert!(
        warnings_full_1
            .iter()
            .any(|d| d.get("code").and_then(|v| v.as_str()) == Some("W-C11-IMPLICIT-NARROWING")),
        "expected W-C11-IMPLICIT-NARROWING warnings in diagnostics: {diags_full_1:?}"
    );
    let has_macro_provenance = warnings_full_1.iter().any(|d| {
        serde_json::to_string(d)
            .unwrap_or_default()
            .contains("in expansion of macro")
    });
    assert!(
        has_macro_provenance,
        "expected nested macro warning diagnostics to carry `in expansion of macro` provenance: {warnings_full_1:?}"
    );

    assert_eq!(
        bytes_full_1, bytes_full_2,
        "repeated --full --jobs 1 builds must be byte-identical"
    );
    assert_eq!(
        bytes_full_1, bytes_inc,
        "incremental --jobs 1 must be byte-identical to --full --jobs 1"
    );
    assert_eq!(
        bytes_full_1, bytes_j4_cold,
        "--full --jobs 4 must be byte-identical to --full --jobs 1"
    );
    assert_eq!(
        bytes_full_1, bytes_j4_warm,
        "incremental --jobs 4 must be byte-identical to --full --jobs 1"
    );

    assert_eq!(
        diags_full_1, diags_full_2,
        "repeated --full --jobs 1 diagnostics must match identically"
    );
    assert_eq!(
        diags_full_1, diags_inc,
        "incremental --jobs 1 must preserve all warnings and provenance identically"
    );
    assert_eq!(
        diags_full_1, diags_j4_cold,
        "--full --jobs 4 diagnostics must match --full --jobs 1 identically"
    );
    assert_eq!(
        diags_full_1, diags_j4_warm,
        "incremental --jobs 4 must preserve all warnings and provenance identically"
    );
}
