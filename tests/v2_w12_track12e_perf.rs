//! Wave 12 Track 12E (`TEST-V2-W12-12E-PERF-01`):
//! End-to-end determinism, incremental/parallel equivalence at BOTH `-O0` and `-O2`,
//! and `-O2` zero-include + scoped-include incremental reuse on a reused `Session`.
//!
//! Exercises a 3-TU C project (`a.c -> a.h`, `b.c -> b.h`, `main.c` with 0 `#include`s) with:
//! - nested macro forwarding/paste/stringify,
//! - `W-UNUSED-PARAM` and `W-C11-IMPLICIT-NARROWING` warnings with macro provenance,
//! - intra-block and cross-block store-to-load forwarding & dead-store elimination candidates.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::driver::parallel::host_default_triple;
use utiny_compiler::{ProjectInput, Session};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w12e-{tag}-{}-{}",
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

// TEST-V2-W12-12E-PERF-01
#[test]
fn test_v2_w12_12e_perf_01_determinism_and_zero_include_reuse() {
    let dir = TempDir::new("perf-01");

    dir.write(
        "include/a.h",
        r#"#ifndef W12E_A_H
#define W12E_A_H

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

static int leaf_helper(int v) {
    int tmp = v + 3;
    return tmp * 2;
}

static int unused_internal_helper(int v) {
    return v * 13 + 7;
}

#define A_MAKE_FN(prefix, n) \
    int A_PASTE(prefix, n)(int unused_a, long long wide_a) { \
        int slot = 0; \
        int dead = 17; \
        slot = 41; \
        dead = 99; \
        (void)dead; \
        int fwd = slot; \
        slot = 7; \
        unsigned char narrow_a = A_L9(wide_a + fwd + leaf_helper(n)); \
        const char *tag = A_STR(A_PASTE(prefix, n)); \
        return (int)narrow_a + slot + (int)tag[0]; \
    }

#endif
"#,
    );

    dir.write(
        "include/b.h",
        r#"#ifndef W12E_B_H
#define W12E_B_H

struct w12e_pair {
    int first;
    int second;
};

#define B_WRAP1(x) ((x) ^ 3)
#define B_WRAP2(x) B_WRAP1((x) + 5)
#define B_WRAP3(x) B_WRAP2((x) + 7)
#define B_NARROW(v) B_WRAP3(v)
#define B_ADDEND 1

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
    struct w12e_pair pair;
    pair.first = 11;
    pair.second = 22;
    /* Overwritten dead store + intra/cross-block forwarding candidates. */
    pair.first = 33;
    int loaded_first = pair.first;
    int loaded_second = pair.second;
    int cross = loaded_first;
    if (wide_b > 0) {
        pair.second = 44;
        cross = pair.second + pair.first;
    } else {
        cross = loaded_second + B_ADDEND;
    }
    /* Trailing dead stores before return on non-escaping local alloca. */
    pair.first = 55;
    pair.second = 66;
    unsigned char narrow_b = B_NARROW(wide_b + cross + B_ADDEND);
    return (int)narrow_b + loaded_first;
}
"#,
    );

    // Intentionally ZERO `#include` directives in main.c.
    let main_src = r#"extern int unit_a_1(int, long long);
extern int unit_a_2(int, long long);
extern int unit_b_memopt(int, long long);
extern int puts(const char *s);

