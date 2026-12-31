//! Wave 10 Track 10A (`TEST-V2-W10-10A-*`):
//! - `TEST-V2-W10-10A-BUILTINS-01`: complete `__has_builtin` closure (14 + 4 `l` variants),
//!   float builtin const-eval, and unknown `__builtin_*` -> `E-C-UNDEF`.
//! - `TEST-V2-W10-10A-MACRO-01`: exponential nested macro expansion DoS protection and deep
//!   legitimate chains.
//! - `TEST-V2-W10-10A-BITFIELD-01`: C11 §6.3.1.4p1 float bitfield range checks (`E-C-INIT`).
//! - `TEST-V2-W10-10A-PTRINIT-01`: scalar pointer `CompoundLiteral` direct lowering and
//!   128-bit symbol cast rejection (`E-C-INIT`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

#[derive(Debug)]
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w10a-{tag}-{}-{}",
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

fn check_c(tag: &str, std_ver: &str, code: &str) -> (bool, Vec<(String, String)>) {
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
        .map(|d| (d.code.clone(), d.message.clone()))
        .collect();
    (chk.ok, diags)
}

fn build_c_emit(
    tag: &str,
    std_ver: &str,
    code: &str,
    emit: EmitKind,
    out_name: &str,
) -> Result<(PathBuf, TempDir), Vec<(String, String)>> {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let out = dir.path(out_name);
    let req = NativeBuildRequest {
        emit,
        ..NativeBuildRequest::default()
    };
    match Session::new().build_native_artifact(&input, &out, &req) {
        Ok(_) => Ok((out, dir)),
        Err(err) => Err(err
            .diagnostics
            .iter()
            .map(|d| (d.code.clone(), d.message.clone()))
            .collect()),
    }
}

