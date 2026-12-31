//! Wave 10 Track 10E (`TEST-V2-W10-10E-PERF-01`):
//! End-to-end determinism and incremental/parallel equivalence at BOTH `-O0`
//! (per-TU scoped `utiny-db` header closure active) and `-O2` (`MemOptPass`
//! store-to-load forwarding & dead-store elimination active).
//!
//! Exercises a multi-TU C project with:
//! - distinct per-TU header includes (`a.c` -> `a.h`, `b.c` -> `b.h`, `c.c`),
//! - nested macros (paste, stringify, forwarding past `MAX_PROVENANCE_DEPTH`),
//! - warnings (`W-UNUSED-PARAM`, `W-C11-IMPLICIT-NARROWING`) with provenance,
//! - intra-block store-to-load forwarding and dead-store elimination candidates.
//!
//! Verifies exact `.o` byte-equality AND exact diagnostic equality (zero lost
//! warnings) across all 5 build modes at both `-O0` and `-O2`:
//! 1. `--full --jobs 1` (run 1)
//! 2. `--full --jobs 1` (run 2)
//! 3. incremental `--jobs 1`
//! 4. `--full --jobs 4`
//! 5. incremental `--jobs 4`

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
            "utiny-w10e-{tag}-{}-{}",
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
    opt_level: &str,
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
        opt_level,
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
        "utiny build (opt={opt_level}, full={full}, jobs={jobs}) failed:\nstdout:\n{}\nstderr:\n{}",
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

fn verify_opt_level_determinism(manifest: &Path, dir: &TempDir, opt_level: &str) -> Vec<u8> {
    let cache_j1 = dir.path(&format!("cache-o{opt_level}-j1"));
    let cache_j4_cold = dir.path(&format!("cache-o{opt_level}-j4-cold"));
    fs::create_dir_all(&cache_j1).expect("mkdir cache-j1");
    fs::create_dir_all(&cache_j4_cold).expect("mkdir cache-j4-cold");

    let out_full_1 = dir.path(&format!("o{opt_level}-full-j1-1.o"));
    let out_full_2 = dir.path(&format!("o{opt_level}-full-j1-2.o"));
    let out_inc_j1 = dir.path(&format!("o{opt_level}-inc-j1.o"));
    let out_full_j4 = dir.path(&format!("o{opt_level}-full-j4.o"));
    let out_inc_j4 = dir.path(&format!("o{opt_level}-inc-j4.o"));

    let (b_full_1, d_full_1) = run_build(manifest, &out_full_1, &cache_j1, opt_level, true, "1");
    let (b_full_2, d_full_2) = run_build(manifest, &out_full_2, &cache_j1, opt_level, true, "1");
    let (b_inc_j1, d_inc_j1) = run_build(manifest, &out_inc_j1, &cache_j1, opt_level, false, "1");
    let (b_full_j4, d_full_j4) =
        run_build(manifest, &out_full_j4, &cache_j4_cold, opt_level, true, "4");
    let (b_inc_j4, d_inc_j4) = run_build(manifest, &out_inc_j4, &cache_j1, opt_level, false, "4");

    let warnings: Vec<_> = d_full_1
        .iter()
        .filter(|d| d.get("level").and_then(|v| v.as_str()) == Some("warning"))
        .collect();
    assert!(
        warnings
            .iter()
            .any(|d| d.get("code").and_then(|v| v.as_str()) == Some("W-UNUSED-PARAM")),
        "-O{opt_level}: expected W-UNUSED-PARAM warning, got: {d_full_1:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|d| d.get("code").and_then(|v| v.as_str()) == Some("W-C11-IMPLICIT-NARROWING")),
        "-O{opt_level}: expected W-C11-IMPLICIT-NARROWING warning, got: {d_full_1:?}"
    );
    let has_provenance = warnings.iter().any(|d| {
        serde_json::to_string(d)
            .unwrap_or_default()
            .contains("in expansion of macro")
    });
    assert!(
        has_provenance,
        "-O{opt_level}: expected nested macro provenance in warnings: {warnings:?}"
    );

    assert_eq!(
        b_full_1, b_full_2,
        "-O{opt_level}: repeated --full --jobs 1 .o bytes differ"
    );
    assert_eq!(
        b_full_1, b_inc_j1,
        "-O{opt_level}: incremental --jobs 1 .o bytes differ from --full --jobs 1"
    );
    assert_eq!(
        b_full_1, b_full_j4,
        "-O{opt_level}: --full --jobs 4 .o bytes differ from --full --jobs 1"
    );
    assert_eq!(
        b_full_1, b_inc_j4,
        "-O{opt_level}: incremental --jobs 4 .o bytes differ from --full --jobs 1"
    );

    assert_eq!(
        d_full_1, d_full_2,
        "-O{opt_level}: repeated --full --jobs 1 diagnostics differ"
    );
    assert_eq!(
        d_full_1, d_inc_j1,
        "-O{opt_level}: incremental --jobs 1 lost or altered diagnostics"
    );
    assert_eq!(
        d_full_1, d_full_j4,
        "-O{opt_level}: --full --jobs 4 diagnostics differ from --full --jobs 1"
    );
    assert_eq!(
        d_full_1, d_inc_j4,
        "-O{opt_level}: incremental --jobs 4 lost or altered diagnostics"
    );

    b_full_1
}

