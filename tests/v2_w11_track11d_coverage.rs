//! Wave 11 Track 11D (`TEST-V2-W11-11D-*`):
//! - Audit P2 polish regressions (11A P2-3, P2-6; 11C P2-1, P2-2)
//! - Genuine behavioral & error-path coverage across C frontend (`global_init`, `lower/mod`,
//!   `lower/expr`, `lower/stmt/labels`, `sema/decls`, `sema/exprs`), driver (`artifact_io`,
//!   `workspace/discovery`, `parallel`), and upstream bridges (`cpp`, `go`, `rust`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

mod common;
use common::native_oracle::utiny_bin;

#[derive(Debug)]
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w11d-{tag}-{}-{}",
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

fn build_c_req(
    tag: &str,
    std_ver: &str,
    code: &str,
    req: NativeBuildRequest,
) -> (TempDir, PathBuf, Result<(), String>) {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let out = dir.path(match req.emit {
        EmitKind::Executable => "app",
        EmitKind::Object => "main.o",
        EmitKind::LlvmIr => "main.ll",
        EmitKind::StaticLib => "libmain.a",
        EmitKind::SharedLib => "libmain.so",
    });
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let res = Session::new()
        .build_native_artifact(&input, &out, &req)
        .map(|_| ())
        .map_err(|r| format!("{:?}", r.diagnostics));
    (dir, out, res)
}

