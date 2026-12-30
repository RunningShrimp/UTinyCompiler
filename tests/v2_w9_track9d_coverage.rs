//! Wave 9 Track 9D (`TEST-V2-W9-9D-*`):
//! - `TEST-V2-W9-9D-BITFIELD-FLOAT-01`: uncast float/double/long-double
//!   bitfield global initializers match `clang-18`, and non-finite values fail
//!   closed with `E-C-INIT`.
//! - `TEST-V2-W9-9D-COV-*`: genuine behavioral & error-path coverage tests.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w9d-{tag}-{}-{}",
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

fn check_c(tag: &str, std_ver: &str, code: &str) -> (bool, Vec<String>) {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let chk = Session::new().check(&input);
    let diags = chk
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect();
    (chk.ok, diags)
}

fn build_and_run_c(tag: &str, std_ver: &str, code: &str) -> String {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let exe = dir.path("app");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|err| panic!("{tag}: in-process build failed: {:?}", err.diagnostics));
    let run = Command::new(&exe).output().expect("run compiled binary");
    assert!(
        run.status.success(),
        "{tag}: run failed {:?}\nstderr:\n{}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

fn build_and_run_clang(tag: &str, std_flag: &str, code: &str) -> String {
    let dir = TempDir::new(tag);
    let src = dir.write("main.c", code);
    let exe = dir.path("ref");
    let build = Command::new("clang-18")
        .args([std_flag])
        .arg(&src)
        .args(["-o"])
        .arg(&exe)
        .output()
        .expect("spawn clang-18");
    assert!(
        build.status.success(),
        "{tag}: clang-18 failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run ref binary");
    assert!(run.status.success(), "{tag}: ref run failed");
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

// TEST-V2-W9-9D-BITFIELD-FLOAT-01
#[test]
fn test_v2_w9_9d_bitfield_float_global_init() {
    let code = r#"
#include <stdio.h>
struct B1 { unsigned a : 3; } b1 = { 1.5 };
struct B2 { unsigned a : 3; } b2 = { 1.5f };
struct B3 { int a : 3; } b3 = { -1.5 };
struct B4 { unsigned a : 3; } b4 = { 2.9 };
struct B5 { _Bool a : 1; } b5 = { 0.5 };
struct B6 { unsigned a : 3; } b6 = { 1.5L };
struct B7 { unsigned a : 3; unsigned b : 3; } b7 = { 1.5, 2.75 };
int main(void) {
    unsigned char *raw = (unsigned char *)&b1;
    printf("b1=%u raw=%u b2=%u b3=%d b4=%u b5=%u b6=%u b7=%u,%u\n",
           b1.a, raw[0], b2.a, b3.a, b4.a, b5.a, b6.a, b7.a, b7.b);
    return 0;
}
"#;
    let ref_out = build_and_run_clang("bf-float-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("bf-float-utiny", "gnu11", code);
    assert_eq!(
        utiny_out, ref_out,
        "bitfield float init mismatch vs clang-18"
    );

    let (ok, diags) = check_c(
        "bf-float-inf",
        "gnu11",
        "struct B { unsigned a : 3; } b = { 1e308 * 10.0 };\nint main(void) { return b.a; }\n",
    );
    assert!(
        !ok && diags.iter().any(|d| d.contains("E-C-INIT")),
        "expected E-C-INIT for non-finite bitfield float init, got ok={ok} diags={diags:?}"
    );
}

// TEST-V2-W9-9D-COV-C-BUILTINS-01
#[test]
fn test_v2_w9_9d_cov_c_builtins_long_double_and_atomics() {
    let code = r#"
#include <stdio.h>
#include <math.h>
#include <stdint.h>

int main(void) {
    long double pos_inf_l = 1.0L / 0.0L;
    long double neg_inf_l = -1.0L / 0.0L;
    long double nan_l = 0.0L / 0.0L;
    long double vals[] = { 0.0L, -0.0L, 1.5L, -2.5L, pos_inf_l, neg_inf_l, nan_l };
    for (int i = 0; i < 7; i++) {
        printf("[%d] isinf=%d sgn=%d fin=%d sb=%d\n",
               i,
               __builtin_isinf(vals[i]),
               __builtin_isinf_sign(vals[i]),
               __builtin_isfinite(vals[i]),
               __builtin_signbit(vals[i]));
    }
    volatile float zf = 0.0f;
    float neg_inf_f = -1.0f / zf;
    float nan_f = zf / zf;
    float fvals[] = { 0.0f, -0.0f, 1.5f, neg_inf_f, nan_f };
    for (int i = 0; i < 5; i++) {
        printf("f[%d] isinf=%d fin=%d sb=%d\n",
               i,
               __builtin_isinf(fvals[i]),
               __builtin_isfinite(fvals[i]),
               __builtin_signbit(fvals[i]));
    }
    unsigned int uo1 = 0, uo2 = 0, uo3 = 0, uo4 = 0;
    int ov_mul1 = __builtin_mul_overflow(0x10000u, 0x10000u, &uo1);
    int ov_mul2 = __builtin_mul_overflow(0u, 0xffffffffu, &uo2);
    int ov_add = __builtin_add_overflow(0xffffffffu, 1u, &uo3);
    int ov_sub = __builtin_sub_overflow(0u, 1u, &uo4);
    printf("ov=%d:%u,%d:%u,%d:%u,%d:%u\n", ov_mul1, uo1, ov_mul2, uo2, ov_add, uo3, ov_sub, uo4);

    int x = 10;
    int a1 = __atomic_add_fetch(&x, 5, __ATOMIC_SEQ_CST);
    int a2 = __atomic_sub_fetch(&x, 3, __ATOMIC_SEQ_CST);
    int a3 = __atomic_and_fetch(&x, 0x0e, __ATOMIC_SEQ_CST);
    int a4 = __atomic_or_fetch(&x, 0x01, __ATOMIC_SEQ_CST);
    int a5 = __atomic_xor_fetch(&x, 0x05, __ATOMIC_SEQ_CST);
    int a6 = __atomic_exchange_n(&x, 42, __ATOMIC_SEQ_CST);
    printf("at=%d,%d,%d,%d,%d,%d,%d\n", a1, a2, a3, a4, a5, a6, x);

    int tc1 = __builtin_types_compatible_p(int, int);
    int tc2 = __builtin_types_compatible_p(int, long);
    double d = 3.25;
    int n = 7;
    printf("tc=%d,%d im=%g,%d\n", tc1, tc2, __imag__ d, __imag__ n);
    return 0;
}
"#;
    let ref_out = build_and_run_clang("c-builtins-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("c-builtins-utiny", "gnu11", code);
    assert_eq!(utiny_out, ref_out, "builtins mismatch vs clang-18");
}

// TEST-V2-W9-9D-COV-C-OPS-01
#[test]
fn test_v2_w9_9d_cov_c_ops_complex_vla_and_rvalue_member() {
    let code = r#"
#include <stdio.h>
#include <stddef.h>

struct Pair { int a; int b; };
static struct Pair make_pair(int x) {
    struct Pair p = { x, x + 7 };
    return p;
}

struct WrapCF { _Complex float v; };
struct WrapCD { _Complex double v; };
struct WrapCLD { _Complex long double v; };

static struct WrapCF pass_cf(struct WrapCF w) {
    w.v += 1.0f + 2.0fi;
    return w;
}
static struct WrapCD pass_cd(struct WrapCD w) {
    w.v += 1.0 + 2.0i;
    return w;
}
static struct WrapCLD pass_cld(struct WrapCLD w) {
    w.v += 1.0L + 2.0Li;
    return w;
}

static int vla_ptr_ops(int n) {
    int buf[3][8];
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < n; j++)
            buf[i][j] = i * 10 + j;
    int (*p)[n] = (int (*)[n])buf;
    int v0 = (*p)[1];
    p++;
    int v1 = (*p)[2];
    int (*q)[n] = p + 1;
    int v2 = (*q)[0];
    q--;
    int (*r)[n] = q - 1;
    int v3 = (*r)[0];
    return v0 + v1 + v2 + v3;
}

int main(void) {
    _Complex float cf1 = 1.5f + 2.0fi, cf2 = 1.5f + 2.0fi, cf3 = 1.5f + 3.0fi;
    _Complex double cd1 = 2.0 - 4.0i, cd2 = 2.0 - 4.0i, cd3 = 3.0 - 4.0i;
    printf("ceq=%d,%d,%d,%d\n", cf1 == cf2, cf1 != cf3, cd1 == cd2, cd1 != cd3);

    struct WrapCF wcf = pass_cf((struct WrapCF){ cf1 });
    struct WrapCD wcd = pass_cd((struct WrapCD){ cd1 });
    struct WrapCLD wcld = pass_cld((struct WrapCLD){ 1.0L + 0.5Li });
    printf("w=%.1f,%.1f %.1f,%.1f %.1Lf,%.1Lf\n",
           __real__ wcf.v, __imag__ wcf.v,
           __real__ wcd.v, __imag__ wcd.v,
           __real__ wcld.v, __imag__ wcld.v);

    float f = 1.5f;
    double d = 2.5;
    long double ld = 3.5L;
    float f1 = f++;
    float f2 = ++f;
    double d1 = d--;
    double d2 = --d;
    long double ld1 = ld++;
    long double ld2 = --ld;
    printf("inc=%.1f,%.1f,%.1f,%.1f,%.1Lf,%.1Lf\n", f1, f2, d1, d2, ld1, ld2);

    printf("vla=%d rvm=%d\n", vla_ptr_ops(4), make_pair(5).b);
    return 0;
}
"#;
    let ref_out = build_and_run_clang("c-ops-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("c-ops-utiny", "gnu11", code);
    assert_eq!(
        utiny_out, ref_out,
        "complex/vla/lvalue ops mismatch vs clang-18"
    );
}

// TEST-V2-W9-9D-COV-C-LABELS-DEAD-DECL-01
#[test]
fn test_v2_w9_9d_cov_c_labels_dead_decls_and_global_init() {
    let code = r#"
#include <stdio.h>
#include <stddef.h>

static int arr[5] = { 10, 20, 30, 40, 50 };
struct PtrDiffUnion {
    union {
        ptrdiff_t diff;
        unsigned char pad[16];
    } u;
};
struct PtrDiffUnion pdu = { { (const char *)&arr[4] - (const char *)&arr[1] } };

struct WithFam {
    int tag;
    char bytes[];
};
struct InnerShort {
    int x;
    union {
        int i;
        double d;
    } u;
};
struct InnerShort arr_short[2] = { { 1, { 2 } }, { 3, { .d = 4.5 } } };
struct LongDoubleUnion {
    union {
        long double ld;
        unsigned char raw[16];
    } u;
} ldu = { { 2.5L } };

static int helper_fn(int x) { return x * 3; }
struct FnPtrWrap {
    int (*fp)(int);
    ptrdiff_t delta;
} fpw = { helper_fn, (const char *)&arr[3] - (const char *)&arr[0] };

struct FlatPair {
    struct InnerShort a;
    int b;
};
struct FlatPair fp_elided = { 7, 8, 9 };

static int switch_stmt_expr(int x) {
    int res = 0;
    ({
        switch (x) {
        case 1:
            res = 100;
            break;
        default:
            res = 42;
        }
    });
    return res;
}

static int dead_decl_jump(int mode) {
    int out = 0;
    if (mode == 0) {
        goto target_lbl;
        int dead_a = 99;
        static int dead_s = 11;
    target_lbl:
        dead_a = 5;
        out = dead_a + dead_s;
    }
    for (int i = ({ int k = 1; k; }); i < 2; i++) {
        out += i;
    }
    return out;
}

static int asm_rvalue_mem(int a) {
    int out = 0;
    __asm__("movl %1, %0" : "=r"(out) : "r"(a + 3));
    return out;
}

int main(void) {
    printf("pdu=%td as=%d,%d,%g ld=%.1Lf fp=%d,%td flat=%d,%d,%d\n",
           pdu.u.diff,
           arr_short[0].x, arr_short[0].u.i, arr_short[1].u.d,
           ldu.u.ld,
           fpw.fp(4), fpw.delta,
           fp_elided.a.x, fp_elided.a.u.i, fp_elided.b);
    printf("sw=%d dd=%d asm=%d\n",
           switch_stmt_expr(2),
           dead_decl_jump(0),
           asm_rvalue_mem(12));
    return 0;
}
"#;
    let ref_out = build_and_run_clang("c-lbl-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("c-lbl-utiny", "gnu11", code);
    assert_eq!(
        utiny_out, ref_out,
        "labels/dead-decl/global-init mismatch vs clang-18"
    );
}

// TEST-V2-W9-9D-COV-PREPROC-01
#[test]
fn test_v2_w9_9d_cov_preproc_cli_macros_and_arg_errors() {
    let dir = TempDir::new("pp-cli");
    dir.write(
        "main.c",
        r#"
#include <stdio.h>
int main(void) {
    printf("%d %d %d %d\n",
           NOARG(),
           ADD(2, 5),
           SUM2(10, 20),
           GNUV(3, 4));
    return 0;
}
"#,
    );
    let manifest = dir.write(
        "project.json",
        r#"{
            "language_profile": "c11-native/0.5",
            "target": "native",
            "std": "gnu11",
            "files": ["main.c"],
            "stdlib": true,
            "defines": {
                "NOARG()": "42",
                "ADD(a, b)": "((a) + (b))",
                "SUM2(x, ...)": "((x) + (__VA_ARGS__))",
                "GNUV(x, args...)": "((x) * (args))"
            }
        }"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let exe = dir.path("app");
    Session::new()
        .build_native_artifact(&input, &exe, &NativeBuildRequest::default())
        .unwrap_or_else(|err| panic!("cli macro build failed: {:?}", err.diagnostics));
    let run = Command::new(&exe).output().expect("run app");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42 7 30 12\n");

    let (ok_var, diags_var) = check_c(
        "pp-var-few",
        "gnu11",
        "#define V(a, b, ...) ((a) + (b))\nint main(void) { return V(1); }\n",
    );
    assert!(
        !ok_var && diags_var.iter().any(|d| d.contains("E-C-PREPROC")),
        "expected E-C-PREPROC for too few variadic args, got ok={ok_var} diags={diags_var:?}"
    );

    let (ok_fn, diags_fn) = check_c(
        "pp-fn-wrong",
        "gnu11",
        "#define F(a, b) ((a) + (b))\nint main(void) { return F(1); }\n",
    );
    assert!(
        !ok_fn && diags_fn.iter().any(|d| d.contains("E-C-PREPROC")),
        "expected E-C-PREPROC for wrong arg count, got ok={ok_fn} diags={diags_fn:?}"
    );
}

// TEST-V2-W9-9D-COV-DRIVER-MANIFEST-01
#[test]
fn test_v2_w9_9d_cov_driver_v2_manifest_errors_and_abi_dump() {
    let cases = [
        (
            "missing-triple",
            r#"{"schema_version":2,"language_profile":"c","target":"native","files":["main.c"]}"#,
            "E-PROJECT-MANIFEST",
        ),
        (
            "bad-triple",
            r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"mips64-unknown-linux-gnu","files":["main.c"]}"#,
            "E-ABI-TARGET-UNSUPPORTED",
        ),
        (
            "bad-discovery",
            r#"{"schema_version":2,"language_profile":"rust","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"cargo_toml"}"#,
            "E-PROJECT-MANIFEST",
        ),
        (
            "empty-v2",
            r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu"}"#,
            "E-PROJECT-EMPTY-MANIFEST",
        ),
        (
            "dup-mod-id",
            r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu","modules":[{"id":"a","files":["main.c"]},{"id":"a","files":["main.c"]}]}"#,
            "E-PROJECT-MODULE-DUP",
        ),
        (
            "empty-mod-files",
            r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu","modules":[{"id":"a","files":[]}]}"#,
            "E-PROJECT-EMPTY-MANIFEST",
        ),
        (
            "bad-entry-mod",
            r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu","entry_module":"missing","modules":[{"id":"a","files":["main.c"]}]}"#,
            "E-PROJECT-MANIFEST",
        ),
        (
            "bad-abi-id",
            r#"{"schema_version":2,"abi":"utiny.abi.v99","language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu","files":["main.c"]}"#,
            "E-ABI-VERSION-MISSING",
        ),
        (
            "disc-with-modules",
            r#"{"schema_version":2,"language_profile":"go","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"go_mod","modules":[{"id":"a","files":["main.go"]}]}"#,
            "E-PROJECT-MANIFEST",
        ),
        (
            "disc-with-files",
            r#"{"schema_version":2,"language_profile":"go","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"go_mod","files":["main.go"]}"#,
            "E-PROJECT-MANIFEST",
        ),
    ];
    for (tag, json_body, want_code) in cases {
        let dir = TempDir::new(tag);
        dir.write("main.c", "int main(void) { return 0; }\n");
        let manifest = dir.write("project.json", json_body);
        let err = ProjectInput::from_manifest_file(manifest)
            .expect_err(&format!("{tag} should reject invalid manifest"));
        assert!(
            err.code.starts_with(want_code),
            "{tag}: expected code starting with {want_code}, got {} ({})",
            err.code,
            err.message
        );
    }

    // go_mod discovery profile mismatch.
    let gdir = TempDir::new("gomod-mismatch");
    gdir.write("go.mod", "module example.com/demo\n\ngo 1.22\n");
    gdir.write("main.go", "package main\nfunc main() {}\n");
    let gman = gdir.write(
        "project.json",
        r#"{"schema_version":2,"language_profile":"c","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"go_mod"}"#,
    );
    let gerr = ProjectInput::from_manifest_file(gman).expect_err("profile mismatch must fail");
    assert_eq!(gerr.code, "E-PROJECT-MANIFEST");

    // ABI manifest export covering global, f80, and variadic fn pointer param.
    let adir = TempDir::new("abi-dump");
    adir.write(
        "lib.c",
        r#"
int exported_counter = 7;
long double scale_f80(long double x, void (*cb)(int, ...)) {
    cb(1, x);
    return x + 1.0L;
}
"#,
    );
    let aman = adir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["lib.c"],"stdlib":false}"#,
    );
    let ainput = ProjectInput::from_manifest_file(aman).expect("load abi manifest project");
    let dump = Session::new()
        .abi_manifest(&ainput)
        .expect("abi manifest dump");
    assert!(dump.contains("exported_counter"), "missing global:\n{dump}");
    assert!(dump.contains("f80"), "missing f80:\n{dump}");
    assert!(dump.contains("scale_f80"), "missing scale_f80:\n{dump}");
}

// TEST-V2-W9-9D-COV-INCREMENTAL-HDR-01
#[test]
fn test_v2_w9_9d_cov_incremental_header_invalidation_preserves_warnings() {
    let dir = TempDir::new("inc-hdr");
    let cache_dir = dir.path("cache");
    let hdr = dir.write("inc/val.h", "#define VAL 11\n");
    dir.write(
        "main.c",
        r#"
#include "val.h"
int main(void) {
    int unused_local = 3;
    return VAL;
}
"#,
    );
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["main.c"],"include_dirs":["inc"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let sess = Session::with_cache_dir(cache_dir);
    let r1 = sess.check(&input);
    assert!(r1.ok, "first check failed: {:?}", r1.diagnostics);

    // Warm hit without changes.
    let r2 = sess.check(&input);
    assert!(r2.ok, "second check failed: {:?}", r2.diagnostics);
    assert_eq!(r1.diagnostics.len(), r2.diagnostics.len());

    // Mutate included header only without changing manifest/main.c text.
    fs::write(&hdr, "#define VAL 29\n").expect("update header");
    let r3 = sess.check(&input);
    assert!(r3.ok, "third check failed: {:?}", r3.diagnostics);
    assert_eq!(r1.diagnostics.len(), r3.diagnostics.len());
}

// TEST-V2-W9-9D-COV-BRIDGES-PY-GO-01
#[test]
fn test_v2_w9_9d_cov_python_math_builtins_and_go_errors() {
    let pdir = TempDir::new("py-math");
    pdir.write(
        "calc.py",
        r#"
import math

def compute(x: float, y: int) -> float:
    a: float = math.sqrt(math.fabs(x))
    b: float = math.sin(0.0) + math.cos(0.0)
    c: int = math.floor(2.9) + math.ceil(1.1)
    d: float = pow(2.0, -1)
    e: float = float(abs(-y))
    f: int = int(bool(y))
    g: float = min(a, d) + max(b, e)
    h: float = g if (not (y == 0)) else 0.0
    return h + float(c + f)
"#,
    );
    let pman = pdir.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"native","files":["calc.py"]}"#,
    );
    let pinput = ProjectInput::from_manifest_file(pman).expect("load python manifest");
    let pchk = Session::new().check(&pinput);
    assert!(pchk.ok, "python check failed: {:?}", pchk.diagnostics);

    // Go bridge compile error path + unsupported emit kind.
    let gdir = TempDir::new("go-err");
    gdir.write("go.mod", "module example.com/broken\n\ngo 1.22\n");
    gdir.write(
        "broken.go",
        "package main\nfunc main() { var x int = \"oops\"; _ = x }\n",
    );
    let ginput = ProjectInput::from_go_mod_root(gdir.0.clone()).expect("discover broken go");
    let gchk = Session::new().check(&ginput);
    assert!(!gchk.ok, "broken go code must fail check");

    let gok = TempDir::new("go-emit-err");
    gok.write("go.mod", "module example.com/ok\n\ngo 1.22\n");
    gok.write("main.go", "package main\nfunc main() {}\n");
    let gok_man = gok.write(
        "project.json",
        r#"{"schema_version":2,"language_profile":"go","target":"native","target_triple":"x86_64-unknown-linux-gnu","discovery":"go_mod"}"#,
    );
    let gok_input = ProjectInput::from_manifest_file(gok_man).expect("load go manifest");
    let out_ll = gok.path("out.ll");
    let emit_err = Session::new()
        .build_native_artifact(
            &gok_input,
            &out_ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("go llvm-ir emit must fail");
    assert!(
        emit_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-EMIT-UNSUPPORTED"),
        "expected E-NATIVE-EMIT-UNSUPPORTED, got: {:?}",
        emit_err.diagnostics
    );

    // Unsupported Go target triple error path (`E-ABI-TARGET-UNSUPPORTED`).
    let triple_err = Session::new()
        .build_native_artifact(
            &gok_input,
            &gok.path("wasm_out.o"),
            &NativeBuildRequest {
                emit: EmitKind::Object,
                target_triple: Some("wasm32-unknown-unknown".to_owned()),
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("go unsupported target triple must fail");
    assert!(
        triple_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED"),
        "expected E-ABI-TARGET-UNSUPPORTED for wasm32 Go target, got: {:?}",
        triple_err.diagnostics
    );

    // Unsupported Object build kind error path.
    let obj_err = Session::new()
        .build_native_artifact(
            &gok_input,
            &gok.path("out.o"),
            &NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("go object emit must fail");
    assert!(
        obj_err
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-EMIT-UNSUPPORTED")
    );
}

// TEST-V2-W9-9D-COV-DRIVER-LTO-01
#[test]
fn test_v2_w9_9d_cov_driver_lto_and_check_manifest() {
    let dir = TempDir::new("lto-check");
    dir.write(
        "lib.c",
        "int add_one(int x) { return x + 1; }\nint main(void) { return add_one(4) - 5; }\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["lib.c"],"stdlib":false}"#,
    );
    let sess = Session::new();
    let snap_id = sess.check_manifest(&manifest).expect("check_manifest ok");
    assert!(!snap_id.is_empty());

    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    for (emit, out_name) in [
        (EmitKind::Object, "lib.o"),
        (EmitKind::StaticLib, "libdemo.a"),
        (EmitKind::SharedLib, "libdemo.so"),
        (EmitKind::Executable, "demo_lto"),
    ] {
        let out_path = dir.path(out_name);
        sess.build_native_artifact(
            &input,
            &out_path,
            &NativeBuildRequest {
                emit,
                lto: true,
                opt_level: 1,
                ..NativeBuildRequest::default()
            },
        )
        .unwrap_or_else(|e| panic!("lto emit {out_name} failed: {:?}", e.diagnostics));
        assert!(out_path.exists(), "{out_name} missing");
    }

    // abi_manifest rejects legacy go1/0.2 profile where supports_workspace_manifest=false.
    let ldir = TempDir::new("legacy-abi");
    ldir.write("main.go", "package main\nfunc main() {}\n");
    let lman = ldir.write(
        "project.json",
        r#"{"language_profile":"go1/0.2","target":"native","files":["main.go"]}"#,
    );
    let linput = ProjectInput::from_manifest_file(lman).expect("load legacy go manifest");
    assert!(sess.abi_manifest(&linput).is_err());
}

// TEST-V2-W9-9D-COV-PY-LOWER-01
#[test]
fn test_v2_w9_9d_cov_python_aot_lower_and_errors() {
    let sess = Session::new();

    // Valid AOT module exercising math.*, abs(float/int), pow(x, -1), min/max, not, bool/int/float, IfExp.
    let dir = TempDir::new("py-aot-ir");
    dir.write(
        "calc.py",
        r#"
import math

def helper(v: float) -> float:
    return abs(v) + math.fabs(v)

def compute(x: float, y: int) -> float:
    a: float = math.sqrt(helper(x))
    b: float = math.sin(0.0) + math.cos(0.0)
    c: int = math.floor(2.9) + math.ceil(1.1)
    d: float = pow(2.0, -1)
    e: float = float(abs(-y))
    f: int = int(bool(y))
    g: float = min(a, d) + max(b, e)
    h: float = (g if (not (y == 0)) else 0.0) if (y > -10 and y < 10) else 1.0
    return h + float(c + f)

def main() -> int:
    r: float = compute(4.0, 2)
    return 0 if r > 0.0 else 1
"#,
    );
    let man = dir.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"native","files":["calc.py"]}"#,
    );
    let input = ProjectInput::from_manifest_file(man).expect("load py-aot manifest");
    let exe = dir.path("py_calc");
    sess.build_native_artifact(&input, &exe, &NativeBuildRequest::default())
        .unwrap_or_else(|e| panic!("python AOT exe build failed: {:?}", e.diagnostics));
    let run = Command::new(&exe).output().expect("run py_calc");
    assert!(run.status.success(), "py_calc exited {:?}", run.status);

    // Non-strict LlvmIr on pure dynamic script (no typed def): emits minimal verified module or fails with E-PY-AOT-UNSUPPORTED.
    let ddir = TempDir::new("py-dyn-ll");
    ddir.write("dyn.py", "x = 1 + 2\n");
    let dman = ddir.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"native","files":["dyn.py"]}"#,
    );
    let dinput = ProjectInput::from_manifest_file(dman).expect("load py-dyn manifest");
    let dyn_ll = ddir.path("dyn.ll");
    match sess.build_native_artifact(
        &dinput,
        &dyn_ll,
        &NativeBuildRequest {
            emit: EmitKind::LlvmIr,
            ..NativeBuildRequest::default()
        },
    ) {
        Ok(_) => {
            let ir = fs::read_to_string(&dyn_ll).expect("read dyn.ll");
            assert!(
                ir.contains("target triple"),
                "expected valid minimal LLVM IR module, got:\n{ir}"
            );
        }
        Err(err) => {
            assert!(
                err.diagnostics
                    .iter()
                    .any(|d| d.code == "E-PY-AOT-UNSUPPORTED" || d.code == "E-PY-ABI-UNSUPPORTED"),
                "unexpected dynamic Python LlvmIr error: {:?}",
                err.diagnostics
            );
        }
    }

    // Strict AOT error paths: reserved prefix, duplicate def, top-level stmt, empty SharedLib.
    let err_cases = [
        (
            "py-reserved",
            "def __utiny_py_bad(x: int) -> int:\n    return x\n",
            EmitKind::StaticLib,
            "E-PY-ABI-UNSUPPORTED",
        ),
        (
            "py-dup",
            "def f(x: int) -> int:\n    return x\ndef f(x: int) -> int:\n    return x + 1\n",
            EmitKind::StaticLib,
            "E-PY-AOT-UNSUPPORTED",
        ),
        (
            "py-top-stmt",
            "X = 1\ndef f(x: int) -> int:\n    return x\n",
            EmitKind::StaticLib,
            "E-PY-AOT-UNSUPPORTED",
        ),
        (
            "py-empty-so",
            "pass\n",
            EmitKind::SharedLib,
            "E-PY-ABI-UNSUPPORTED",
        ),
    ];
    for (tag, src, emit, want_code) in err_cases {
        let ed = TempDir::new(tag);
        ed.write("m.py", src);
        let eman = ed.write(
            "project.json",
            r#"{"language_profile":"py3/0.1","target":"native","files":["m.py"]}"#,
        );
        let einp = ProjectInput::from_manifest_file(eman).expect("load py err manifest");
        let err = sess
            .build_native_artifact(
                &einp,
                &ed.path("out"),
                &NativeBuildRequest {
                    emit,
                    ..NativeBuildRequest::default()
                },
            )
            .expect_err(&format!("{tag} should fail"));
        assert!(
            err.diagnostics.iter().any(|d| d.code == want_code),
            "{tag}: expected {want_code}, got {:?}",
            err.diagnostics
        );
    }
}

// TEST-V2-W9-9D-COV-PREPROC-DYN-01
#[test]
fn test_v2_w9_9d_cov_preproc_dynamic_macros_and_errors() {
    let code = r#"
#include <stdio.h>
int main(void) {
    const char *bf = __BASE_FILE__;
    const char *dt = __DATE__;
    const char *tm = __TIME__;
    int il = __INCLUDE_LEVEL__;
    int c0 = __COUNTER__;
    int c1 = __COUNTER__;
    printf("%d %d %d %d %d\n", bf[0] != 0, dt[0] != 0, tm[0] != 0, il, c1 - c0);
    return 0;
}
"#;
    let out = build_and_run_c("pp-dyn", "gnu11", code);
    assert_eq!(out, "1 1 1 0 1\n");

    let (ok_p, diags_p) = check_c("pp-pragma-eof", "gnu11", "_Pragma(\"once\"\n");
    assert!(
        !ok_p && diags_p.iter().any(|d| d.contains("E-C-PREPROC")),
        "expected E-C-PREPROC for unterminated _Pragma, got {diags_p:?}"
    );

    // Multi-argument nested macro expansion sanity check (DoS limit is tested in v2_w10_track10a).
    let (ok_rec, diags_rec) = check_c(
        "pp-expand-chain",
        "gnu11",
        "#define A(x) B(x, x)\n#define B(x, y) C(x, y)\n#define C(x, y) ((x) + (y))\nint main(void) { return A(3); }\n",
    );
    assert!(
        ok_rec,
        "nested multi-arg macro expansion must succeed: {diags_rec:?}"
    );
}

// TEST-V2-W9-9D-COV-C-COMPLEX-GLOBAL-01
#[test]
fn test_v2_w9_9d_cov_c_complex_abi_and_global_byte_fallbacks() {
    let code = r#"
#include <stdio.h>
#include <stddef.h>

struct MixCF { int tag; _Complex float z; };
struct MixCD { int tag; _Complex double z; };
struct MixCLD { _Complex long double z; };

struct MixCF fn_mix_cf(struct MixCF m) {
    m.tag += 1;
    m.z += 1.0f + 0.5fi;
    return m;
}
struct MixCD fn_mix_cd(struct MixCD m) {
    m.tag += 2;
    m.z += 2.0 + 1.0i;
    return m;
}
struct MixCLD fn_mix_cld(struct MixCLD m) {
    m.z += 1.5L + 0.25Li;
    return m;
}

static int g_arr[6] = { 1, 2, 3, 4, 5, 6 };
union LDOverlap {
    long double ld;
    unsigned char b[16];
};
union LDOverlap g_ldo = { .ld = 3.5L, .b = { [15] = 0x55 } };
struct RelocDiff {
    union {
        const int *p;
        ptrdiff_t d;
    } u;
};
struct RelocDiff g_rd = { { .p = &g_arr[2] }, };
struct RelocDiff g_rd2 = { { .d = (const char *)&g_arr[5] - (const char *)&g_arr[1] } };
struct RelocDiff g_rd_ov = { { .p = &g_arr[0], .d = (const char *)&g_arr[4] - (const char *)&g_arr[1] } };

int main(void) {
    struct MixCF a = fn_mix_cf((struct MixCF){ 1, 2.0f + 1.5fi });
    struct MixCD b = fn_mix_cd((struct MixCD){ 2, 3.0 + 2.5i });
    struct MixCLD c = fn_mix_cld((struct MixCLD){ 0.5L + 0.75Li });
    printf("cf=%d,%.1f,%.1f cd=%d,%.1f,%.1f cld=%.1Lf,%.1Lf\n",
           a.tag, __real__ a.z, __imag__ a.z,
           b.tag, __real__ b.z, __imag__ b.z,
           __real__ c.z, __imag__ c.z);
    printf("ldo=%u rd=%d,%td,%td\n", g_ldo.b[15], *g_rd.u.p, g_rd2.u.d, g_rd_ov.u.d);
    return 0;
}
"#;
    let ref_out = build_and_run_clang("c-cmplx-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("c-cmplx-utiny", "gnu11", code);
    assert_eq!(
        utiny_out, ref_out,
        "complex struct ABI / global byte fallback mismatch"
    );
}

// TEST-V2-W9-9D-COV-DRIVER-EDGE-01
#[test]
fn test_v2_w9_9d_cov_driver_safety_write_and_manifest_edges() {
    let dir = TempDir::new("drv-edge");
    dir.write("main.c", "int main(void) { return 0; }\n");
    let man = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["main.c"],"stdlib":false}"#,
    );
    let inp = ProjectInput::from_manifest_file(man).expect("load manifest");

    // --safety-checks off under --deny-warnings aborts with W-NATIVE-SAFETY-DISABLED error.
    let deny_sess = Session::new().with_deny_warnings(true);
    let err = deny_sess
        .build_native_artifact(
            &inp,
            &dir.path("blocked"),
            &NativeBuildRequest {
                safety_checks: false,
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("safety-checks off must fail under deny-warnings");
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code == "W-NATIVE-SAFETY-DISABLED" && d.severity == "error")
    );
    assert!(!dir.path("blocked").exists());

    // Publishing artifact under a regular file path triggers E-NATIVE-WRITE.
    let file_as_dir = dir.write("not_a_dir", "blocking");
    let werr = Session::new()
        .build_native_artifact(
            &inp,
            &file_as_dir.join("out.ll"),
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                ..NativeBuildRequest::default()
            },
        )
        .expect_err("write under regular file must fail");
    assert!(
        werr.diagnostics.iter().any(|d| d.code == "E-NATIVE-WRITE"),
        "expected E-NATIVE-WRITE, got {:?}",
        werr.diagnostics
    );
}