#[test]
fn test_v2_w10_10e_perf_01_o0_and_o2_determinism_equivalence() {
    let dir = TempDir::new("perf-01");

    dir.write(
        "include/a.h",
        r#"#ifndef W10E_A_H
#define W10E_A_H

#define A_PASTE_INNER(x, y) x##y
#define A_PASTE(x, y) A_PASTE_INNER(x, y)
#define A_STR_INNER(x) #x
#define A_STR(x) A_STR_INNER(x)

#define A_L1(x) ((x) + 1)
#define A_L2(x) A_L1((x) + 2)
#define A_L3(x) A_L2((x) + 3)
#define A_L4(x) A_L3((x) + 4)
#define A_L5(x) A_L4((x) + 5)
#define A_L6(x) A_L5((x) + 6)
#define A_L7(x) A_L6((x) + 7)
#define A_L8(x) A_L7((x) + 8)
#define A_L9(x) A_L8((x) + 9)

#define A_MAKE_FN(prefix, n) \
    int A_PASTE(prefix, n)(int unused_a, long long wide_a) { \
        int slot = 0; \
        int dead = 17; \
        slot = 41; \
        dead = 99; \
        (void)dead; \
        int fwd = slot; \
        slot = 7; \
        unsigned char narrow_a = A_L9(wide_a + fwd); \
        const char *tag = A_STR(A_PASTE(prefix, n)); \
        return (int)narrow_a + slot + (int)tag[0]; \
    }

#endif
"#,
    );

    dir.write(
        "include/b.h",
        r#"#ifndef W10E_B_H
#define W10E_B_H

struct w10e_pair {
    int first;
    int second;
};

#define B_WRAP1(x) ((x) ^ 3)
#define B_WRAP2(x) B_WRAP1((x) + 5)
#define B_WRAP3(x) B_WRAP2((x) + 7)
#define B_NARROW(v) B_WRAP3(v)

#endif
"#,
    );

    dir.write(
        "a.c",
        r#"#include "a.h"
A_MAKE_FN(unit_a_, 1)
A_MAKE_FN(unit_a_, 2)
"#,
    );

    dir.write(
        "b.c",
        r#"#include "b.h"
int unit_b_memopt(int unused_b, long long wide_b) {
    struct w10e_pair pair;
    pair.first = 11;
    pair.second = 22;
    /* Overwritten dead store + store-to-load forwarding candidates. */
    pair.first = 33;
    int loaded_first = pair.first;
    int loaded_second = pair.second;
    /* Trailing dead stores before return on non-escaping local alloca. */
    pair.first = 55;
    pair.second = 66;
    unsigned char narrow_b = B_NARROW(wide_b + loaded_first + loaded_second);
    return (int)narrow_b + loaded_first;
}
"#,
    );

    dir.write(
        "c.c",
        r#"extern int unit_a_1(int, long long);
extern int unit_a_2(int, long long);
extern int unit_b_memopt(int, long long);

int unit_c_combine(int unused_c, long long w) {
    int tmp = 10;
    tmp = 20;
    int read_back = tmp;
    tmp = 30;
    return unit_a_1(read_back, w) + unit_a_2(2, w) + unit_b_memopt(3, w);
}
"#,
    );

    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"include_dirs":["include"],"files":["a.c","b.c","c.c"]}"#,
    );

    let bytes_o0 = verify_opt_level_determinism(&manifest, &dir, "0");
    let bytes_o2 = verify_opt_level_determinism(&manifest, &dir, "2");
    assert_ne!(
        bytes_o0, bytes_o2,
        "sanity check: -O0 and -O2 object bytes should reflect optimization"
    );
}