fn build_and_run_c(tag: &str, std_ver: &str, code: &str) -> String {
    let (exe, _dir) = build_c_emit(tag, std_ver, code, EmitKind::Executable, "app")
        .unwrap_or_else(|d| panic!("{tag}: utiny build failed: {d:?}"));
    let run = Command::new(&exe).output().expect("run utiny binary");
    assert!(
        run.status.success(),
        "{tag}: utiny run failed {:?}\nstderr:\n{}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

fn build_and_run_clang(tag: &str, std_flag: &str, code: &str) -> String {
    let dir = TempDir::new(tag);
    let src = dir.write("main.c", code);
    let exe = dir.path("clang_app");
    let cc = Command::new("clang-18")
        .args([std_flag, "-O2"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("invoke clang-18");
    assert!(
        cc.status.success(),
        "{tag}: clang-18 failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&exe).output().expect("run clang-18 binary");
    assert!(
        run.status.success(),
        "{tag}: clang-18 run failed {:?}",
        run.status
    );
    String::from_utf8(run.stdout).expect("utf8 clang stdout")
}

// TEST-V2-W10-10A-BUILTINS-01
#[test]
fn test_v2_w10_10a_builtins_closure_and_unknown_undef() {
    let code = r#"
#include <stdio.h>
#include <stdint.h>
#include <string.h>

struct S { int a; };
union U { int a; };
enum E { E0 = 0 };
struct Pair { uint32_t lo; uint32_t hi; };
static void dummy_fn(void) {}

#if !__has_builtin(__builtin_huge_val)
#error "missing __builtin_huge_val"
#endif
#if !__has_builtin(__builtin_huge_valf)
#error "missing __builtin_huge_valf"
#endif
#if !__has_builtin(__builtin_huge_vall)
#error "missing __builtin_huge_vall"
#endif
#if !__has_builtin(__builtin_inf)
#error "missing __builtin_inf"
#endif
#if !__has_builtin(__builtin_inff)
#error "missing __builtin_inff"
#endif
#if !__has_builtin(__builtin_infl)
#error "missing __builtin_infl"
#endif
#if !__has_builtin(__builtin_nan)
#error "missing __builtin_nan"
#endif
#if !__has_builtin(__builtin_nanf)
#error "missing __builtin_nanf"
#endif
#if !__has_builtin(__builtin_nanl)
#error "missing __builtin_nanl"
#endif
#if !__has_builtin(__builtin_fabs)
#error "missing __builtin_fabs"
#endif
#if !__has_builtin(__builtin_fabsf)
#error "missing __builtin_fabsf"
#endif
#if !__has_builtin(__builtin_fabsl)
#error "missing __builtin_fabsl"
#endif
#if !__has_builtin(__builtin_bzero)
#error "missing __builtin_bzero"
#endif
#if !__has_builtin(__builtin_expect_with_probability)
#error "missing __builtin_expect_with_probability"
#endif
#if !__has_builtin(__builtin_assume_aligned)
#error "missing __builtin_assume_aligned"
#endif
#if !__has_builtin(__builtin_launder)
#error "missing __builtin_launder"
#endif
#if !__has_builtin(__builtin_classify_type)
#error "missing __builtin_classify_type"
#endif
#if !__has_builtin(__builtin_bit_cast)
#error "missing __builtin_bit_cast"
#endif
#if __has_builtin(__builtin_does_not_exist)
#error "unexpected __builtin_does_not_exist"
#endif

_Static_assert(__builtin_classify_type((void)0) == 0, "ct void");
_Static_assert(__builtin_classify_type(1) == 1, "ct int");
_Static_assert(__builtin_classify_type((char)0) == 1, "ct char");
_Static_assert(__builtin_classify_type(E0) == 1, "ct enum");
_Static_assert(__builtin_classify_type((_Bool)0) == 4, "ct bool");
_Static_assert(__builtin_classify_type((int *)0) == 5, "ct ptr");
_Static_assert(__builtin_classify_type(1.0f) == 8, "ct float");
_Static_assert(__builtin_classify_type(1.0) == 8, "ct double");
_Static_assert(__builtin_classify_type(1.0L) == 8, "ct ld");
_Static_assert(__builtin_classify_type((_Complex double)0) == 9, "ct complex");
_Static_assert(__builtin_classify_type((struct S){0}) == 12, "ct struct");
_Static_assert(__builtin_classify_type((union U){0}) == 13, "ct union");
_Static_assert(__builtin_classify_type(dummy_fn) == 5, "ct func");

_Static_assert(__builtin_expect_with_probability(7, 7, 0.9) == 7, "ewp const");
_Static_assert(__builtin_isinf(__builtin_inf()) == 1, "isinf inf");
_Static_assert(__builtin_isinf(__builtin_huge_val()) == 1, "isinf hv");
_Static_assert(__builtin_isinf(__builtin_inff()) == 1, "isinf inff");
_Static_assert(__builtin_isinf(__builtin_huge_valf()) == 1, "isinf hvf");
_Static_assert(__builtin_isnan(__builtin_nan("")) == 1, "isnan nan");
_Static_assert(__builtin_isnan(__builtin_nanf("")) == 1, "isnan nanf");
_Static_assert(__builtin_fabs(-2.5) == 2.5, "fabs const");
_Static_assert(__builtin_fabsf(-1.25f) == 1.25f, "fabsf const");

static const double g_inf = __builtin_inf();
static const float g_nanf = __builtin_nanf("");
static const double g_hv = __builtin_huge_val();
static const float g_hvf = __builtin_huge_valf();
static const long double g_infl = __builtin_infl();
static const long double g_hvl = __builtin_huge_vall();
static const long double g_nanl = __builtin_nanl("1");
static const int g_is_inf = __builtin_isinf(__builtin_inf());
static const int g_is_nan = __builtin_isnan(__builtin_nan(""));
static const double g_af = __builtin_fabs(-2.5);
static const long double g_afl = __builtin_fabsl(-3.5L);

int main(void) {
    int i = 0; char c = 0; _Bool b = 0; float fl = 1.5f; double d = 2.5; long double ld = 3.5L;
    int arr[2] = {0}; struct S s = {0}; union U u = {0}; int *p = &i; enum E e = E0;
    _Complex double cd = 0;
    printf("ct %d %d %d %d %d %d %d %d %d %d %d %d %d %d\n",
        __builtin_classify_type((void)0),
        __builtin_classify_type(i),
        __builtin_classify_type(e),
        __builtin_classify_type(c),
        __builtin_classify_type(b),
        __builtin_classify_type(fl),
        __builtin_classify_type(d),
        __builtin_classify_type(ld),
        __builtin_classify_type(p),
        __builtin_classify_type(arr),
        __builtin_classify_type(s),
        __builtin_classify_type(u),
        __builtin_classify_type(dummy_fn),
        __builtin_classify_type(cd));

    printf("g %d %d %d %d %d %d %d %d %d %d %.1f %.1f\n",
        __builtin_isinf(g_inf),
        __builtin_isnan(g_nanf),
        __builtin_isinf(g_hv),
        __builtin_isinf(g_hvf),
        __builtin_isinf(g_infl),
        __builtin_isinf(g_hvl),
        __builtin_isnan(g_nanl),
        g_is_inf, g_is_nan, __builtin_signbit(-0.0), g_af, (double)g_afl);

    printf("nan %llx %llx %llx %x %x\n",
        (unsigned long long)__builtin_bit_cast(uint64_t, __builtin_nan("")),
        (unsigned long long)__builtin_bit_cast(uint64_t, __builtin_nan("1")),
        (unsigned long long)__builtin_bit_cast(uint64_t, __builtin_nan("0x5")),
        __builtin_bit_cast(uint32_t, __builtin_nanf("")),
        __builtin_bit_cast(uint32_t, __builtin_nanf("1")));

    unsigned __int128 nl = __builtin_bit_cast(unsigned __int128, __builtin_nanl(""));
    unsigned __int128 nl1 = __builtin_bit_cast(unsigned __int128, __builtin_nanl("1"));
    unsigned __int128 il = __builtin_bit_cast(unsigned __int128, __builtin_infl());
    unsigned __int128 hl = __builtin_bit_cast(unsigned __int128, __builtin_huge_vall());
    printf("ld %04llx_%016llx %04llx_%016llx %04llx_%016llx %04llx_%016llx\n",
        (unsigned long long)(nl >> 64) & 0xffff, (unsigned long long)nl,
        (unsigned long long)(nl1 >> 64) & 0xffff, (unsigned long long)nl1,
        (unsigned long long)(il >> 64) & 0xffff, (unsigned long long)il,
        (unsigned long long)(hl >> 64) & 0xffff, (unsigned long long)hl);

    volatile double nz = -0.0;
    volatile float nzf = -0.0f;
    volatile long double nzl = -0.0L;
    printf("fabs %d %.1f %d %d %.1f %d %d %.1f %d\n",
        __builtin_signbit(__builtin_fabs(nz)),
        __builtin_fabs(-3.5),
        __builtin_isnan(__builtin_fabs(__builtin_nan(""))),
        __builtin_signbit(__builtin_fabsf(nzf)),
        (double)__builtin_fabsf(-2.5f),
        __builtin_isinf(__builtin_fabsf(-__builtin_inff())),
        __builtin_signbit(__builtin_fabsl(nzl)),
        (double)__builtin_fabsl(-4.5L),
        __builtin_isinf(__builtin_fabsl(-__builtin_infl())));

    unsigned char buf[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    size_t zero = 0;
    __builtin_bzero(buf, zero);
    __builtin_bzero(buf + 2, 4);
    printf("bz %u %u %u %u %u %u %u %u\n",
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7]);

    int v = 42;
    int *aa2 = (int *)__builtin_assume_aligned(&v, 16);
    int *aa3 = (int *)__builtin_assume_aligned(&v, 16, 4);
    int *ln = __builtin_launder(&v);
    int ew = __builtin_expect_with_probability(*ln + 1, 43, 0.9);
    printf("meta %d %d %d\n", *aa2, *aa3, ew);

    uint32_t fbits = __builtin_bit_cast(uint32_t, 1.5f);
    float fback = __builtin_bit_cast(float, 0x3fc00000u);
    struct Pair pr = { 0x11223344u, 0x55667788u };
    uint64_t pbits = __builtin_bit_cast(uint64_t, pr);
    struct Pair pback = __builtin_bit_cast(struct Pair, pbits);
    printf("bc %x %.1f %llx %x %x\n",
        fbits, (double)fback, (unsigned long long)pbits, pback.lo, pback.hi);
    return 0;
}
"#;
    let want = build_and_run_clang("builtins-ref", "-std=gnu11", code);
    let got = build_and_run_c("builtins-utiny", "gnu11", code);
    assert_eq!(
        got, want,
        "builtins output must match clang-18 byte-for-byte"
    );

    let unk = "int main(void) { return __builtin_totally_unknown(1); }\n";
    let (ok_chk, diags_chk) = check_c("builtins-unk-chk", "gnu11", unk);
    assert!(
        !ok_chk && diags_chk.iter().any(|(c, _)| c == "E-C-UNDEF"),
        "unknown builtin check must emit E-C-UNDEF, got {diags_chk:?}"
    );
    let err_bld = build_c_emit(
        "builtins-unk-bld",
        "gnu11",
        unk,
        EmitKind::Executable,
        "unk",
    )
    .expect_err("unknown builtin build must fail");
    assert!(
        err_bld.iter().any(|(c, _)| c == "E-C-UNDEF"),
        "unknown builtin build must emit E-C-UNDEF, got {err_bld:?}"
    );
}

// TEST-V2-W10-10A-MACRO-01
#[test]
fn test_v2_w10_10a_macro_exponential_dos_and_deep_chain() {
    let mut bomb = String::from("#define E0(x) x x\n");
    for i in 1..=20 {
        bomb.push_str(&format!("#define E{i}(x) E{}(E{}(x))\n", i - 1, i - 1));
    }
    bomb.push_str("int main(void) { return E20(1); }\n");

    let t0 = Instant::now();
    let (ok, diags) = check_c("macro-bomb", "gnu11", &bomb);
    let elapsed = t0.elapsed();
    // Under `cargo llvm-cov` instrumentation (~2.5-3x slower on token-heavy loops), allow 10s.
    #[allow(unexpected_cfgs)]
    let max_secs = if cfg!(coverage) { 10.0 } else { 2.0 };
    assert!(
        elapsed.as_secs_f64() < max_secs,
        "exponential macro bomb must terminate in <{max_secs}s, took {elapsed:?}"
    );
    assert!(
        !ok && diags.iter().any(|(c, _)| c == "E-C-PREPROC"),
        "macro bomb must fail with E-C-PREPROC, got {diags:?}"
    );
    let limit_diags = diags
        .iter()
        .filter(|(c, m)| c == "E-C-PREPROC" && m.contains("limit"))
        .count();
    assert_eq!(
        limit_diags, 1,
        "macro bomb must emit exactly one limit diagnostic, got {diags:?}"
    );

    // Non-bomb deep legitimate chain (100 nested single-expansion macros).
    let mut chain = String::from("#define M0 42\n");
    for i in 1..=100 {
        chain.push_str(&format!("#define M{i} M{}\n", i - 1));
    }
    chain.push_str("int main(void) { return M100 - 42; }\n");
    let (ok_c, diags_c) = check_c("macro-chain100", "gnu11", &chain);
    assert!(ok_c, "100-deep macro chain must pass, got {diags_c:?}");

    // 4,096-token legitimate flat initializer (avoids AST nesting depth limit 128).
    let mut big = String::from("int arr[] = {0");
    for _ in 0..2048 {
        big.push_str(",1");
    }
    big.push_str("};\nint main(void) { return arr[2048] - 1; }\n");
    let (ok_b, diags_b) = check_c("macro-big4096", "gnu11", &big);
    assert!(ok_b, "4096-token initializer must pass, got {diags_b:?}");
}

// TEST-V2-W10-10A-BITFIELD-01
#[test]
fn test_v2_w10_10a_bitfield_float_range_check() {
    let bad_cases = [
        ("u3-neg1", "struct { unsigned a : 3; } s = { -1.0 };"),
        ("u3-neg15", "struct { unsigned a : 3; } s = { -1.5 };"),
        ("u3-1e30", "struct { unsigned a : 3; } s = { 1e30 };"),
        ("u3-1e40", "struct { unsigned a : 3; } s = { 1e40 };"),
        ("i3-neg1e30", "struct { int a : 3; } s = { -1e30 };"),
        ("i3-1e40", "struct { int a : 3; } s = { 1e40 };"),
        ("i3-neg1e40", "struct { int a : 3; } s = { -1e40 };"),
        (
            "u32-ovf",
            "struct { unsigned a : 32; } s = { 8589934592.5 };",
        ),
        (
            "u64-2p64",
            "struct { unsigned long long a : 64; } s = { 18446744073709551616.0 };",
        ),
        (
            "u64-2p64m1-f64",
            "struct { unsigned long long a : 64; } s = { 18446744073709551615.0 };",
        ),
        (
            "u64-1e40",
            "struct { unsigned long long a : 64; } s = { 1e40 };",
        ),
        (
            "i64-2p63",
            "struct { long long a : 64; } s = { 9223372036854775808.0 };",
        ),
        ("i64-neg1e40", "struct { long long a : 64; } s = { -1e40 };"),
        ("u3-neg1-ld", "struct { unsigned a : 3; } s = { -1.0L };"),
        (
            "u64-2p64-ld",
            "struct { unsigned long long a : 64; } s = { 18446744073709551616.0L };",
        ),
    ];
    for (tag, decl) in bad_cases {
        let code = format!("{decl}\nint main(void) {{ return 0; }}\n");
        let err = build_c_emit(tag, "gnu11", &code, EmitKind::LlvmIr, "out.ll")
            .expect_err(&format!("{tag} must fail with E-C-INIT"));
        assert!(
            err.iter().any(|(c, _)| c == "E-C-INIT"),
            "{tag}: expected E-C-INIT, got {err:?}"
        );
    }

    let ok_code = r#"
#include <stdio.h>
struct Valid {
    unsigned a : 3;
    long long b : 64;
    unsigned long long c : 64;
    unsigned long long d : 64;
};
struct Valid g = { -0.9, -9223372036854775808.0, 18446744073709549568.0, 18446744073709551615.0L };
int main(void) {
    printf("%u %lld %llu %llu\n", g.a, g.b, g.c, g.d);
    return 0;
}
"#;
    let want = build_and_run_clang("bf-ok-ref", "-std=gnu11", ok_code);
    let got = build_and_run_c("bf-ok-utiny", "gnu11", ok_code);
    assert_eq!(got, want, "valid float bitfield edges must match clang-18");
}

// TEST-V2-W10-10A-PTRINIT-01
#[test]
fn test_v2_w10_10a_scalar_compound_ptr_and_i128_cast() {
    let code = r#"
#include <stdio.h>
int g = 42;
int *p = (int *){ &g };
int *p2 = (int *)(int *){ &g };
int *p3 = (int *)((int *){ &g } + 0);
int *p4 = (int *){ 0 };
int *p5 = (int *){};
int *pa = (int[]){ 10, 20 };
int main(void) {
    printf("%d %d %d %d %d %d\n", *p, *p2, *p3, p4 == 0, p5 == 0, pa[1]);
    return 0;
}
"#;
    let (ir_path, _dir) = build_c_emit("ptrinit-ir", "gnu11", code, EmitKind::LlvmIr, "out.ll")
        .unwrap_or_else(|d| panic!("ptrinit llvm-ir failed: {d:?}"));
    let ir = fs::read_to_string(&ir_path).expect("read out.ll");
    assert!(
        ir.contains("@p = global ptr @g"),
        "expected direct `@p = global ptr @g` without .compound. indirection; IR:\n{ir}"
    );
    assert!(
        ir.contains("@p2 = global ptr @g") && ir.contains("@p3 = global ptr @g"),
        "expected direct `@p2`/`@p3 = global ptr @g`; IR:\n{ir}"
    );
    let want = build_and_run_clang("ptrinit-ref", "-std=gnu11", code);
    let got = build_and_run_c("ptrinit-utiny", "gnu11", code);
    assert_eq!(got, want, "compound literal ptr init must match clang-18");

    let bad_i128 = "int g; int *p = (int *)(unsigned __int128)&g;\nint main(void) { return 0; }\n";
    let err = build_c_emit(
        "ptrinit-i128",
        "gnu11",
        bad_i128,
        EmitKind::LlvmIr,
        "out.ll",
    )
    .expect_err("128-bit symbol cast must fail with E-C-INIT");
    assert!(
        err.iter().any(|(c, _)| c == "E-C-INIT"),
        "expected E-C-INIT for 128-bit symbol cast, got {err:?}"
    );
}

// TEST-V2-W10-10A-FIX-01 (P1-1: __builtin_c11_atomic_* aliases match __c11_atomic_*)
#[test]
fn test_v2_w10_10a_fix_builtin_c11_atomics() {
    let ref_code = r#"
#include <stdio.h>
int main(void) {
    _Atomic int x = 1;
    __c11_atomic_init(&x, 5);
    int a = __c11_atomic_load(&x, 5);
    __c11_atomic_store(&x, 7, 5);
    int b = __c11_atomic_exchange(&x, 10, 5);
    int exp = 10;
    int ok1 = __c11_atomic_compare_exchange_strong(&x, &exp, 12, 5, 5);
    int exp2 = 99;
    int ok2 = __c11_atomic_compare_exchange_weak(&x, &exp2, 20, 5, 5);
    int f1 = __c11_atomic_fetch_add(&x, 3, 5);
    int f2 = __c11_atomic_fetch_sub(&x, 1, 5);
    int f3 = __c11_atomic_fetch_or(&x, 0x10, 5);
    int f4 = __c11_atomic_fetch_xor(&x, 0x05, 5);
    int f5 = __c11_atomic_fetch_and(&x, 0x1f, 5);
    __c11_atomic_thread_fence(5);
    int arr[4] = {10, 20, 30, 40};
    _Atomic(int *) p;
    __c11_atomic_init(&p, arr);
    int *oldp = __c11_atomic_fetch_add(&p, 2, 5);
    printf("%d %d %d %d %d %d %d %d %d %d %d %d %d\n",
        a, b, ok1, ok2, exp2, f1, f2, f3, f4, f5,
        __c11_atomic_load(&x, 5), *oldp, *__c11_atomic_load(&p, 5));
    return 0;
}
"#;
    let builtin_code = ref_code.replace("__c11_atomic_", "__builtin_c11_atomic_");
    let want = build_and_run_clang("fix-c11-ref", "-std=gnu11", ref_code);
    let got_base = build_and_run_c("fix-c11-base", "gnu11", ref_code);
    assert_eq!(got_base, want, "__c11_atomic_* must match clang-18");
    let got_builtin = build_and_run_c("fix-c11-builtin", "gnu11", &builtin_code);
    assert_eq!(
        got_builtin, want,
        "__builtin_c11_atomic_* must match __c11_atomic_* / clang-18"
    );
}

// TEST-V2-W10-10A-FIX-02 (P1-2: side effects in args 1 & 2 of assume_aligned / expect_with_probability)
#[test]
fn test_v2_w10_10a_fix_meta_builtin_side_effects() {
    let code = r#"
#include <stdio.h>
int cnt = 0;
int bump(int x) { cnt += x; return 0; }
int main(void) {
    int v = 42;
    int *p = (int *)__builtin_assume_aligned(&v, 16, bump(1));
    int r = __builtin_expect_with_probability(*p, bump(10), 0.9);
    printf("%d %d\n", r, cnt);
    return 0;
}
"#;
    let want = build_and_run_clang("fix-sidefx-ref", "-std=gnu11", code);
    let got = build_and_run_c("fix-sidefx-utiny", "gnu11", code);
    assert_eq!(got, want, "meta builtin side effects must match clang-18");
}

// TEST-V2-W10-10A-FIX-03 (P1-3: >64-bit bitfield global initialization)
#[test]
fn test_v2_w10_10a_fix_bitfield_128bit_init() {
    let code = r#"
#include <stdio.h>
struct S { __int128 a : 128; } s = { -170141183460469231731687303715884105728.0 };
struct S2 { unsigned __int128 a : 100; unsigned __int128 b : 28; } s2 = { ((unsigned __int128)1 << 90) | 0x12345ULL, 0xabcdef };
struct S3 { __int128 a : 128; } s3 = { 1e30 };
struct S4 { __int128 a : 128; } s4 = { -1e30 };
struct S5 { __int128 a : 128; } s5 = { -((__int128)1 << 126) - ((__int128)1 << 126) };
static void pr(const char *tag, __int128 v) {
    unsigned __int128 u = (unsigned __int128)v;
    printf("%s hi=%016llx lo=%016llx lt0=%d\n",
        tag, (unsigned long long)(u >> 64), (unsigned long long)u, v < 0);
}
int main(void) {
    pr("s", s.a);
    unsigned __int128 a2 = s2.a;
    printf("s2 a_hi=%016llx a_lo=%016llx b=%x\n",
        (unsigned long long)(a2 >> 64), (unsigned long long)a2, (unsigned)s2.b);
    pr("s3", s3.a);
    pr("s4", s4.a);
    pr("s5", s5.a);
    return 0;
}
"#;
    let want = build_and_run_clang("fix-bf128-ref", "-std=gnu11", code);
    let got = build_and_run_c("fix-bf128-utiny", "gnu11", code);
    assert_eq!(got, want, "128-bit bitfield init must match clang-18");
}

// TEST-V2-W10-10A-FIX-04 (P2-2: _Bool bitfield initialized with inf / -inf / nan)
#[test]
fn test_v2_w10_10a_fix_bool_bitfield_inf_nan() {
    let code = r#"
#include <stdio.h>
struct S { _Bool a : 1; } s1 = { __builtin_inf() }, s2 = { -__builtin_inf() }, s3 = { __builtin_nan("") };
int main(void) {
    printf("%d %d %d\n", s1.a, s2.a, s3.a);
    return 0;
}
"#;
    let want = build_and_run_clang("fix-boolbf-ref", "-std=gnu11", code);
    let got = build_and_run_c("fix-boolbf-utiny", "gnu11", code);
    assert_eq!(got, want, "_Bool bitfield inf/nan must match clang-18");
}

// TEST-V2-W10-10A-FIX-05 (P2-3: ExpandBudget depth-limit & _Pragma single diagnostic)
#[test]
fn test_v2_w10_10a_fix_macro_depth_and_pragma_single_diag() {
    let g264 = |arg: &str| format!("{}EMPTY({arg}){}", "W(".repeat(264), ")".repeat(264));
    let deep = format!(
        "#define W(x) x\n#define EMPTY(x) x\nint main(void) {{ return {} + {}; }}\n",
        g264("1"),
        g264("2"),
    );
    let (ok_d, diags_d) = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || check_c("fix-macro-depth", "gnu11", &deep))
        .expect("spawn depth check")
        .join()
        .expect("join depth check");
    let preproc_d = diags_d.iter().filter(|(c, _)| c == "E-C-PREPROC").count();

    let mut pragma_bomb = String::from("#define E0(x) x x\n");
    for i in 1..=20 {
        pragma_bomb.push_str(&format!("#define E{i}(x) E{}(E{}(x))\n", i - 1, i - 1));
    }
    pragma_bomb.push_str("_Pragma(E20(\"pack(1)\"))\nint main(void) { return 0; }\n");
    let (ok_p, diags_p) = check_c("fix-pragma-bomb", "gnu11", &pragma_bomb);
    let preproc_p = diags_p.iter().filter(|(c, _)| c == "E-C-PREPROC").count();

    assert!(
        !ok_d && preproc_d == 1,
        "nested depth-264 calls must emit exactly 1 E-C-PREPROC diagnostic, got {diags_d:?}"
    );
    assert!(
        !ok_p && preproc_p == 1,
        "_Pragma bomb must emit exactly 1 E-C-PREPROC diagnostic, got {diags_p:?}"
    );
}

// TEST-V2-W10-10A-FIX-06 (P2-4: builtin arity checks)
#[test]
fn test_v2_w10_10a_fix_builtin_arity_errors() {
    let bad_cases = [
        (
            "launder-2",
            "int main(void) { int v = 0; return __builtin_launder(&v, 1) != 0; }\n",
        ),
        (
            "launder-0",
            "int main(void) { return __builtin_launder() != 0; }\n",
        ),
        (
            "fabs-0",
            "int main(void) { return (int)__builtin_fabs(); }\n",
        ),
        (
            "fabs-2",
            "int main(void) { return (int)__builtin_fabs(1.0, 2.0); }\n",
        ),
        (
            "fabsf-0",
            "int main(void) { return (int)__builtin_fabsf(); }\n",
        ),
        (
            "fabsl-0",
            "int main(void) { return (int)__builtin_fabsl(); }\n",
        ),
        ("nan-0", "int main(void) { return (int)__builtin_nan(); }\n"),
        (
            "nan-2",
            "int main(void) { return (int)__builtin_nan(\"\", 1); }\n",
        ),
        (
            "nanf-0",
            "int main(void) { return (int)__builtin_nanf(); }\n",
        ),
        (
            "nanl-0",
            "int main(void) { return (int)__builtin_nanl(); }\n",
        ),
    ];
    for (tag, code) in bad_cases {
        let (ok, diags) = check_c(tag, "gnu11", code);
        assert!(
            !ok && !diags.is_empty(),
            "{tag}: expected error diagnostic for wrong builtin arity, got ok={ok} diags={diags:?}"
        );
    }
}
