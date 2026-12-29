//! Wave 5 Track 5A strict TDD acceptance test suite.
//!
//! Covers:
//! - `TEST-V2-W5-UBSAN-01`: Real C11 `--sanitize=undefined` runtime instrumentation
//!   matching `clang -fsanitize=undefined` / `libubsan` ABI, plus zero false positives.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w5a-{tag}-{}-{}",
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

fn build_ubsan(p: &TempProject, src: &str, opt_level: &str) -> PathBuf {
    p.write("main.c", src);
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
    );
    let out = p.path("app");
    let mut args = vec![
        "build",
        "--manifest",
        "project.json",
        "--sanitize=undefined",
        "--opt-level",
        opt_level,
        "--out",
        "app",
    ];
    if cfg!(target_os = "linux") && Path::new("/usr/bin/gcc").is_file() {
        args.extend(["--linker", "/usr/bin/gcc"]);
    }
    let build = Command::new(utiny_bin())
        .current_dir(&p.0)
        .args(&args)
        .output()
        .expect("spawn utiny build");
    assert!(
        build.status.success(),
        "utiny build --sanitize=undefined -O{opt_level} failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    out
}

fn run_ubsan(bin: &Path, arg: &str) -> Output {
    Command::new(bin)
        .arg(arg)
        .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=0")
        .output()
        .expect("run ubsan test binary")
}