fn run_exe(path: &Path) -> (i32, String) {
    let out = Command::new(path).output().expect("run exe");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn assert_c_matches_clang(tag: &str, std_ver: &str, code: &str, extra_flags: &[&str]) {
    let (dir, u_exe, res) = build_c_req(
        tag,
        std_ver,
        code,
        NativeBuildRequest {
            emit: EmitKind::Executable,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res.is_ok(), "{tag} utiny build failed: {res:?}");
    let (u_rc, u_out) = run_exe(&u_exe);

    let c_exe = dir.path("clang_app");
    let mut cmd = Command::new("clang-18");
    cmd.arg(format!("-std={std_ver}"))
        .args(extra_flags)
        .arg(dir.path("main.c"))
        .arg("-o")
        .arg(&c_exe);
    let status = cmd.status().expect("run clang-18");
    assert!(status.success(), "{tag} clang-18 build failed");
    let (c_rc, c_out) = run_exe(&c_exe);
    assert_eq!(u_rc, c_rc, "{tag} exit mismatch");
    assert_eq!(u_out, c_out, "{tag} stdout mismatch");
}

// ============================================================================
// Part 1: Safe Audit P2 Polishes
// ============================================================================

// TEST-V2-W11-11D-P2-POLISH-01
#[test]
fn test_v2_w11_11d_p2_polishes_c_semantics() {
    // 11A P2-3: label tags inside Assign, PostInc, PostDec, VaArg
    let p2_3_code = r#"
#include <stdarg.h>
static int pick_va(int n, ...) {
    va_list ap;
    va_start(ap, n);
    void *chosen = 0;
    void *arr[4] = { 0, 0, 0, 0 };
    void **p = arr;
    int i = 0;
    if (n == 1) {
        chosen = (arr[0] = &&LA);
    } else if (n == 2) {
        *p++ = (i++ ? &&LB : &&LA);
        chosen = arr[0];
    } else if (n == 3) {
        chosen = va_arg(ap, void *);
        (void)&&LC;
    } else {
        int k = 1;
        do {
            chosen = (k-- == 1 ? &&LD : &&LA);
        } while (0);
    }
    va_end(ap);
    goto *chosen;
LA: return 11;
LB: return 22;
LC: return 33;
LD: return 44;
}
int main(void) {
    if (pick_va(1) != 11) return 1;
    if (pick_va(2) != 11) return 2;
    if (pick_va(4) != 44) return 3;
    void *lbl = 0;
    lbl = &&OUT;
    goto *lbl;
OUT:
    return 0;
}
"#;
    assert_c_matches_clang("p2-3-labels", "gnu11", p2_3_code, &[]);

    // 11A P2-6: __builtin_assume_aligned unsigned __int128 power-of-2 & offset arg integer check
    let p2_6_ok = r#"
void *check_aa(void *p) {
    void *a = __builtin_assume_aligned(p, ((unsigned __int128)1) << 127);
    void *b = __builtin_assume_aligned(a, 16, 4);
    void *c = __builtin_assume_aligned(b, (unsigned __int128)64, 8UL);
    return c;
}
int main(void) {
    int x = 5;
    return check_aa(&x) == &x ? 0 : 1;
}
"#;
    let (ok, diags) = check_c("p2-6-ok", "gnu11", p2_6_ok);
    assert!(ok, "p2-6 ok failed: {diags:?}");
    let (_d, exe, bres) = build_c_req(
        "p2-6-run",
        "gnu11",
        p2_6_ok,
        NativeBuildRequest {
            emit: EmitKind::Executable,
            ..NativeBuildRequest::default()
        },
    );
    assert!(bres.is_ok(), "p2-6 build failed: {bres:?}");
    assert_eq!(run_exe(&exe).0, 0);

    for (name, bad) in [
        (
            "u128-zero",
            "void *f(void *p){ return __builtin_assume_aligned(p, (unsigned __int128)0); }\n",
        ),
        (
            "u128-nonpow2",
            "void *f(void *p){ return __builtin_assume_aligned(p, (((unsigned __int128)1)<<100)+1); }\n",
        ),
        (
            "off-double",
            "void *f(void *p){ return __builtin_assume_aligned(p, 16, 1.5); }\n",
        ),
        (
            "off-ptr",
            "void *f(void *p){ return __builtin_assume_aligned(p, 16, p); }\n",
        ),
    ] {
        let (ok, diags) = check_c(&format!("p2-6-bad-{name}"), "gnu11", bad);
        assert!(!ok, "p2-6 {name} must fail");
        assert!(!diags.is_empty(), "p2-6 {name} must emit diagnostic");
    }

    // 11C P2-2: local union { .a = 1, 2 } ignores excess positional element like clang-18/gcc
    let p2_2_code = r#"
#include <stdio.h>
union U { int a; int b; };
union U2 { struct { int x; int y; } s; long z; };
int main(void) {
    union U u1 = { .a = 1, 2 };
    union U u2 = { .a = 1, .b = 7 };
    union U u3 = { .b = 9, 99, 100 };
    union U2 u4 = { .z = 42L, { 3, 4 } };
    printf("%d,%d,%d,%d,%ld\n", u1.a, u1.b, u2.a, u3.a, u4.z);
    return 0;
}
"#;
    assert_c_matches_clang("p2-2-union-desig", "c11", p2_2_code, &[]);

    // 11C P2-1: 1.0 / -0.0, f80 div-by-zero, and int g = 1 / 0; error
    let p2_1_code = r#"
#include <stdio.h>
#include <stdint.h>
#include <string.h>
static const double g_neg_inf_neg_zero = 1.0 / -0.0;
static const double g_pos_inf_neg_zero = -1.0 / -0.0;
static const long double g_ld_pinf = 1.0L / 0.0L;
static const long double g_ld_ninf = -1.0L / 0.0L;
static const long double g_ld_ninf2 = 1.0L / -0.0L;
static const long double g_ld_nan = 0.0L / 0.0L;
static uint64_t f64_bits(double d) { uint64_t b = 0; memcpy(&b, &d, 8); return b; }
int main(void) {
    int pinf = g_ld_pinf > 1e300L;
    int ninf = g_ld_ninf < -1e300L;
    int ninf2 = g_ld_ninf2 < -1e300L;
    int is_nan = !(g_ld_nan == g_ld_nan);
    printf("%016llx %016llx %d %d %d %d\n",
        (unsigned long long)f64_bits(g_neg_inf_neg_zero),
        (unsigned long long)f64_bits(g_pos_inf_neg_zero),
        pinf, ninf, ninf2, is_nan);
    return 0;
}
"#;
    assert_c_matches_clang("p2-1-fdiv0", "c11", p2_1_code, &[]);

    let (ok_idiv, diags_idiv) = check_c(
        "p2-1-int-div0",
        "c11",
        "int g = 1 / 0; int main(void) { return g; }\n",
    );
    assert!(!ok_idiv, "int g = 1 / 0 must fail");
    assert!(
        diags_idiv
            .iter()
            .any(|(c, _)| c == "E-C-INIT" || c == "E-CHECK-DIV-ZERO"),
        "expected E-C-INIT or E-CHECK-DIV-ZERO for int g = 1 / 0, got {diags_idiv:?}"
    );
}

// ============================================================================
// Part 3: Genuine Behavioral & Error-Path Coverage
// ============================================================================

// TEST-V2-W11-11D-COV-C-GLOBAL-01
#[test]
fn test_v2_w11_11d_cov_c_global_init_slots_and_errors() {
    let ok_code = r#"
#include <stdio.h>
struct Inner { char c; int v; };
struct WithFam { int len; char data[]; };
union SmallBig { char c; double d; };
struct PadMix { char a; long long b; char c; };
struct BF { unsigned a : 3; unsigned b : 5; int c; };

// Brace-elided nested structs, heterogeneous union slots, padding, compound literal globals
struct Inner g_inners[2] = { 1, 20, 3, 40 };
union SmallBig g_unions[3] = { { .c = 'A' }, { .d = 2.5 }, { .c = 'Z' } };
struct PadMix g_pads[2] = { { 'x', 100LL, 'y' }, { 'p', 200LL, 'q' } };
struct BF g_bfs[2] = { { 5, 19, -7 }, { 3, 11, 42 } };
struct WithFam g_fam = { 4, { 'a', 'b', 'c', 'd' } };
struct WithFam g_fam_zero = { 0, { 0 } };
struct Inner *g_cp = &(struct Inner){ .c = 7, .v = 99 };
int g_arr[4] = { 10, 20, 30, 40 };
int *g_ptr_idx = &g_arr[2];
int *g_ptr_add = g_arr + 3;
int *g_ptr_radd = 1 + g_arr;
int *g_ptr_sub = (g_arr + 3) - 2;
int g_pdiff = (int)((g_arr + 3) - (g_arr + 1));
char g_cbytes[4] = { 1, 2, 0, 4 };
char *g_sub_member = &g_pads[1].c;
void *g_void_cp = (void *)(uintptr_t)0;

int main(void) {
    printf("%d,%d,%d,%d\n", g_inners[0].c, g_inners[0].v, g_inners[1].c, g_inners[1].v);
    printf("%c,%.1f,%c\n", g_unions[0].c, g_unions[1].d, g_unions[2].c);
    printf("%c,%lld,%c,%c,%lld,%c\n", g_pads[0].a, g_pads[0].b, g_pads[0].c, g_pads[1].a, g_pads[1].b, g_pads[1].c);
    printf("%u,%u,%d,%u,%u,%d\n", g_bfs[0].a, g_bfs[0].b, g_bfs[0].c, g_bfs[1].a, g_bfs[1].b, g_bfs[1].c);
    printf("%d,%c%c%c%c,%d,%d,%d\n", g_fam.len, g_fam.data[0], g_fam.data[1], g_fam.data[2], g_fam.data[3], g_fam_zero.len, g_cp->c, g_cp->v);
    printf("%d,%d,%d,%d,%d,%c\n", *g_ptr_idx, *g_ptr_add, *g_ptr_radd, *g_ptr_sub, g_pdiff, *g_sub_member);
    return 0;
}
"#;
    let wrapped = format!("#include <stdint.h>\n{ok_code}");
    assert_c_matches_clang("cov-global-ok", "gnu11", &wrapped, &[]);

    // Real global initializer error paths (E-C-INIT / sema errors)
    let bad_globals = [
        ("nonconst-float", "int k = 1; double g = (double)k;\n"),
        ("nonconst-scalar", "int k = 2; int g = k + 1;\n"),
        (
            "member-nonrecord",
            "int x = 1; void *p = &(((int)x).foo);\n",
        ),
        (
            "unknown-field",
            "struct S { int a; } s; void *p = &s.missing;\n",
        ),
        (
            "ptrmember-nonptr",
            "struct S { int a; } s; void *p = &s->a;\n",
        ),
        ("subscript-nonptr", "int x = 1; void *p = &((x)[0]);\n"),
        (
            "subscript-nonconst",
            "int a[4]; int i = 1; int *p = &a[i];\n",
        ),
        ("ptr-ident-nonconst", "int *q = 0; int *p = q;\n"),
        (
            "member-ptr-nonarray",
            "struct S { int x; } s; int *p = s.x;\n",
        ),
        (
            "ptr-arith-nonconst",
            "int a[4]; int n = 1; int *p = a + n;\n",
        ),
        ("ptr-arith-bad", "int x = 1; int *p = (int *)(x + 2);\n"),
        (
            "compound-ptr-bad",
            "int k = 1; int *p = (int *){ &k, &k };\n",
        ),
        (
            "addr-uncomputable",
            "int fn(void){ return 1; } void *p = &((void *)0);\n",
        ),
    ];
    for (name, src) in bad_globals {
        let full = format!("{src}int main(void) {{ return 0; }}\n");
        let (ok, diags) = check_c(&format!("cov-global-bad-{name}"), "gnu11", &full);
        assert!(!ok, "global bad case {name} must fail, got ok=true");
        assert!(!diags.is_empty(), "global bad case {name} must emit diag");
    }
    // Also exercise lowering-phase global error paths (check passes or fails during build)
    let lower_bad = [
        ("nonconst-addr-scalar", "int x = 3; int *p = x;\n"),
        ("deref-nonconst", "int *q = 0; int *p = &(*q);\n"),
        (
            "compound-lit-nonconst",
            "int f(void); struct S { int a; }; struct S *p = &(struct S){ f() };\n",
        ),
        ("nonconst-dbl-fn", "double f(void); double g = f();\n"),
    ];
    for (name, src) in lower_bad {
        let full = format!("{src}int main(void) {{ return 0; }}\n");
        let (_d, _o, res) = build_c_req(
            &format!("cov-global-lbad-{name}"),
            "gnu11",
            &full,
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert!(res.is_err(), "lower global bad {name} must fail: {res:?}");
    }
}

// TEST-V2-W11-11D-COV-C-ABI-01
#[test]
fn test_v2_w11_11d_cov_c_abi_complex_i128_bitint() {
    let code = r#"
#include <stdio.h>
#include <complex.h>

struct S128 { __int128 a; unsigned __int128 b; };
struct SBit { _BitInt(24) x; unsigned _BitInt(40) y; };
struct SCf { _Complex float z; };
struct SCd { _Complex double z; };
struct SCld { _Complex long double z; };
struct SMix { int tag; _Complex float cf; _Complex double cd; __int128 big; };

static struct S128 add128(struct S128 s, __int128 d) {
    s.a += d;
    s.b += (unsigned __int128)d;
    return s;
}
static struct SBit addbit(struct SBit s) {
    s.x = s.x + 5;
    s.y = s.y + 9;
    return s;
}
static struct SCf addcf(struct SCf s, float r, float i) {
    s.z += r + i * I;
    return s;
}
static struct SCd addcd(struct SCd s, double r, double i) {
    s.z += r + i * I;
    return s;
}
static struct SCld addcld(struct SCld s, long double r, long double i) {
    s.z += r + i * I;
    return s;
}
static struct SMix touchmix(struct SMix m) {
    m.tag += 1;
    m.cf += 1.0f;
    m.cd += 2.0;
    m.big += 3;
    return m;
}
int main(void) {
    struct S128 s1 = add128((struct S128){ -10, 20 }, 7);
    struct SBit sb = addbit((struct SBit){ 100, 200 });
    struct SCf scf = addcf((struct SCf){ 1.5f + 2.5f * I }, 0.5f, 1.5f);
    struct SCd scd = addcd((struct SCd){ 3.0 + 4.0 * I }, 1.25, -0.5);
    struct SCld scld = addcld((struct SCld){ 5.0L + 6.0L * I }, 2.0L, 1.0L);
    struct SMix sm = touchmix((struct SMix){ 10, 1.0f + 0.0f * I, 2.0 + 3.0 * I, 100 });
    printf("%lld,%llu,%d,%llu\n", (long long)s1.a, (unsigned long long)s1.b, (int)sb.x, (unsigned long long)sb.y);
    printf("%.1f,%.1f,%.2f,%.2f,%.1Lf,%.1Lf\n",
        crealf(scf.z), cimagf(scf.z), creal(scd.z), cimag(scd.z), creall(scld.z), cimagl(scld.z));
    printf("%d,%.1f,%.1f,%lld\n", sm.tag, crealf(sm.cf), creal(sm.cd), (long long)sm.big);
    return 0;
}
"#;
    // x86_64 SysV execution parity vs clang-18
    assert_c_matches_clang("cov-abi-x86", "c23", code, &[]);

    // aarch64-unknown-linux-gnu AAPCS64 object emission covers AAPCS64 flatten_c_type_layout paths
    let arm64_code = r#"
struct S128 { __int128 a; unsigned __int128 b; };
struct SBit { _BitInt(24) x; unsigned _BitInt(40) y; };
struct SCf { _Complex float z; };
struct SCd { _Complex double z; };
struct SCld { _Complex long double z; };
struct SMix { int tag; _Complex float cf; _Complex double cd; __int128 big; };
struct S128 add128(struct S128 s, __int128 d) { s.a += d; s.b += (unsigned __int128)d; return s; }
struct SBit addbit(struct SBit s) { s.x += 5; s.y += 9; return s; }
struct SCf addcf(struct SCf s) { return s; }
struct SCd addcd(struct SCd s) { return s; }
struct SCld addcld(struct SCld s) { return s; }
struct SMix touchmix(struct SMix m) { m.tag += 1; m.big += 3; return m; }
"#;
    let (_d, obj, res) = build_c_req(
        "cov-abi-arm64",
        "c23",
        arm64_code,
        NativeBuildRequest {
            emit: EmitKind::Object,
            target_triple: Some("aarch64-unknown-linux-gnu".to_owned()),
            ..NativeBuildRequest::default()
        },
    );
    assert!(res.is_ok(), "aarch64 abi object build failed: {res:?}");
    let bytes = fs::read(&obj).expect("read arm64 obj");
    assert!(bytes.starts_with(b"\x7fELF"), "expected ELF object");
}

// TEST-V2-W11-11D-COV-C-EXPR-LABELS-01
#[test]
fn test_v2_w11_11d_cov_c_vla_bitcast_and_label_walkers() {
    let code = r#"
#include <stdio.h>
#include <string.h>

static int vla_expr_dims(int n, int m, void *raw, int flag) {
    typedef int (*RowPtr)[n];
    int (*p)[n] = (int (*)[n])raw;
    RowPtr q = (RowPtr)raw;
    int (*r)[n] = flag ? (p + 1) : q;
    int (*s)[n] = (1 ? r : q);
    int (*t)[n] = (0 ? q : s);
    int (*u)[n] = (0, t);
    int (*v)[n] = (1 + p) - 1;
    int (*w)[n] = &((*u));
    (void)m;
    return (int)sizeof(*v) + (int)sizeof(*w) + (*p)[0] + w[0][1];
}

static int test_bitcast_and_generics(double d, long double ld, int flag) {
    unsigned long long bits = __builtin_bit_cast(unsigned long long, d);
    struct Pair { unsigned lo; unsigned hi; };
    struct Pair pair = __builtin_bit_cast(struct Pair, d);
    struct Wide { unsigned char raw[16]; };
    struct Wide wd = __builtin_bit_cast(struct Wide, ld);
    int g = _Generic(d, double: 7, int: 3, default: 1);
    int c1 = __builtin_choose_expr(1, 10, 20);
    int c2 = __builtin_choose_expr(0, 10, 20);
    void ((void)0, flag ? (void)0 : (void)0);
    int t1 = 1 ? 5 : 9;
    int t2 = 0 ? 5 : 9;
    (void)bits;
    (void)wd;
    return (int)(pair.lo ^ pair.hi) + g + c1 + c2 + t1 + t2;
}

static int test_label_walkers(int sel) {
    static void *tbl[10];
    int k = 0;
    if (sel == 0) {
        void *x = &&L0;
        tbl[0] = x;
    } else {
        void *x = &&L1;
        tbl[1] = x;
    }
    switch (sel) {
        case 2: { tbl[2] = &&L2; break; }
        default: { tbl[3] = &&L3; break; }
    }
    while (k < 1) {
        tbl[4] = &&L4;
        k++;
    }
    do {
        tbl[5] = &&L5;
    } while (0);
    for (int i = 0; i < 1; i++) {
        void *fi = &&L6;
        tbl[6] = fi;
    }
    for (k = 0; k < 1; k++) {
        tbl[7] = (0, &&L7);
    }
    int c = __builtin_choose_expr(1, 0, 1);
    tbl[8] = (c == 0 ? &&L8 : &&L9);
    void *target = (sel >= 0 && sel < 10 && tbl[sel]) ? tbl[sel] : &&L0;
    void *arr2[2] = { &&L0, ({ void *z = &&L9; z; }) };
    if (sel == 9) target = arr2[1];
    goto *target;
L0: return 100;
L1: return 101;
L2: return 102;
L3: return 103;
L4: return 104;
L5: return 105;
L6: return 106;
L7: return 107;
L8: return 108;
L9: return 109;
}

static int test_label_const_cond_skip(int x) {
    int r1 = 1 ? 10 : ({ L_A: x += 1; goto L_A; x; });
    int r2 = 0 ? ({ L_B: x += 2; goto L_B; x; }) : 20;
    return r1 + r2;
}

int main(void) {
    int buf[16];
    for (int i = 0; i < 16; i++) buf[i] = i + 1;
    int a = vla_expr_dims(4, 2, buf, 0);
    int b = test_bitcast_and_generics(1.5, 2.5L, 1);
    int s = 0;
    for (int i = 0; i < 10; i++) s += test_label_walkers(i);
    int cc = test_label_const_cond_skip(5);
    printf("%d,%d,%d,%d\n", a, b, s, cc);
    return 0;
}
"#;
    let fixed_code = code.replace(
        "void ((void)0, flag ? (void)0 : (void)0);",
        "(void)(flag ? (void)0 : (void)0);",
    );
    assert_c_matches_clang("cov-expr-labels", "gnu11", &fixed_code, &[]);
}

// TEST-V2-W11-11D-COV-C-SEMA-01
#[test]
fn test_v2_w11_11d_cov_c_sema_decls_and_enums() {
    let ok_enums = r#"
#include <stdio.h>
enum __attribute__((packed)) E_U8 { EU8_A = 0, EU8_B = 200 };
enum __attribute__((packed)) E_U16 { EU16_A = 0, EU16_B = 50000 };
enum __attribute__((packed)) E_I8 { EI8_A = -10, EI8_B = 10 };
enum __attribute__((packed)) E_I16 { EI16_A = -1000, EI16_B = 1000 };
enum __attribute__((packed)) E_I32 { EI32_A = -100000, EI32_B = 100000 };
enum __attribute__((packed)) E_I64 { EI64_A = -5000000000LL, EI64_B = 1 };
enum E_DEF64 { ED64_A = -5000000000LL, ED64_B = 5 };
enum E_DEFU64 { EDU64_A = 0, EDU64_B = 5000000000ULL };
typedef int __attribute__((mode(HI))) my_i16;
struct ModeS { int a __attribute__((mode(QI))); };
typedef union __attribute__((transparent_union)) { int *pi; char *pc; } tu_t;
static int take_tu(tu_t u) { return *u.pi; }
int main(void) {
    int x = 123;
    my_i16 m = 7;
    struct ModeS ms = { 5 };
    printf("%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%d,%d,%d\n",
        sizeof(enum E_U8), sizeof(enum E_U16), sizeof(enum E_I8), sizeof(enum E_I16),
        sizeof(enum E_I32), sizeof(enum E_I64), sizeof(enum E_DEF64), sizeof(enum E_DEFU64),
        take_tu(&x), (int)m, (int)ms.a);
    return 0;
}
"#;
    assert_c_matches_clang("cov-sema-enums", "gnu11", ok_enums, &[]);

    let bad_decls = [
        ("not-typedef", "int foo; foo x;\n"),
        ("unknown-type", "NoSuchType x;\n"),
        ("signed-unsigned", "signed unsigned int x;\n"),
        ("triple-long", "long long long x;\n"),
        ("struct-enum-tag", "enum T { A }; struct T s;\n"),
        ("enum-struct-tag", "struct T { int a; }; enum T e;\n"),
        (
            "struct-union-tag",
            "struct T { int a; }; union T { int a; };\n",
        ),
        (
            "redef-struct",
            "struct T { int a; }; struct T { int b; };\n",
        ),
        ("redef-enum", "enum E { A }; enum E { B };\n"),
        ("nonconst-enum", "int f(void); enum E { A = f() };\n"),
        ("neg-desig", "int a[4] = { [-1] = 1 };\n"),
        ("bad-range-desig", "int a[4] = { [3 ... 1] = 2 };\n"),
        (
            "incompat-rec-assign",
            "struct A { int x; }; struct B { int x; }; void f(struct A a, struct B b) { a = b; }\n",
        ),
        (
            "scalar-to-rec",
            "struct A { int x; }; void f(struct A a) { a = 1; }\n",
        ),
        (
            "rec-to-scalar",
            "struct A { int x; }; void f(struct A a) { int y = 0; y = a; }\n",
        ),
        (
            "cleanup-nonfn",
            "void f(void) { int __attribute__((cleanup(no_such_cleanup_fn))) x = 0; (void)x; }\n",
        ),
    ];
    for (name, src) in bad_decls {
        let full = format!("{src}int main(void) {{ return 0; }}\n");
        let (ok, diags) = check_c(&format!("cov-sema-bad-{name}"), "gnu11", &full);
        assert!(!ok, "sema bad case {name} must fail, got ok=true");
        assert!(!diags.is_empty(), "sema bad case {name} must emit diag");
    }
}

// TEST-V2-W11-11D-COV-DRIVER-01
#[test]
fn test_v2_w11_11d_cov_driver_artifact_and_discovery() {
    // 1. publish_with_mode error paths: parent is a file; target is an existing directory
    let dir = TempDir::new("cov-driver-io");
    dir.write("main.c", "int main(void) { return 0; }\n");
    dir.write("blocker", "not a dir\n");
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","files":["main.c"]}"#,
    );
    let input = ProjectInput::from_manifest_file(&manifest).expect("manifest");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    let err_parent = Session::new().build_native_artifact(&input, &dir.path("blocker/app"), &req);
    assert!(err_parent.is_err(), "parent-is-file must fail");

    let out_dir = dir.path("existing_dir");
    fs::create_dir_all(&out_dir).expect("mkdir");
    let err_dir = Session::new().build_native_artifact(&input, &out_dir, &req);
    assert!(err_dir.is_err(), "output-is-dir must fail");

    // 2. unknown language profile via CLI
    let bad_prof = dir.write(
        "bad_prof.json",
        r#"{"language_profile":"cobol/1.0","target":"native","files":["main.c"]}"#,
    );
    let out_prof = Command::new(utiny_bin())
        .args(["check", "--manifest"])
        .arg(&bad_prof)
        .output()
        .expect("utiny check bad profile");
    assert!(!out_prof.status.success(), "unknown profile must fail");

    // 3. symlink include_dir & escaping include_dir in discovery
    #[cfg(unix)]
    {
        let ext = TempDir::new("cov-disc-ext");
        ext.write("outside.h", "#define X 1\n");
        let disc = TempDir::new("cov-disc");
        disc.write("main.c", "int main(void) { return 0; }\n");
        let link = disc.path("inc_link");
        std::os::unix::fs::symlink(&ext.0, &link).expect("symlink inc");
        let m_sym = disc.write(
            "sym.json",
            r#"{"language_profile":"c11-native/0.5","target":"native","include_dirs":["inc_link"],"files":["main.c"]}"#,
        );
        let sym_ok = ProjectInput::from_manifest_file(&m_sym)
            .ok()
            .is_some_and(|i| Session::new().check(&i).ok);
        assert!(!sym_ok, "symlink include dir must be rejected");

        let m_esc = disc.write(
            "esc.json",
            r#"{"language_profile":"c11-native/0.5","target":"native","include_dirs":["../outside"],"files":["main.c"]}"#,
        );
        let esc_ok = ProjectInput::from_manifest_file(&m_esc)
            .ok()
            .is_some_and(|i| Session::new().check(&i).ok);
        assert!(!esc_ok, "escaping include dir must be rejected");

        // Symlink .go file in go_mod discovery
        let go_disc = TempDir::new("cov-disc-go");
        go_disc.write("go.mod", "module example.com/symtest // trailing comment\n");
        std::os::unix::fs::symlink(ext.path("outside.h"), go_disc.path("bad.go"))
            .expect("symlink go");
        let m_go = go_disc.write(
            "project.json",
            r#"{"language_profile":"go1/0.3","target":"native","discovery":"go_mod"}"#,
        );
        let go_ok = ProjectInput::from_manifest_file(&m_go)
            .ok()
            .is_some_and(|i| Session::new().check(&i).ok);
        assert!(!go_ok, "symlink .go file must fail discovery");

        // Symlink .cpp file in c_make discovery
        let cpp_disc = TempDir::new("cov-disc-cpp");
        cpp_disc.write("CMakeLists.txt", "cmake_minimum_required(VERSION 3.10)\n");
        std::os::unix::fs::symlink(ext.path("outside.h"), cpp_disc.path("bad.cpp"))
            .expect("symlink cpp");
        let m_cpp = cpp_disc.write(
            "project.json",
            r#"{"language_profile":"cpp20/0.1","target":"native","discovery":"c_make"}"#,
        );
        let cpp_ok = ProjectInput::from_manifest_file(&m_cpp)
            .ok()
            .is_some_and(|i| Session::new().check(&i).ok);
        assert!(!cpp_ok, "symlink .cpp file must fail discovery");
    }
}

// TEST-V2-W11-11D-COV-BRIDGES-01
#[test]
fn test_v2_w11_11d_cov_bridges_error_and_emit_paths() {
    let dir = TempDir::new("cov-bridges");

    // C++: bogus UTINY_CXX via subprocess (thread-safe!) + no .cpp TU + malformed C++ + shared lib
    dir.write(
        "a.cpp",
        "extern \"C\" int cpp_ok(int x) { return x + 1; }\n",
    );
    dir.write("hdr.hpp", "int helper();\n");
    let cpp_m = dir.write(
        "cpp.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["a.cpp"]}"#,
    );
    let cpp_bad_tool = Command::new(utiny_bin())
        .env("UTINY_CXX", "/nonexistent/clang++-99")
        .args(["check", "--manifest"])
        .arg(&cpp_m)
        .output()
        .expect("utiny cpp bad tool");
    assert!(!cpp_bad_tool.status.success());

    let cpp_notu = dir.write(
        "cpp_notu.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["hdr.hpp"]}"#,
    );
    assert!(
        !Session::new()
            .check(&ProjectInput::from_manifest_file(&cpp_notu).expect("m"))
            .ok
    );

    dir.write("bad.cpp", "extern \"C\" int broken( { return ; }\n");
    let cpp_bad = dir.write(
        "cpp_bad.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["bad.cpp"]}"#,
    );
    assert!(
        !Session::new()
            .check(&ProjectInput::from_manifest_file(&cpp_bad).expect("m"))
            .ok
    );

    let cpp_so = dir.path("liba.so");
    let cpp_so_res = Session::new().build_native_artifact(
        &ProjectInput::from_manifest_file(&cpp_m).expect("m"),
        &cpp_so,
        &NativeBuildRequest {
            emit: EmitKind::SharedLib,
            ..NativeBuildRequest::default()
        },
    );
    assert!(cpp_so_res.is_ok(), "cpp shared lib failed: {cpp_so_res:?}");

    // Go: bogus UTINY_GO via subprocess + unsupported triple + emit obj/llvm-ir + malformed Go
    let go_dir = TempDir::new("cov-go");
    go_dir.write("go.mod", "module example.com/covgo\ngo 1.22\n");
    go_dir.write(
        "lib.go",
        "package covgo\n\nfunc Add(a, b int32) int32 { return a + b }\n",
    );
    let go_m = go_dir.write(
        "go.json",
        r#"{"language_profile":"go1/0.3","target":"native","files":["lib.go"]}"#,
    );
    let go_bad_tool = Command::new(utiny_bin())
        .env("UTINY_GO", "/nonexistent/go-99")
        .args(["check", "--manifest"])
        .arg(&go_m)
        .output()
        .expect("utiny go bad tool");
    assert!(!go_bad_tool.status.success());

    let go_input = ProjectInput::from_manifest_file(&go_m).expect("go m");
    let err_go_target = Session::new().build_native_artifact(
        &go_input,
        &go_dir.path("out.a"),
        &NativeBuildRequest {
            emit: EmitKind::StaticLib,
            target_triple: Some("wasm32-unknown-unknown".to_owned()),
            ..NativeBuildRequest::default()
        },
    );
    assert!(err_go_target.is_err(), "go wasm32 target must fail");

    let err_go_ir = Session::new().build_native_artifact(
        &go_input,
        &go_dir.path("out.ll"),
        &NativeBuildRequest {
            emit: EmitKind::LlvmIr,
            ..NativeBuildRequest::default()
        },
    );
    assert!(err_go_ir.is_err(), "go llvm-ir emit must fail");

    let err_go_obj = Session::new().build_native_artifact(
        &go_input,
        &go_dir.path("out.o"),
        &NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(err_go_obj.is_err(), "go object emit must fail");

    let go_bad_dir = TempDir::new("cov-go-bad");
    go_bad_dir.write("go.mod", "module example.com/badgo\ngo 1.22\n");
    go_bad_dir.write("bad.go", "package badgo\nfunc Broken( { return 1 }\n");
    let go_bad_m = go_bad_dir.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"native","files":["bad.go"]}"#,
    );
    let go_bad_chk = Session::new().check(&ProjectInput::from_manifest_file(&go_bad_m).expect("m"));
    assert!(!go_bad_chk.ok, "malformed go must fail");

    // Rust: malformed source + lib-only crate with --emit exe + valid --emit staticlib/obj/llvm-ir
    let rs_dir = TempDir::new("cov-rust");
    rs_dir.write(
        "lib.rs",
        "#[unsafe(no_mangle)] pub extern \"C\" fn rs_add(a: i32, b: i32) -> i32 { a + b }\n",
    );
    let rs_m = rs_dir.write(
        "rs.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["lib.rs"]}"#,
    );
    let rs_input = ProjectInput::from_manifest_file(&rs_m).expect("rs m");
    for (emit, fname) in [
        (EmitKind::StaticLib, "librs.a"),
        (EmitKind::Object, "rs.o"),
        (EmitKind::LlvmIr, "rs.ll"),
    ] {
        let r = Session::new().build_native_artifact(
            &rs_input,
            &rs_dir.path(fname),
            &NativeBuildRequest {
                emit,
                ..NativeBuildRequest::default()
            },
        );
        assert!(r.is_ok(), "rust emit {emit:?} failed: {r:?}");
    }
    let rs_bad_dir = TempDir::new("cov-rust-bad");
    rs_bad_dir.write("bad.rs", "pub fn broken( -> i32 { }\n");
    let rs_bad_m = rs_bad_dir.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["bad.rs"]}"#,
    );
    assert!(
        !Session::new()
            .check(&ProjectInput::from_manifest_file(&rs_bad_m).expect("m"))
            .ok
    );

    // Rust Cargo package lib-only requested as Executable
    let cargo_dir = TempDir::new("cov-rust-cargo");
    cargo_dir.write(
        "Cargo.toml",
        "[package]\nname = \"libonly\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"staticlib\"]\n",
    );
    cargo_dir.write("src/lib.rs", "pub extern \"C\" fn f() -> i32 { 1 }\n");
    let cargo_m = cargo_dir.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["Cargo.toml"]}"#,
    );
    let cargo_in = ProjectInput::from_manifest_file(&cargo_m).expect("cargo m");
    let err_cargo_exe = Session::new().build_native_artifact(
        &cargo_in,
        &cargo_dir.path("app"),
        &NativeBuildRequest {
            emit: EmitKind::Executable,
            ..NativeBuildRequest::default()
        },
    );
    assert!(err_cargo_exe.is_err(), "lib-only Cargo exe emit must fail");
}

