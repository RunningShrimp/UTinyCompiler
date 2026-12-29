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
    build_ubsan_manifest(
        p,
        src,
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"]}"#,
        opt_level,
    )
}

fn build_ubsan_manifest(p: &TempProject, src: &str, manifest: &str, opt_level: &str) -> PathBuf {
    p.write("main.c", src);
    p.write("project.json", manifest);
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
struct SA { int x; char arr[8]; };
#pragma pack(push, 1)
struct P1 { char tag; int val; long wide; int arr[2]; };
#pragma pack(pop)
#pragma pack(push, 2)
struct P2 { char tag; int val; long wide; int arr[2]; };
#pragma pack(pop)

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
static volatile struct SA *v_null_sa = (struct SA *)0;
static volatile int *v_null_i = (int *)0;
_Alignas(8) static volatile unsigned char v_buf[64];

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
    case 29: { struct SA *p = (struct SA *)v_null_sa; return p->arr[0]; }
    case 30: { struct SA *p = (struct SA *)v_null_sa; p->arr[0] = 1; return 0; }
    case 31: {
        struct S src = { 1, 2 };
        struct S *dst = (struct S *)v_null_s;
        *dst = src;
        return 0;
    }
    case 32: {
        struct S dst = { 0, 0 };
        struct S *src = (struct S *)v_null_s;
        dst = *src;
        return dst.a;
    }
    case 33: {
        struct S *src = (struct S *)v_null_s;
        struct S dst = *src;
        return dst.a;
    }
    /* Zero false-positive case: must exit 0 with empty stderr. */
    case 0: {
        unsigned int wrap = v_umax + v_uone;
        size_t off = (size_t)&((struct S *)0)->b;
        uintptr_t arr_off = (uintptr_t)&((struct SA *)0)->arr[0];
        size_t sz = sizeof(*v_null_s);
        int ok_sh = v_one << v_sh30;
        unsigned int ok_ush = v_uone << v_sh31;
        int ok_z = v_zero << v_sh31;
        int ok_r = (v_one + 15) >> v_two;
        struct S s = { 3, 4 };
        struct S s2 = { 0, 0 };
        struct S *sp = &s;
        struct S *sp2 = &s2;
        *sp2 = *sp;
        struct S s3 = *sp;
        int acc = s.a + sp2->b + s3.a + s3.b;
        struct SA sa = { 7, { 5, 6, 0, 0, 0, 0, 0, 0 } };
        struct SA *sap = &sa;
        sap->arr[0] = 9;
        int sa_ok = (sap->arr[0] == 9 && sap->arr[1] == 6);
        struct P1 p1 = { 3, 77, 303L, { 11, 22 } };
        struct P1 *p1p = (struct P1 *)((char *)v_buf + 1);
        p1p->tag = 9;
        p1p->val = p1.val + 1;
        p1p->wide = p1.wide + 1L;
        p1p->arr[1] = 23;
        int p1_ok = (p1p->tag == 9 && p1p->val == 78 && p1p->wide == 304L && p1p->arr[1] == 23);
        struct P2 p2 = { 4, 88, 404L, { 33, 44 } };
        struct P2 *p2p = (struct P2 *)((char *)v_buf + 34);
        p2p->val = p2.val + 1;
        p2p->wide = p2.wide + 1L;
        p2p->arr[0] = 35;
        int p2_ok = (p2p->val == 89 && p2p->wide == 405L && p2p->arr[0] == 35);
        struct P2 *p2p_mis = (struct P2 *)((char *)v_buf + 32);
        p2p_mis->val = p2.val + 2;
        p2p_mis->wide = p2.wide + 2L;
        p2p_mis->arr[1] = 46;
        int p2_mis_ok = (((uintptr_t)&p2p_mis->val % 4u) == 2u
                && ((uintptr_t)&p2p_mis->wide % 8u) == 6u
                && p2p_mis->val == 90 && p2p_mis->wide == 406L && p2p_mis->arr[1] == 46);
        return (wrap == 0u && off == sizeof(int) && arr_off == offsetof(struct SA, arr)
                && sz == sizeof(struct S) && ok_sh == (1 << 30) && ok_ush == (1u << 31)
                && ok_z == 0 && ok_r == 4 && acc == 14
                && sa_ok && p1_ok && p2_ok && p2_mis_ok) ? 0 : 1;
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
        (29, "null pointer array member load p->arr[0]"),
        (30, "null pointer array member store p->arr[0] = 1"),
        (31, "null dst struct copy *dst = src"),
        (32, "null src struct copy dst = *src"),
        (33, "null src local struct copy init"),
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

// TEST-V2-W5-UBSAN-01 (P1-1): __attribute__((packed)) under gnu11 (so glibc
// sys/cdefs.h preserves __attribute__) must never trigger false-positive misalignment.
#[test]
fn test_v2_w5_ubsan_01_gnu11_packed_struct_no_false_positives() {
    let src = r#"
struct __attribute__((packed)) P { char tag; int val; long wide; int arr[2]; };
static unsigned char v_buf[64];

int main(void) {
    struct P pk = { 1, 42, 100L, { 11, 22 } };
    pk.val = 43;
    pk.wide = 101L;
    pk.arr[1] = 23;
    struct P *pkp = (struct P *)(v_buf + 1);
    pkp->tag = 2;
    pkp->val = 55;
    pkp->wide = 202L;
    pkp->arr[0] = 33;
    return (pk.val == 43 && pk.wide == 101L && pk.arr[1] == 23
            && pkp->tag == 2 && pkp->val == 55 && pkp->wide == 202L
            && pkp->arr[0] == 33) ? 0 : 1;
}
"#;
    let manifest = r#"{"language_profile":"c","std":"gnu11","target":"native","files":["main.c"]}"#;
    for opt in ["0", "2"] {
        let p = TempProject::new(&format!("ubsan-packed-o{opt}"));
        let bin = build_ubsan_manifest(&p, src, manifest, opt);
        let out = run_ubsan(&bin, "0");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "O{opt} packed struct failed: code={:?}, stderr={stderr}",
            out.status.code()
        );
        assert!(
            stderr.is_empty(),
            "O{opt} packed struct produced unexpected stderr: {stderr}"
        );
    }
}