// TEST-V2-W9-9D-COV-C-CONST-EVAL-PP-01
#[test]
fn test_v2_w9_9d_cov_c_const_eval_and_preproc_directive_errors() {
    let code = r#"
#include <stdio.h>
#include <stddef.h>

_Static_assert(__builtin_ctzl(16UL) == 4, "ctzl");
_Static_assert(__builtin_ctzll(32ULL) == 5, "ctzll");
_Static_assert(__builtin_ffs(0) == 0, "ffs0");
_Static_assert(__builtin_ffs(8) == 4, "ffs8");
_Static_assert(__builtin_ffsl(0UL) == 0, "ffsl0");
_Static_assert(__builtin_ffsl(16UL) == 5, "ffsl16");
_Static_assert(__builtin_ffsll(64ULL) == 7, "ffsll64");
_Static_assert(((-1) >> 40) == -1, "sar_ovf_neg");
_Static_assert((1 >> 40) == 0, "sar_ovf_pos");
_Static_assert(((-8) >> 1) == -4, "sar_neg");
_Static_assert((16U >> 2) == 4U, "shr_u");
_Static_assert(sizeof(u"a\xffb") > 0, "u16_invalid_utf8");
_Static_assert(sizeof(L"a\xffb") > 0, "wide_invalid_utf8");

int main(void) {
    printf("%zu %zu\n", sizeof(u"a\xffb"), sizeof(L"a\xffb"));
    return 0;
}
"#;
    let ref_out = build_and_run_clang("c-ce-ref", "-std=gnu11", code);
    let utiny_out = build_and_run_c("c-ce-utiny", "gnu11", code);
    assert_eq!(utiny_out, ref_out, "const_eval sizing mismatch vs clang-18");

    for (tag, bad_src) in [
        ("pp-def-nonident", "#define 123 1\nint x;\n"),
        ("pp-def-badparam", "#define BAD(123) 1\nint x;\n"),
        ("pp-def-unterm", "#define UNTERM(a, b\nint x;\n"),
    ] {
        let (ok, diags) = check_c(tag, "gnu11", bad_src);
        assert!(
            !ok && diags.iter().any(|d| d.contains("E-C-PREPROC")),
            "{tag}: expected E-C-PREPROC, got ok={ok} diags={diags:?}"
        );
    }
}