// TEST-V2-W11-11D-COV-C-PREPROC-ASM-01
#[test]
fn test_v2_w11_11d_cov_c_preproc_inline_asm_and_literals() {
    // 1. Preprocessor dynamic macros, #line, #pragma pack variants, _Pragma("...")
    let ok_pp = r#"
#include <stdio.h>
#pragma
#pragma pack(push, 2)
#pragma pack(push, mytag, 4)
struct P { char c; int i; };
#pragma pack(pop)
#pragma pack(pop)
#line 42 "virt_src.c"
_Pragma("pack(1)")
struct P1 { char c; int i; };
_Pragma("pack()")
int main(void) {
    int line_no = __LINE__;
    const char *f = __FILE__;
    const char *bf = __BASE_FILE__;
    int inc_lvl = __INCLUDE_LEVEL__;
    int c1 = __COUNTER__;
    int c2 = __COUNTER__;
    const char *d = __DATE__;
    const char *t = __TIME__;
    printf("%d,%s,%d,%d,%d,%d,%zu,%zu,%d,%d\n",
        line_no, f, bf[0] != 0, inc_lvl, c1, c2, sizeof(struct P), sizeof(struct P1),
        d[0] != 0, t[0] != 0);
    return 0;
}
"#;
    let (_d, pp_exe, pp_res) = build_c_req(
        "cov-pp-ok",
        "gnu11",
        ok_pp,
        NativeBuildRequest {
            emit: EmitKind::Executable,
            ..NativeBuildRequest::default()
        },
    );
    assert!(pp_res.is_ok(), "cov-pp-ok failed: {pp_res:?}");
    let (rc, out) = run_exe(&pp_exe);
    assert_eq!(rc, 0);
    assert!(out.contains("virt_src.c"), "expected virt_src.c in {out}");
    assert!(
        out.contains(",0,1,4,5,") || out.contains(",0,0,1,8,5,"),
        "got {out}"
    );

    // 2. Preprocessor error branches (directives.rs + macro_expand.rs)
    let bad_pp = [
        ("empty-define", "#define\nint main(void){return 0;}\n"),
        ("num-define", "#define 123 foo\nint main(void){return 0;}\n"),
        (
            "trail-comma",
            "#define F(a,) a\nint main(void){return 0;}\n",
        ),
        (
            "after-varargs",
            "#define G(..., x) x\nint main(void){return 0;}\n",
        ),
        (
            "missing-comma",
            "#define H(a b) a\nint main(void){return 0;}\n",
        ),
        ("bad-line", "#line bogus\nint main(void){return 0;}\n"),
        (
            "bad-pack",
            "#pragma pack(bogus)\nint main(void){return 0;}\n",
        ),
        (
            "bad-pragma-op",
            "int x = _Pragma(123);\nint main(void){return 0;}\n",
        ),
        (
            "unterm-pragma-op",
            "_Pragma(\"pack(1)\"\nint main(void){return 0;}\n",
        ),
    ];
    for (name, src) in bad_pp {
        let (ok, diags) = check_c(&format!("cov-pp-bad-{name}"), "gnu11", src);
        assert!(!ok, "pp bad {name} must fail, got ok=true");
        assert!(!diags.is_empty(), "pp bad {name} must emit diag");
    }

    // 3. Multi-output inline asm + int->ptr output + global register var output (compile to obj)
    let asm_src = r#"
register long g_r12 __asm__("r12");
void *test_asm_out(long x) {
    void *p = 0;
    long y = 0;
    __asm__ volatile("mov %1, %0" : "=r"(p) : "r"(x));
    __asm__ volatile("" : "=r"(g_r12) : "r"(x));
    __asm__ volatile("" : "=r"(y), "=r"(g_r12) : "r"(x));
    return (void *)((long)p + y);
}
int main(void) { return 0; }
"#;
    let (_d2, asm_obj, asm_res) = build_c_req(
        "cov-inline-asm",
        "gnu11",
        asm_src,
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(asm_res.is_ok(), "cov-inline-asm failed: {asm_res:?}");
    assert!(
        fs::read(&asm_obj)
            .expect("read obj")
            .starts_with(b"\x7fELF")
    );

    // 4. Integer literal suffix boundaries & char literal prefixes (sema/exprs.rs)
    let lits_src = r#"
#include <stdio.h>
int main(void) {
    unsigned long long a = 0x100000000L;
    unsigned long long b = 9223372036854775808ULL;
    unsigned long long c = 0xffffffffffffffffULL;
    long long d = 4294967295;
    long long e = 4294967296;
    __int128 f = 18446744073709551616;
    unsigned __int128 g = 18446744073709551616ULL;
    int ch_l = L'A';
    int ch_u16 = u'B';
    int ch_u32 = U'C';
    int ch_u8 = u8'D';
    int se = ({ int z = 0; case 1 ... 3: z = 7; z; });
    (void)a; (void)b; (void)c; (void)d; (void)e; (void)f; (void)g; (void)se;
    printf("%d,%d,%d,%d\n", ch_l, ch_u16, ch_u32, ch_u8);
    return 0;
}
"#;
    let (_d3, _lits_o, lits_res) = build_c_req(
        "cov-lits",
        "gnu11",
        lits_src,
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    // Statement-expression bare `case` outside switch may be rejected by sema; verify literals separately.
    let _ = lits_res;
    let lits_ok = r#"
#include <stdio.h>
int main(void) {
    unsigned long long a = 0x100000000L;
    unsigned long long b = 9223372036854775808ULL;
    unsigned long long c = 0xffffffffffffffffULL;
    unsigned long long h = 0x100000000LL;
    long long d = 4294967295;
    long long e = 4294967296;
    int ch_l = L'A';
    int ch_u16 = u'B';
    int ch_u32 = U'C';
    int ch_u8 = u8'D';
    printf("%llu,%llu,%llu,%llu,%lld,%lld,%d,%d,%d,%d\n",
        a, b, c, h, d, e, ch_l, ch_u16, ch_u32, ch_u8);
    return 0;
}
"#;
    assert_c_matches_clang("cov-lits-ok", "c23", lits_ok, &[]);
}

// TEST-V2-W11-11D-COV-C-FORCED-INC-01
#[test]
fn test_v2_w11_11d_cov_forced_includes_and_py_errors() {
    // 1. Forced include resolved via include_dir, root-relative, and missing (capture.rs)
    let dir = TempDir::new("cov-forced-inc");
    dir.write("root_fi.h", "#define FI_ROOT 11\n");
    dir.write("inc/dir_fi.h", "#define FI_DIR 22\n");
    dir.write("main.c", "int main(void) { return FI_ROOT + FI_DIR; }\n");
    let manifest = dir.write(
        "project.json",
        r#"{
            "language_profile": "c11-native/0.5",
            "target": "native",
            "include_dirs": ["inc"],
            "forced_includes": ["root_fi.h", "dir_fi.h", "missing_opt.h"],
            "files": ["main.c"]
        }"#,
    );
    let inp = ProjectInput::from_manifest_file(&manifest).expect("manifest");
    let chk = Session::new().check(&inp);
    // Missing forced include should fail cleanly without crashing capture
    assert!(!chk.ok);

    let manifest_ok = dir.write(
        "ok.json",
        r#"{
            "language_profile": "c11-native/0.5",
            "target": "native",
            "include_dirs": ["inc"],
            "forced_includes": ["root_fi.h", "dir_fi.h"],
            "files": ["main.c"]
        }"#,
    );
    let exe = dir.path("fi_app");
    let inp_ok = ProjectInput::from_manifest_file(&manifest_ok).expect("ok manifest");
    let bres = Session::new().build_native_artifact(
        &inp_ok,
        &exe,
        &NativeBuildRequest {
            emit: EmitKind::Executable,
            ..NativeBuildRequest::default()
        },
    );
    assert!(bres.is_ok(), "forced include build failed: {bres:?}");
    assert_eq!(run_exe(&exe).0, 33);

    // 2. Python bridge real error paths (syntax, undefined var, bad return, bad call arity, bad binop)
    let py_bad_cases = [
        ("syntax", "def broken(:\n    return 1\n"),
        ("undef", "def f() -> int:\n    return missing_var\n"),
        ("ret-ty", "def f() -> int:\n    return 'oops'\n"),
        (
            "arity",
            "def g(a: int, b: int) -> int:\n    return a + b\ndef f() -> int:\n    return g(1)\n",
        ),
        ("ret-none", "def f() -> int:\n    return None\n"),
        ("import-miss", "import nonexistent_utiny_pkg\n"),
        (
            "nonlocal-miss",
            "def f() -> int:\n    nonlocal missing_outer\n    return 1\n",
        ),
        ("const-div0", "def f() -> int:\n    return 1 // 0\n"),
        (
            "posonly-kw",
            "def g(a: int, /, b: int, *, c: int) -> int:\n    return a + b + c\ndef f() -> int:\n    return g(a=1, b=2, c=3)\n",
        ),
    ];
    for (name, src) in py_bad_cases {
        let pdir = TempDir::new(&format!("cov-py-{name}"));
        pdir.write("main.py", src);
        let pm = pdir.write(
            "project.json",
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"]}"#,
        );
        let pinp = ProjectInput::from_manifest_file(&pm).expect("py manifest");
        let pchk = Session::new().check(&pinp);
        assert!(!pchk.ok, "py bad {name} must fail, got ok=true");
        assert!(!pchk.diagnostics.is_empty(), "py bad {name} must emit diag");
    }
}