int main(void) {
    int tmp = 10;
    tmp = 20;
    int read_back = tmp;
    tmp = 30;
    int total = unit_a_1(read_back, 0) + unit_a_2(2, 0) + unit_b_memopt(3, 0);
    if (total == 510) {
        puts("w12e=510");
    } else if (total == 508) {
        puts("w12e=508");
    } else {
        puts("w12e=err");
    }
    return total & 0x7f;
}
"#;
    assert!(
        !main_src.contains("#include"),
        "main.c must contain zero #include directives"
    );
    dir.write("main.c", main_src);

    let obj_manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","stdlib":true,"include_dirs":["include"],"files":["a.c","b.c","main.c"]}"#,
    );

    // 5-mode determinism and zero-lost-warning equivalence at both -O0 and -O2.
    let bytes_o0 = verify_opt_level_determinism(&obj_manifest, &dir, "0");
    let bytes_o2 = verify_opt_level_determinism(&obj_manifest, &dir, "2");
    assert_ne!(
        bytes_o0, bytes_o2,
        "sanity check: -O0 and -O2 object bytes must reflect optimization"
    );

    // -O2 zero-include + scoped-include precision on a reused Session.
    let triple = host_default_triple();
    let sess_manifest = dir.write(
        "project-sess.json",
        &format!(
            r#"{{
                "schema_version": 2,
                "abi": "utiny.abi.v1",
                "language_profile": "c11-native/0.5",
                "target": "native",
                "target_triple": "{triple}",
                "stdlib": true,
                "include_dirs": ["include"],
                "modules": [
                    {{"id": "a", "language_profile": "c11-native/0.5", "files": ["a.c"]}},
                    {{"id": "b", "language_profile": "c11-native/0.5", "files": ["b.c"]}},
                    {{"id": "main", "language_profile": "c11-native/0.5", "files": ["main.c"], "imports": [{{"symbol": "unit_a_1", "module": "a"}}, {{"symbol": "unit_a_2", "module": "a"}}, {{"symbol": "unit_b_memopt", "module": "b"}}]}}
                ],
                "entry_module": "main"
            }}"#
        ),
    );
    let sess = Session::new();
    let exe = dir.path("w12e_app");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        opt_level: 2,
        ..NativeBuildRequest::default()
    };

    let inp1 = ProjectInput::from_manifest_file(&sess_manifest).expect("manifest 1");
    let b1 = sess
        .build_native_artifact(&inp1, &exe, &req)
        .expect("cold -O2 build");
    assert_eq!(b1.reuse.modules.hits, 0, "cold build must have 0 hits");
    assert_eq!(b1.reuse.modules.misses, 3, "cold build must have 3 misses");
    let out1 = Command::new(&exe).output().expect("run exe 1");
    let rc1 = out1.status.code().expect("exit code 1");
    let stdout1 = String::from_utf8_lossy(&out1.stdout);

    let inp2 = ProjectInput::from_manifest_file(&sess_manifest).expect("manifest 2");
    let b2 = sess
        .build_native_artifact(&inp2, &exe, &req)
        .expect("warm -O2 build");
    assert_eq!(b2.reuse.modules.hits, 3, "warm build must hit all 3 TUs");
    assert_eq!(b2.reuse.modules.misses, 0, "warm build must miss 0 TUs");
    let out2 = Command::new(&exe).output().expect("run exe 2");
    let rc2 = out2.status.code().expect("exit code 2");
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert_eq!(rc1, rc2, "warm build exit code must stay exact");
    assert_eq!(stdout1, stdout2, "warm build stdout must stay exact");

    // Mutate only b.h (included exclusively by b.c): BOTH a.c and zero-include main.c MUST reuse.
    dir.write(
        "include/b.h",
        r#"#ifndef W12E_B_H
#define W12E_B_H

struct w12e_pair {
    int first;
    int second;
};

#define B_WRAP1(x) ((x) ^ 3)
#define B_WRAP2(x) B_WRAP1((x) + 5)
#define B_WRAP3(x) B_WRAP2((x) + 7)
#define B_NARROW(v) B_WRAP3(v)
#define B_ADDEND 2

#endif
"#,
    );
    let inp3 = ProjectInput::from_manifest_file(&sess_manifest).expect("manifest 3");
    let b3 = sess
        .build_native_artifact(&inp3, &exe, &req)
        .expect("b.h-mutated -O2 build");
    assert_eq!(
        b3.reuse.modules.hits, 2,
        "expected hits=2 after mutating b.h at -O2, got {:?}",
        b3.reuse.modules
    );
    assert_eq!(
        b3.reuse.modules.misses, 1,
        "expected misses=1 after mutating b.h at -O2, got {:?}",
        b3.reuse.modules
    );
    let reason = |id: &str| {
        b3.reuse
            .modules
            .entries
            .iter()
            .find(|e| e.module_id == id)
            .map(|e| e.reason)
    };
    assert_eq!(reason("a.c"), Some("session_hit"));
    assert_eq!(reason("main.c"), Some("session_hit"));
    assert_eq!(reason("b.c"), Some("new_key"));
    let out3 = Command::new(&exe).output().expect("run exe 3");
    let rc3 = out3.status.code().expect("exit code 3");
    let stdout3 = String::from_utf8_lossy(&out3.stdout);
    // B_ADDEND=1: a1=218, a2=220, b=((24+12)^3)+33=72 => total=510 (0x7f mask=126).
    // B_ADDEND=2: a1=218, a2=220, b=((26+12)^3)+33=70 => total=508 (0x7f mask=124).
    assert_eq!(stdout1, "w12e=510\n", "unexpected baseline stdout");
    assert_eq!(rc1, 126, "unexpected baseline exit code {rc1}");
    assert_eq!(stdout3, "w12e=508\n", "unexpected post-mutation stdout");
    assert_eq!(rc3, 124, "unexpected post-mutation exit code {rc3}");
}