// TEST-V2-W5-UBSAN-01
#[test]
fn test_v2_w5_ubsan_01_runtime_checks_and_no_false_positives() {
    let src = r#"
#include <limits.h>
#include <stddef.h>
#include <stdint.h>

struct S { int a; int b; };

static volatile int v_imax = INT_MAX;
static volatile int v_imin = INT_MIN;
static volatile int v_one = 1;
static volatile int v_two = 2;
static volatile int v_zero = 0;
static volatile int v_neg1 = -1;
static volatile int v_sh32 = 32;
static volatile int v_sh31 = 31;
static volatile int v_sh30 = 30;
static volatile long v_lmax = LONG_MAX;
static volatile long v_lmin = LONG_MIN;
static volatile long v_lone = 1L;
static volatile long v_ltwo = 2L;
static volatile long v_lneg1 = -1L;
static volatile long v_lsh64 = 64L;
static volatile unsigned int v_umax = UINT_MAX;
static volatile unsigned int v_uone = 1u;
static volatile unsigned int v_uzero = 0u;
static volatile struct S *v_null_s = (struct S *)0;
static volatile int *v_null_i = (int *)0;
static volatile unsigned char v_buf[16];

int parse_case(const char *s) {
    int n = 0;
    for (int i = 0; s[i] >= '0' && s[i] <= '9'; i++) {
        n = n * 10 + (s[i] - '0');
    }
    return n;
}

int main(int argc, char **argv) {
    int c = (argc > 1) ? parse_case(argv[1]) : 0;
    switch (c) {
    /* Positive UB cases: must trap with `runtime error:` and non-zero exit. */
    case 1: return (v_imax + v_one) == 0;
    case 2: return (v_imin - v_one) == 0;
    case 3: return (v_imax * v_two) == 0;
    case 4: return (-v_imin) == 0;
    case 5: return (v_lmax + v_lone) == 0;
    case 6: return (v_lmin - v_lone) == 0;
    case 7: return (v_lmax * v_ltwo) == 0;
    case 8: return (-v_lmin) == 0;
    case 9: { int x = v_imax; x += v_one; return x == 0; }
    case 10: { int x = v_imax; x++; return x == 0; }
    case 11: { int x = v_imin; --x; return x == 0; }
    case 12: return (v_one / v_zero) == 0;
    case 13: return (v_one % v_zero) == 0;
    case 14: return (v_uone / v_uzero) == 0;
    case 15: return (v_uone % v_uzero) == 0;
    case 16: return (v_imin / v_neg1) == 0;
    case 17: return (v_imin % v_neg1) == 0;
    case 18: return (v_lmin / v_lneg1) == 0;
    case 19: return (v_one << v_sh32) == 0;
    case 20: return (v_one << v_neg1) == 0;
    case 21: return (v_one >> v_sh32) == 0;
    case 22: return (v_neg1 << v_one) == 0;
    case 23: return (v_one << v_sh31) == 0;
    case 24: return (v_lone << v_lsh64) == 0;
    case 25: { int *p = (int *)v_null_i; return *p; }
    case 26: { struct S *p = (struct S *)v_null_s; return p->b; }
    case 27: { int *p = (int *)v_null_i; *p = 1; return 0; }
    case 28: {
        int *p = (int *)((char *)v_buf + 1);
        return *p;
    }
    /* Zero false-positive case: must exit 0 with empty stderr. */
    case 0: {
        unsigned int wrap = v_umax + v_uone;
        size_t off = (size_t)&((struct S *)0)->b;
        size_t sz = sizeof(*v_null_s);
        int ok_sh = v_one << v_sh30;
        unsigned int ok_ush = v_uone << v_sh31;
        int ok_z = v_zero << v_sh31;
        int ok_r = (v_one + 15) >> v_two;
        struct S s = { 3, 4 };
        struct S *sp = &s;
        int acc = s.a + sp->b;
        return (wrap == 0u && off == sizeof(int) && sz == sizeof(struct S)
                && ok_sh == (1 << 30) && ok_ush == (1u << 31)
                && ok_z == 0 && ok_r == 4 && acc == 7) ? 0 : 1;
    }
    default:
        return 2;
    }
}
"#;

    let ub_cases: &[(u32, &str)] = &[
        (1, "int add overflow"),
        (2, "int sub overflow"),
        (3, "int mul overflow"),
        (4, "int unary negate overflow"),
        (5, "long add overflow"),
        (6, "long sub overflow"),
        (7, "long mul overflow"),
        (8, "long unary negate overflow"),
        (9, "compound += overflow"),
        (10, "postfix ++ overflow"),
        (11, "prefix -- overflow"),
        (12, "signed div by zero"),
        (13, "signed rem by zero"),
        (14, "unsigned div by zero"),
        (15, "unsigned rem by zero"),
        (16, "INT_MIN / -1"),
        (17, "INT_MIN % -1"),
        (18, "LONG_MIN / -1"),
        (19, "shift left >= 32"),
        (20, "shift left negative"),
        (21, "shift right >= 32"),
        (22, "shift left negative lhs"),
        (23, "shift left into sign bit"),
        (24, "long shift left >= 64"),
        (25, "null pointer load *p"),
        (26, "null pointer member load p->b"),
        (27, "null pointer store *p = 1"),
        (28, "misaligned int pointer load"),
    ];

    for opt in ["0", "2"] {
        let p = TempProject::new(&format!("ubsan-o{opt}"));
        let bin = build_ubsan(&p, src, opt);

        let clean = run_ubsan(&bin, "0");
        let clean_stderr = String::from_utf8_lossy(&clean.stderr);
        assert_eq!(
            clean.status.code(),
            Some(0),
            "O{opt} clean case failed: code={:?}, stderr={clean_stderr}",
            clean.status.code()
        );
        assert!(
            clean_stderr.is_empty(),
            "O{opt} clean case produced unexpected stderr: {clean_stderr}"
        );

        let mut failures = Vec::new();
        for &(id, label) in ub_cases {
            let out = run_ubsan(&bin, &id.to_string());
            let stderr = String::from_utf8_lossy(&out.stderr);
            if out.status.success() || !stderr.contains("runtime error:") {
                failures.push(format!(
                    "O{opt} case {id} ({label}): code={:?}, stderr={stderr:?}",
                    out.status.code()
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "UBSan missed cases at -O{opt}:\n{}",
            failures.join("\n")
        );
    }
}