// TEST-V2-W9-9D-COV-PY-STRICT-AOT-01
#[test]
fn test_v2_w9_9d_cov_python_strict_aot_math_and_infer() {
    let dir = TempDir::new("py-strict-aot");
    dir.write(
        "math_ops.py",
        r#"
import math

def f_abs(v: float) -> float:
    return abs(v) + math.fabs(v)

def f_logic(y: int, x: float) -> float:
    a: float = math.sqrt(f_abs(x))
    b: float = math.sin(0.0) + math.cos(0.0)
    c: int = math.floor(2.9) + math.ceil(1.1)
    d: float = pow(2.0, -1)
    e: int = abs(-y)
    f: int = int(bool(y))
    g: float = min(a, d) + max(b, float(e))
    h: bool = not (y == 0)
    k: float = g if h else 0.0
    m: bool = (y > 0) and (y < 10)
    n: float = (k if m else 1.0)
    return n + float(c + f)
"#,
    );
    let man = dir.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"native","files":["math_ops.py"]}"#,
    );
    let input = ProjectInput::from_manifest_file(man).expect("load py strict manifest");
    let lib_path = dir.path("libmath_ops.a");
    Session::new()
        .build_native_artifact(
            &input,
            &lib_path,
            &NativeBuildRequest {
                emit: EmitKind::StaticLib,
                ..NativeBuildRequest::default()
            },
        )
        .unwrap_or_else(|e| panic!("python strict AOT staticlib failed: {:?}", e.diagnostics));
    assert!(lib_path.exists());
}