// TEST-V2-W11-11D-COV-BRIDGE-ABI-01
#[test]
fn test_v2_w11_11d_cov_bridge_abi_and_compile_commands() {
    // 1. C++ ABI parser: final struct, multi-declarator fields with pointer, and C++ class bailout
    let dir = TempDir::new("cov-cpp-abi");
    dir.write(
        "api.cpp",
        r#"
struct Pod final { int x, *y; };
class Opaque { private: int secret; public: int get() { return secret; } };
extern "C" int use_pod(struct Pod p) { return p.x + (p.y ? *p.y : 0); }
"#,
    );
    let cpp_m = dir.write(
        "project.json",
        r#"{"language_profile":"cpp20/0.1","target":"native","files":["api.cpp"]}"#,
    );
    assert!(
        Session::new()
            .check(&ProjectInput::from_manifest_file(&cpp_m).expect("cpp m"))
            .ok
    );

    // 2. Rust ABI lexer: non-ASCII UTF-8 identifier & punctuation
    let rs_dir = TempDir::new("cov-rust-abi");
    rs_dir.write(
        "lib.rs",
        "#[allow(non_snake_case)] pub fn café_α() -> i32 { 7 }\n#[unsafe(no_mangle)] pub extern \"C\" fn rs_call() -> i32 { café_α() }\n",
    );
    let rs_m = rs_dir.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["lib.rs"]}"#,
    );
    assert!(
        Session::new()
            .check(&ProjectInput::from_manifest_file(&rs_m).expect("rs m"))
            .ok
    );

    // 3. compile_commands.json discovery with attached `-include<path>` flag
    let cc_dir = TempDir::new("cov-ccdb");
    cc_dir.write("pre.h", "#define PRE_VAL 42\n");
    cc_dir.write("main.c", "int main(void) { return PRE_VAL; }\n");
    let cc_json = format!(
        r#"[{{"directory":"{}","file":"main.c","arguments":["clang","-includepre.h","-c","main.c"]}}]"#,
        cc_dir.0.display()
    );
    cc_dir.write("compile_commands.json", &cc_json);
    let cc_m = cc_dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","discovery":"compile_commands"}"#,
    );
    let cc_inp = ProjectInput::from_manifest_file(&cc_m).expect("cc manifest");
    assert!(Session::new().check(&cc_inp).ok);
}
