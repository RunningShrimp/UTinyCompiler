//! Wave 10 Track 10D (`TEST-V2-W10-10D-COV-*`):
//! Genuine behavioral & error-path coverage tests targeting real uncovered
//! branches identified from `/tmp/utiny-w10d-baseline-lcov.info`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::abi::TargetSpec;
use utiny_compiler::backend_llvm::{EmitKind, EmitOpts, emit_ssa_module};
use utiny_compiler::c_v2::{
    convert_pp_tokens, f64_to_f80_bits, f80_add, f80_div, f80_is_nonzero, f80_mul, f80_sub,
    f80_to_f32, f80_to_f64, f80_to_i128, f80_to_u128, i128_to_f80_bits, parse_preprocessed,
    u128_to_f80_bits,
};
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::driver::graph::build_dependency_graph;
use utiny_compiler::driver::workspace::ProjectInput;
use utiny_compiler::ir::ssa::{
    CallingConv, Inst, Linkage, SsaModuleBuilder, SsaTypeTable, Term, verify_ssa,
};
use utiny_compiler::preproc::{CStandard, PpLocation, PpToken, PpTokenKind};
use utiny_compiler::utiny_frontends::py3::PythonBridgeFrontend;
use utiny_compiler::utiny_frontends::spi::{BridgeBuildKind, BridgeCompileContext, UpstreamBridge};
use utiny_compiler::{DiagnosticBag, DiagnosticLimits, Session};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w10d-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: impl AsRef<[u8]>) -> PathBuf {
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
        format!(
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

fn build_and_run_c(tag: &str, std_ver: &str, code: &str) -> String {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        format!(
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
        .unwrap_or_else(|err| panic!("{tag}: build failed: {:?}", err.diagnostics));
    let run = Command::new(&exe).output().expect("run binary");
    assert!(
        run.status.success(),
        "{tag}: run failed {:?}\nstderr:\n{}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

// TEST-V2-W10-10D-COV-CACHE-INCDIRS-01 (Track 10B-fix P2-NEW-1; fixed in Track 11A Bug 8)
#[test]
fn test_v2_w10_10d_cov_module_include_dirs_invalidation() {
    let dir = TempDir::new("mod-incdirs");
    dir.write("shared_inc/common.h", "#define BASE_VAL 10\n");
    dir.write("shared_inc/cfg.h", "#define CFG_VAL 1\n");
    dir.write(
        "a.c",
        "#include \"common.h\"\nint helper_a(void) { return BASE_VAL; }\n",
    );
    dir.write(
        "b.c",
        "#include \"common.h\"\n#include \"cfg.h\"\nint helper_b(void) { return BASE_VAL + CFG_VAL; }\n",
    );
    dir.write(
        "main.c",
        "extern int helper_a(void); extern int helper_b(void); int main(void) { return helper_a() + helper_b(); }\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{
            "schema_version": 2,
            "abi": "utiny.abi.v1",
            "language_profile": "c11-native/0.5",
            "target": "native",
            "target_triple": "x86_64-unknown-linux-gnu",
            "include_dirs": [],
            "modules": [
                {"id": "a", "language_profile": "c11-native/0.5", "files": ["a.c"], "include_dirs": ["shared_inc"]},
                {"id": "b", "language_profile": "c11-native/0.5", "files": ["b.c"], "include_dirs": ["mod_b_inc", "shared_inc"]},
                {"id": "main", "language_profile": "c11-native/0.5", "files": ["main.c"], "imports": [{"symbol": "helper_a", "module": "a"}, {"symbol": "helper_b", "module": "b"}]}
            ],
            "entry_module": "main"
        }"#,
    );
    let sess = Session::new();
    let exe = dir.path("app");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    let input1 = ProjectInput::from_manifest_file(&manifest).expect("manifest 1");
    let b1 = sess
        .build_native_artifact(&input1, &exe, &req)
        .expect("build 1");
    assert_eq!(b1.reuse.modules.hits, 0);
    assert_eq!(b1.reuse.modules.misses, 3);
    let out1 = Command::new(&exe).output().expect("run 1");
    assert_eq!(out1.status.code(), Some(21));

    // Warm no-op rebuild hits every module in the shared Session cache.
    let input_warm = ProjectInput::from_manifest_file(&manifest).expect("manifest warm");
    let bw = sess
        .build_native_artifact(&input_warm, &exe, &req)
        .expect("build warm");
    assert_eq!(bw.reuse.modules.hits, 3, "warm rebuild must reuse all 3");
    assert_eq!(bw.reuse.modules.misses, 0);

    // Shadow `shared_inc/cfg.h` by dropping `mod_b_inc/cfg.h` into module `b`'s include_dirs:
    // `include_surface_paths_digest` detects the new file and invalidates module `b`'s resolution
    // so the shadowed header wins inside the same Session.
    dir.write("mod_b_inc/cfg.h", "#define CFG_VAL 31\n");
    let input2 = ProjectInput::from_manifest_file(&manifest).expect("manifest 2");
    let b2 = sess
        .build_native_artifact(&input2, &exe, &req)
        .expect("build 2");
    assert!(
        b2.reuse.modules.misses >= 1,
        "shadowing header in module include_dirs must miss cache, got {:?}",
        b2.reuse.modules
    );
    let out2 = Command::new(&exe).output().expect("run 2");
    assert_eq!(out2.status.code(), Some(51));
}

// TEST-V2-W10-10D-COV-C-ABI-FLATTEN-01
#[test]
fn test_v2_w10_10d_cov_c_abi_flatten_extended_types() {
    let code = r#"
struct S128 { __int128 x; };
struct SBi { _BitInt(24) x; };
struct SF128 { _Float128 x; };
struct SCF { _Complex float x; };
struct SCD { _Complex double x; };
struct SCLD { _Complex long double x; };
struct SLD { long double x; };

struct S128 id128(struct S128 a) { return a; }
struct SBi idbi(struct SBi a) { return a; }
struct SF128 idf128(struct SF128 a) { return a; }
struct SCF idcf(struct SCF a) { return a; }
struct SCD idcd(struct SCD a) { return a; }
struct SCLD idcld(struct SCLD a) { return a; }
struct SLD idld(struct SLD a) { return a; }

int main(void) {
    struct S128 a = { 123 };
    struct SBi b = { 7 };
    struct SF128 c = { 1.5Q };
    struct SCF cf = { 1.0f + 2.0fi };
    struct SCD cd = { 3.0 + 4.0i };
    struct SCLD cld = { 5.0L + 6.0Li };
    struct SLD ld = { 2.5L };
    return (int)id128(a).x + (int)idbi(b).x + (int)idf128(c).x
        + (int)__real__ idcf(cf).x + (int)__imag__ idcd(cd).x
        + (int)__real__ idcld(cld).x + (int)idld(ld).x;
}
"#;
    let dir_ext = TempDir::new("c-abi-ext-ir");
    dir_ext.write("main.c", code);
    let mf_ext = dir_ext.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"c23","files":["main.c"],"stdlib":true}"#,
    );
    let inp_ext = ProjectInput::from_manifest_file(mf_ext).expect("manifest");
    let ll_ext = dir_ext.path("out.ll");
    let res_ext = Session::new().build_native_artifact(
        &inp_ext,
        &ll_ext,
        &NativeBuildRequest {
            emit: EmitKind::LlvmIr,
            ..NativeBuildRequest::default()
        },
    );
    assert!(
        res_ext.is_ok(),
        "c23 extended ABI lower failed: {:?}",
        res_ext.err().map(|e| e.diagnostics)
    );
    assert!(fs::read_to_string(&ll_ext).expect("ll").contains("define "));

    // Exercise aarch64 16-byte long double flattening too.
    let dir = TempDir::new("c-abi-aarch64-ld");
    dir.write(
        "main.c",
        "struct SLD { long double x; double y; }; struct SLD f(struct SLD s) { return s; }\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11-native/0.5","target":"native","target_triple":"aarch64-unknown-linux-gnu","std":"c23","files":["main.c"],"stdlib":false}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
    let ll_a64 = dir.path("a64.ll");
    Session::new()
        .build_native_artifact(
            &input,
            &ll_a64,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                ..NativeBuildRequest::default()
            },
        )
        .unwrap_or_else(|e| panic!("aarch64 SLD lower failed: {:?}", e.diagnostics));
    assert!(fs::read_to_string(&ll_a64).expect("a64 ll").contains("@f"));
}

// TEST-V2-W10-10D-COV-C-LEX-F80-01
#[test]
fn test_v2_w10_10d_cov_c_digraphs_float_suffixes_and_f80() {
    // 1. Digraphs `<:`, `:>`, `<%`, `%>`, `%:`, `%:%:`
    let dg = "%:include <stdio.h>\nint main(void) <%\n int a<:2:> = <% 11, 31 %>;\n printf(\"%d\\n\", a<:0:> + a<:1:>);\n return 0;\n%>\n";
    let out = build_and_run_c("c-digraphs", "c11", dg);
    assert_eq!(out, "42\n");

    // 2. C23 float suffixes + invalid suffix diagnostic + hex float rounding carry / overflow
    let suf = r#"
int main(void) {
    double a = 1.0f16;
    double b = 1.0f32;
    double c = 1.0f64;
    double d = 1.0f128;
    double e = 1.0q;
    double f = 1.0f32x;
    double g = 1.0f64x;
    double h = 1.0df;
    double i = 1.0dd;
    double j = 1.0dl;
    double carry = 0x1.fffffffffffff8p0;
    double ovf = 0x1.fffffffffffff8p1023;
    return (a + b + c + d + e + f + g + h + i + j + carry > 0.0) && ovf > 1e300 ? 0 : 1;
}
"#;
    let (ok_suf, d_suf) = check_c("c23-float-suffixes", "c23", suf);
    assert!(ok_suf, "c23 float suffixes failed: {d_suf:?}");

    let (ok_bad, diags_bad) = check_c(
        "c-bad-fsuf",
        "c11",
        "int main(void) { double x = 1.0zz; return (int)x; }\n",
    );
    assert!(
        !ok_bad && !diags_bad.is_empty(),
        "invalid float suffix must fail"
    );

    // 3. Direct f80 helper edge cases & parse_preprocessed + unexpected punctuator
    let target = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("target");
    let tok_bad = PpToken {
        kind: PpTokenKind::Punct,
        text: "@@".into(),
        loc: PpLocation {
            file: "bad.c".into(),
            line: 1,
            col: 1,
            byte_start: 0,
            byte_end: 2,
            expansion_from: None,
        },
        leading_space: false,
        at_bol: true,
        hide_set: None,
        placemarker: false,
    };
    let mut tok_diags = DiagnosticBag::new(DiagnosticLimits::default());
    let (toks_bad, _, _) = convert_pp_tokens(&[tok_bad], CStandard::C11, &mut tok_diags);
    assert_eq!(toks_bad.len(), 1);
    assert!(matches!(
        toks_bad[0].kind,
        utiny_compiler::c_v2::CTokenKind::Eof
    ));
    assert!(tok_diags.items().iter().any(|d| d.code == "E-C-TOK-01"));

    let empty_unit = parse_preprocessed(&[], target, CStandard::C11);
    assert!(empty_unit.tu.decls.is_empty());

    let p0 = f64_to_f80_bits(0.0);
    let m0 = f64_to_f80_bits(-0.0);
    let one = f64_to_f80_bits(1.0);
    let two = f64_to_f80_bits(2.0);
    let inf = f64_to_f80_bits(f64::INFINITY);
    let ninf = f64_to_f80_bits(f64::NEG_INFINITY);
    let nan = f64_to_f80_bits(f64::NAN);
    let subnormal_f80 = 1u128; // exp=0, sig=1
    let big_u = u128_to_f80_bits(u128::MAX);
    let big_i = i128_to_f80_bits(i128::MIN);
    let mid_u = u128_to_f80_bits((1u128 << 80) + (1u128 << 16) + 1);
    assert!(!f80_is_nonzero(p0));
    assert!(!f80_is_nonzero(m0));
    assert!(f80_is_nonzero(subnormal_f80));
    assert!(f80_to_f64(subnormal_f80) == 0.0);
    assert!(f80_to_f32(one) == 1.0);
    assert!(f80_to_f64(inf).is_infinite());
    assert!(f80_to_f64(ninf).is_infinite() && f80_to_f64(ninf).is_sign_negative());
    assert!(f80_to_f64(nan).is_nan());
    assert!(f80_to_f64(f80_add(inf, ninf)).is_nan());
    assert!(f80_to_f64(f80_add(p0, subnormal_f80)) == 0.0);
    assert!((f80_to_f64(f80_sub(two, one)) - 1.0).abs() < 1e-12);
    assert!(f80_to_f64(f80_mul(p0, inf)).is_nan());
    assert!(f80_to_f64(f80_mul(subnormal_f80, subnormal_f80)) == 0.0);
    assert!(f80_to_f64(f80_div(p0, p0)).is_nan());
    assert!(f80_to_f64(f80_div(one, p0)).is_infinite());
    assert!(f80_to_f64(f80_div(inf, inf)).is_nan());
    assert!(f80_to_f64(f80_div(p0, one)) == 0.0);
    assert!(f80_to_f64(big_u) > 1e38);
    assert!(f80_to_f64(big_i) < -1e38);
    assert!(f80_to_f64(mid_u) > 1e23);
    assert_eq!(f80_to_i128(inf), None);
    assert_eq!(f80_to_u128(ninf), None);
    assert_eq!(f80_to_i128(nan), None);
    assert_eq!(f80_to_u128(nan), None);
    assert_eq!(f80_to_u128(two), Some(2));
    assert_eq!(f80_to_i128(two), Some(2));
}

// TEST-V2-W10-10D-COV-C-INIT-EXPR-LABELS-01
#[test]
fn test_v2_w10_10d_cov_c_global_init_expr_labels_and_asm() {
    // 1. Global init: padded struct with zero fields & relocs, long double bytes,
    //    array byte fallback with relocs, constant addr-of subscript.
    let ginit_code = r#"
#include <stdio.h>
int g_target = 55;
int g_arr[4] = { 1, 2, 3, 4 };
struct Padded { char a; int b; char c; int *p; };
struct Padded g_pad = { 1, 0, 2, &g_target };
struct ShortRec { int x; char y; };
struct ShortRec g_sarr[2] = { { 10, 1 }, { 20, 2 } };
union U { int *p; char bytes[8]; };
union U g_uarr[2] = { { .p = &g_target }, { .bytes = { 1, 2, 3, 4 } } };
union PadU { int *p; char raw[16]; };
union PadU g_pad_u[2] = { { .p = &g_target }, { .raw = { 1, 2, 3 } } };
struct PaddedFam { char a; int b; char c; int flex[]; };
struct PaddedFam g_pfam = { .a = 1, .b = 0, .c = 2, .flex = { 3, 4 } };
long double g_ld = 3.25L;
int *g_elem = &g_arr[2];
struct Padded g_ov_arr[2] = { [0].a = 7, [0].p = &g_arr[1], [1].b = 9 };
static int helper(void) { return 7; }
int (*g_fn_table[2])(void) = { helper, helper };

int main(void) {
    printf("%d %d %d %d %.2Lf %d\n",
        g_pad.a + g_pad.c, *g_pad.p, g_sarr[1].x, *g_elem, g_ld, g_fn_table[0]());
    return g_ov_arr[0].a + g_ov_arr[1].b + *g_uarr[0].p + *g_pad_u[0].p + g_pfam.flex[0] > 0 ? 0 : 1;
}
"#;
    let out = build_and_run_c("c-global-init-10d", "gnu11", ginit_code);
    assert_eq!(out, "3 55 20 3 3.25 7\n");

    // 2. Expr lowering: record compound copy, VLA pointer cast, GNU statement-expr labels.
    let expr_label_code = r#"
#include <stdio.h>
struct Pair { int a; int b; };
struct Pair mk_pair(int x) {
    struct Pair p = { x, x + 1 };
    return p;
}
int vla_cast(int n, void *vp) {
    int (*mat)[n] = (int (*)[n])vp;
    return mat[1][0];
}
int stmt_expr_labels(int k) {
    int res = ({
        int out = 0;
        switch (k) {
            case 1: out = 10; break;
            default: out = 20; break;
        }
        out;
    });
    int tail_def = 0;
    switch (k) {
        case 1: tail_def = 1; break;
        tail_def = ({ default: 2; });
    }
    res += tail_def;
    goto fwd;
fwd:
    res += 5;
    int x = ({ a_lbl: 3; });
    for (int i = ({ b_lbl: 0; }); i < 1; i++) {
        res += i;
    }
    void *cond_tbl[2] = { 1 ? &&t_lbl : &&f_lbl, 0 ? &&t_lbl : &&f_lbl };
    void *pt = cond_tbl[k ? 0 : 1];
    goto *pt;
t_lbl:
    return res + x + 1;
f_lbl:
    return res + x + 2;
}
int main(void) {
    struct Pair p = (struct Pair)mk_pair(4);
    int data[4] = { 1, 2, 3, 4 };
    printf("%d %d %d %d\n", p.a + p.b, vla_cast(2, data), stmt_expr_labels(1), stmt_expr_labels(0));
    return 0;
}
"#;
    let out2 = build_and_run_c("c-expr-labels-10d", "gnu11", expr_label_code);
    assert_eq!(out2, "9 3 20 32\n");

    // 3. Inline asm: memory rvalue input, int->ptr output, single & multi global register outputs.
    #[cfg(target_arch = "x86_64")]
    {
        let asm_code = r#"
register long g_reg12 asm("r12");
register long g_reg13 asm("r13");
int main(void) {
    long a = 10;
    void *p = 0;
    long mem_out = 0;
    __asm__("mov %1, %0" : "=r"(p) : "r"(a));
    __asm__("mov %1, %0" : "=r"(mem_out) : "m"(a + 5));
    __asm__("mov $11, %0" : "=r"(g_reg12));
    __asm__("mov $12, %0; mov $13, %1" : "=r"(g_reg12), "=r"(g_reg13));
    return ((long)p == 10 && mem_out == 15 && g_reg12 == 12 && g_reg13 == 13) ? 0 : 1;
}
"#;
        let dir_asm = TempDir::new("c-inline-asm-ir");
        dir_asm.write("main.c", asm_code);
        let mf_asm = dir_asm.write(
            "project.json",
            r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["main.c"],"stdlib":false}"#,
        );
        let inp_asm = ProjectInput::from_manifest_file(mf_asm).expect("asm manifest");
        let ll_asm = dir_asm.path("asm.ll");
        Session::new()
            .build_native_artifact(
                &inp_asm,
                &ll_asm,
                &NativeBuildRequest {
                    emit: EmitKind::LlvmIr,
                    ..NativeBuildRequest::default()
                },
            )
            .unwrap_or_else(|e| panic!("inline asm IR lower failed: {:?}", e.diagnostics));
        assert!(
            fs::read_to_string(&ll_asm)
                .expect("asm ll")
                .contains("call ")
        );
    }
}

// TEST-V2-W10-10D-COV-C-SEMA-DECLS-01
#[test]
fn test_v2_w10_10d_cov_c_sema_decls_errors_and_transparent_union() {
    // 1. Missing field designator on complete struct & designator on non-record.
    let (ok1, d1) = check_c(
        "sema-bad-desig-missing",
        "c11",
        "struct S { int x; }; struct S s = { .missing = 1 }; int main(void) { return s.x; }\n",
    );
    assert!(!ok1 && !d1.is_empty(), "missing field designator must fail");

    let (ok2, d2) = check_c(
        "sema-bad-desig-scalar",
        "c11",
        "int x = { .field = 1 }; int main(void) { return x; }\n",
    );
    assert!(!ok2 && !d2.is_empty(), "designator on scalar must fail");

    // 2. GNU transparent_union compatible record, int, pointer, and NULL assignment.
    let tu = r#"
union __attribute__((__transparent_union__)) TU {
    int *p;
    int i;
};
union __attribute__((__transparent_union__)) TU2 {
    int *p;
    int i;
};
void take(union TU u) { (void)u; }
int main(void) {
    int x = 1;
    union TU u1 = &x;
    union TU u2 = 42;
    union TU u3 = (void *)0;
    take(&x);
    take(7);
    take(0);
    return (u1.i != 0 || u2.i == 42 || u3.p == 0) ? 0 : 1;
}
"#;
    let (ok_tu, d_tu) = check_c("sema-transparent-union", "gnu11", tu);
    assert!(ok_tu, "transparent_union check failed: {d_tu:?}");

    // 3. Deeply nested pointer declarator (> MAX_SEMA_DEPTH -> E-C-DEPTH-01).
    let mut stars = String::new();
    for _ in 0..300 {
        stars.push('*');
    }
    let deep = format!("int {stars}p; int main(void) {{ return 0; }}\n");
    let (ok_deep, d_deep) = check_c("sema-deep-ptr", "c11", &deep);
    assert!(
        !ok_deep && d_deep.iter().any(|(c, _)| c == "E-C-DEPTH-01"),
        "expected E-C-DEPTH-01 for >256 pointer depth, got {d_deep:?}"
    );
}

// TEST-V2-W10-10D-COV-PYTHON-01
#[test]
fn test_v2_w10_10d_cov_python_infer_float_cmp_and_non_utf8() {
    // 1. Float comparisons, BoolOp, IfExp, math.*, int/float/bool/abs/pow/Div/user call.
    let py_src = r#"
import math

def helper(x: float) -> float:
    return x + 1.0

def compute(a: int, b: float) -> int:
    q = a / 2
    p1 = pow(2, 3)
    p2 = pow(2, -1)
    ab = abs(-3.5)
    t1 = math.sqrt(9.0) + math.fabs(-1.0) + math.sin(0.0) + math.cos(0.0)
    t2 = math.floor(2.9) + math.ceil(2.1)
    cond = (a < b) and (a <= b) and (b > a) and (b >= a) and (b == b) and (a != b)
    flag = bool(cond or False)
    chosen = a if flag else int(p1)
    h = helper(float(chosen))
    return int(q + p2 + ab + t1 + h) + t2

print(compute(3, 5.5))
"#;
    let dir = TempDir::new("py-infer-10d");
    dir.write("main.py", py_src);
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
    let exe = dir.path("py_app");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| panic!("python build failed: {:?}", e.diagnostics));
    let run = Command::new(&exe).output().expect("run py binary");
    assert!(run.status.success(), "py binary failed: {:?}", run.status);
    let py_ref = Command::new("python3")
        .arg(dir.path("main.py"))
        .output()
        .expect("run python3");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&py_ref.stdout),
        "python native stdout must match python3"
    );

    // 2. Non-UTF-8 Python source fails closed with E-PY-LEX.
    let dir2 = TempDir::new("py-non-utf8");
    dir2.write("bad.py", b"def f(): return '\xff'\n");
    let manifest2 = dir2.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["bad.py"]}"#,
    );
    let input2 = ProjectInput::from_manifest_file(manifest2).expect("manifest 2");
    let snap = input2.capture_workspace().expect("capture workspace");
    let fe = PythonBridgeFrontend;
    let dep_interfaces = BTreeMap::new();
    let ctx = BridgeCompileContext {
        workspace: &snap,
        module: &snap.modules[0],
        target_triple: "x86_64-unknown-linux-gnu",
        sysroot: None,
        freestanding: false,
        opt_level: 0,
        debug: false,
        pic: false,
        lto: false,
        build_kind: BridgeBuildKind::Object,
        link_dirs: &[],
        link_libs: &[],
        sanitizers: &[],
        snapshot_id: &snap.snapshot.id,
        dep_interfaces: &dep_interfaces,
        shared_state: None,
        is_mixed: false,
        limits: DiagnosticLimits::default(),
    };
    let out = fe.compile_bridge(&ctx);
    assert!(
        out.diagnostics.items().iter().any(|d| d.code == "E-PY-LEX"),
        "expected E-PY-LEX for non-UTF-8 Python source, got {:?}",
        out.diagnostics.items()
    );
}

// TEST-V2-W10-10D-COV-TOOL-ENV-ERRORS-01
// Uses self-re-exec child processes so PATH/HOME overrides stay strictly isolated & instrumented.
#[test]
fn test_v2_w10_10d_cov_tool_env_error_paths() {
    if let Ok(mode) = std::env::var("UTINY_W10D_CHILD_MODE") {
        let dir = TempDir::new(&format!("child-{mode}"));
        match mode.as_str() {
            "py_bad_exit" | "py_bad_json" => {
                dir.write("main.py", "def main() -> int:\n    return 0\n");
                let manifest = dir.write(
                    "project.json",
                    r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
                );
                let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
                let chk = Session::new().check(&input);
                assert!(
                    !chk.ok && chk.diagnostics.iter().any(|d| d.code == "E-PY-TOOLCHAIN"),
                    "{mode}: expected E-PY-TOOLCHAIN, got {:?}",
                    chk.diagnostics
                );
            }
            "py_missing" => {
                dir.write("main.py", "def main() -> int:\n    return 0\n");
                let manifest = dir.write(
                    "project.json",
                    r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
                );
                let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
                let chk = Session::new().check(&input);
                assert!(
                    !chk.ok && chk.diagnostics.iter().any(|d| d.code == "E-PY-TOOLCHAIN"),
                    "py_missing: expected E-PY-TOOLCHAIN, got {:?}",
                    chk.diagnostics
                );
            }
            "rust_bad_cargo" => {
                dir.write(
                    "Cargo.toml",
                    "[package]\nname = \"bad\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
                );
                dir.write("src/lib.rs", "pub fn f() -> i32 { 1 }\n");
                let manifest = dir.write(
                    "project.json",
                    r#"{"language_profile":"rust2024/0.1","target":"native","files":["src/lib.rs"]}"#,
                );
                let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
                let err = Session::new()
                    .build_native_artifact(
                        &input,
                        &dir.path("out.o"),
                        &NativeBuildRequest {
                            emit: EmitKind::Object,
                            ..NativeBuildRequest::default()
                        },
                    )
                    .expect_err("rust_bad_cargo build must fail");
                assert!(
                    err.diagnostics.iter().any(|d| d.code == "E-RUST-COMPILE"),
                    "rust_bad_cargo: expected E-RUST-COMPILE, got {:?}",
                    err.diagnostics
                );
            }
            "go_no_home" => {
                dir.write("go.mod", "module example.com/nohome\ngo 1.24\n");
                dir.write("main.go", "package main\nfunc main() {}\n");
                let manifest = dir.write(
                    "project.json",
                    r#"{"language_profile":"go1/0.3","target":"native","files":["main.go"]}"#,
                );
                let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
                let chk = Session::new().check(&input);
                assert!(chk.ok, "go_no_home check failed: {:?}", chk.diagnostics);
            }
            other => panic!("unknown child mode: {other}"),
        }
        return;
    }

    let me = std::env::current_exe().expect("current_exe");
    let run_child = |mode: &str, path_override: Option<&str>, remove_home: bool| {
        let mut cmd = Command::new(&me);
        cmd.args([
            "--exact",
            "test_v2_w10_10d_cov_tool_env_error_paths",
            "--nocapture",
        ])
        .env("UTINY_W10D_CHILD_MODE", mode);
        if let Some(p) = path_override {
            cmd.env("PATH", p);
        }
        if remove_home {
            cmd.env_remove("HOME");
            cmd.env_remove("XDG_CACHE_HOME");
            let gocache = TempDir::new("go-cache-nohome");
            cmd.env("GOCACHE", &gocache.0);
            let out = cmd.output().expect("spawn child");
            assert!(
                out.status.success(),
                "child {mode} failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let out = cmd.output().expect("spawn child");
        assert!(
            out.status.success(),
            "child {mode} failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let fake_py_exit = TempDir::new("fake-py-exit");
    let script1 = fake_py_exit.write("python3", "#!/bin/sh\necho boom >&2\nexit 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script1, fs::Permissions::from_mode(0o755)).unwrap();
    }
    run_child("py_bad_exit", Some(fake_py_exit.0.to_str().unwrap()), false);

    let fake_py_json = TempDir::new("fake-py-json");
    let script2 = fake_py_json.write("python3", "#!/bin/sh\necho '{not-json'\nexit 0\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script2, fs::Permissions::from_mode(0o755)).unwrap();
    }
    run_child("py_bad_json", Some(fake_py_json.0.to_str().unwrap()), false);

    let empty_bin = TempDir::new("empty-bin");
    run_child("py_missing", Some(empty_bin.0.to_str().unwrap()), false);

    let fake_cargo = TempDir::new("fake-cargo");
    let rustc_sh = fake_cargo.write("rustc", "#!/bin/sh\necho 'rustc 1.85.0'\nexit 0\n");
    let cargo_sh = fake_cargo.write("cargo", "#!/bin/sh\necho 'plain failure' >&2\nexit 101\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&rustc_sh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&cargo_sh, fs::Permissions::from_mode(0o755)).unwrap();
    }
    run_child(
        "rust_bad_cargo",
        Some(fake_cargo.0.to_str().unwrap()),
        false,
    );

    run_child("go_no_home", None, true);
}

// TEST-V2-W10-10D-COV-DRIVER-AND-BACKEND-01
#[test]
fn test_v2_w10_10d_cov_graph_artifact_io_and_bitcast_mismatch() {
    // 1. `build_dependency_graph` success and error path
    let dir = TempDir::new("driver-graph");
    dir.write("a.c", "int fa(void) { return 1; }\n");
    dir.write(
        "main.c",
        "extern int fa(void); int main(void) { return fa(); }\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{
            "schema_version": 2,
            "abi": "utiny.abi.v1",
            "language_profile": "c11-native/0.5",
            "target": "native",
            "target_triple": "x86_64-unknown-linux-gnu",
            "modules": [
                {"id": "a", "language_profile": "c11-native/0.5", "files": ["a.c"]},
                {"id": "main", "language_profile": "c11-native/0.5", "files": ["main.c"], "imports": [{"symbol": "fa", "module": "a"}]}
            ],
            "entry_module": "main"
        }"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
    let snap = input.capture_workspace().expect("capture workspace");
    let graph = build_dependency_graph("c11-native/0.5", &snap).expect("graph ok");
    let mut cyc_graph = graph.clone();
    cyc_graph
        .cycles
        .push(vec!["a".to_owned(), "b".to_owned(), "a".to_owned()]);
    let txt = cyc_graph.to_text();
    assert!(
        txt.contains("cycle: a -> b -> a"),
        "expected cycle formatting in graph text: {txt}"
    );
    let mut bad_snap = snap.clone();
    bad_snap.snapshot.files.clear();
    if let Some(m) = bad_snap.modules.first_mut() {
        m.files = vec!["missing_file.c".to_owned()];
    }
    let bad_graph = build_dependency_graph("c11-native/0.5", &bad_snap)
        .expect("graph builder records node even when snapshot file bytes are absent");
    assert!(bad_graph.to_text().contains("missing_file.c"));

    // 2. `artifact_io` write errors: parent is a regular file & target is a non-empty dir.
    let file_parent = dir.write("blocker", "not a dir");
    let bad_out = file_parent.join("app");
    let req_exe = NativeBuildRequest {
        emit: EmitKind::Executable,
        ..NativeBuildRequest::default()
    };
    let err_tc = Session::new()
        .build_native_artifact(&input, &bad_out, &req_exe)
        .expect_err("file parent must fail toolchain output dir");
    assert!(
        err_tc
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED" || d.code == "E-NATIVE-WRITE"),
        "expected output dir failure, got {:?}",
        err_tc.diagnostics
    );

    let req_ir = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        ..NativeBuildRequest::default()
    };
    let err1 = Session::new()
        .build_native_artifact(&input, &bad_out, &req_ir)
        .expect_err("file parent must fail publish_with_mode");
    assert!(
        err1.diagnostics.iter().any(|d| d.code == "E-NATIVE-WRITE"),
        "expected E-NATIVE-WRITE, got {:?}",
        err1.diagnostics
    );

    let dir_target = dir.path("out_is_dir");
    dir.write("out_is_dir/keep", "nonempty");
    let err2 = Session::new()
        .build_native_artifact(&input, &dir_target, &req_ir)
        .expect_err("dir target must fail rename");
    assert!(
        err2.diagnostics.iter().any(|d| d.code == "E-NATIVE-WRITE"),
        "expected E-NATIVE-WRITE, got {:?}",
        err2.diagnostics
    );

    // 3. LTO emits: LlvmIr, Object, StaticLib
    let lto_ll = dir.path("out.ll");
    Session::new()
        .build_native_artifact(
            &input,
            &lto_ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                lto: true,
                opt_level: 2,
                ..NativeBuildRequest::default()
            },
        )
        .expect("lto llvm-ir");
    assert!(
        fs::read_to_string(&lto_ll)
            .expect("read ll")
            .contains("define")
    );

    let lto_obj = dir.path("out.o");
    Session::new()
        .build_native_artifact(
            &input,
            &lto_obj,
            &NativeBuildRequest {
                emit: EmitKind::Object,
                lto: true,
                opt_level: 2,
                ..NativeBuildRequest::default()
            },
        )
        .expect("lto obj");
    assert!(fs::metadata(&lto_obj).expect("stat obj").len() > 0);

    let lto_a = dir.path("libout.a");
    Session::new()
        .build_native_artifact(
            &input,
            &lto_a,
            &NativeBuildRequest {
                emit: EmitKind::StaticLib,
                lto: true,
                opt_level: 2,
                ..NativeBuildRequest::default()
            },
        )
        .expect("lto staticlib");
    assert!(fs::metadata(&lto_a).expect("stat a").len() > 0);

    // 4. LLVM emitter: BitCast ptr<->i64, aggregate BitCast struct{i32,i32}->i64,
    //    8-byte struct VaArg, and wasm32 BitCast size mismatch (E-NATIVE-UNSUPPORTED-TYPE).
    let mut b = SsaModuleBuilder::new("bitcast-and-vaarg", "x86_64-unknown-linux-gnu");
    let pair_ty = b.intern_type(utiny_compiler::ir::ssa::SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I32],
        packed: false,
    });
    let mut f = b.begin_function(
        "bitcast_mix",
        Linkage::External,
        CallingConv::C,
        vec![
            ("p", SsaTypeTable::PTR),
            ("s", pair_ty),
            ("ap", SsaTypeTable::PTR),
        ],
        SsaTypeTable::I64,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let p = f.param_value(0);
    let s = f.param_value(1);
    let ap = f.param_value(2);
    let p_as_i64 = f.emit(
        entry,
        SsaTypeTable::I64,
        Inst::BitCast {
            val: p,
            to: SsaTypeTable::I64,
        },
    );
    let _back_ptr = f.emit(
        entry,
        SsaTypeTable::PTR,
        Inst::BitCast {
            val: p_as_i64,
            to: SsaTypeTable::PTR,
        },
    );
    let agg_i64 = f.emit(
        entry,
        SsaTypeTable::I64,
        Inst::BitCast {
            val: s,
            to: SsaTypeTable::I64,
        },
    );
    let _va_pair = f.emit(entry, pair_ty, Inst::VaArg { ap, ty: pair_ty });
    f.terminate(entry, Term::Ret(Some(agg_i64)));
    b.finish_function(f);
    let verified = verify_ssa(b.finish()).expect("valid bitcast/vaarg module");
    let emitted = emit_ssa_module(&verified, &EmitOpts::default()).expect("emit ok on x86_64");
    assert!(emitted.llvm_ir.contains("ptrtoint") && emitted.llvm_ir.contains("inttoptr"));
    assert!(emitted.llvm_ir.contains("= alloca ") && emitted.llvm_ir.contains("= load i64,"));

    let mut vb = SsaModuleBuilder::new("vaarg-wasm", "wasm32-unknown-unknown");
    let vpair = vb.intern_type(utiny_compiler::ir::ssa::SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I32],
        packed: false,
    });
    let mut vf = vb.begin_function(
        "va_pair",
        Linkage::External,
        CallingConv::C,
        vec![("ap", SsaTypeTable::PTR)],
        vpair,
        false,
    );
    let ventry = vf.new_block("entry");
    vf.set_entry(ventry);
    let vap = vf.param_value(0);
    let vp = vf.emit(ventry, vpair, Inst::VaArg { ap: vap, ty: vpair });
    vf.terminate(ventry, Term::Ret(Some(vp)));
    vb.finish_function(vf);
    let v_verified = verify_ssa(vb.finish()).expect("valid wasm32 va_arg module");
    let v_emitted = emit_ssa_module(&v_verified, &EmitOpts::default()).expect("wasm32 va_arg emit");
    assert!(v_emitted.llvm_ir.contains("va_arg ptr"));

    let wasm_opts = EmitOpts {
        target_triple: Some("wasm32-unknown-unknown".to_owned()),
        ..EmitOpts::default()
    };
    let wasm_err = emit_ssa_module(&verified, &wasm_opts)
        .expect_err("ptr<->i64 bitcast must fail size check on wasm32");
    assert!(
        wasm_err
            .items()
            .iter()
            .any(|d| d.code == "E-NATIVE-UNSUPPORTED-TYPE"),
        "expected E-NATIVE-UNSUPPORTED-TYPE, got {:?}",
        wasm_err.items()
    );
}

// TEST-V2-W10-10D-COV-C-SEMAS-AND-PY-01
#[test]
fn test_v2_w10_10d_cov_c_builtins_exprs_and_py_void_return() {
    // 1. C const_eval builtins (`__builtin_clzll`), null-ptr logical const expr, `_Alignof(expr)`,
    //    and sema error paths (`__builtin_bit_cast` size mismatch, `offsetof` bitfield/bad, `.` on int).
    let (ok_c, diags_c) = check_c(
        "c-const-alignof",
        "gnu11",
        r#"
_Static_assert(__builtin_clzll(1ULL) == 63, "clzll");
_Static_assert(__builtin_ctzll(8ULL) == 3, "ctzll");
int *g_null1 = (0 && 1) ? 0 : 0;
int *g_null2 = (0 || 0) ? 0 : 0;
int main(void) {
    int x = 5;
    int al = _Alignof(x);
    int gen = _Generic(x, int: 1, default: 2);
    return al > 0 && gen == 1 && g_null1 == g_null2 ? 0 : 1;
}
"#,
    );
    assert!(ok_c, "c-const-alignof failed: {diags_c:?}");

    let (ok_bc, d_bc) = check_c(
        "c-bitcast-mismatch",
        "gnu11",
        "int main(void) { return __builtin_bit_cast(long long, 1); }\n",
    );
    assert!(
        !ok_bc && !d_bc.is_empty(),
        "bit_cast size mismatch must fail"
    );

    let (ok_off, d_off) = check_c(
        "c-offsetof-errors",
        "c11",
        r#"
#include <stddef.h>
struct BF { int a : 3; int b; };
int main(void) {
    size_t x = offsetof(struct BF, a);
    size_t y = offsetof(int, foo);
    size_t z = offsetof(struct BF, missing);
    return (int)(x + y + z);
}
"#,
    );
    assert!(!ok_off && !d_off.is_empty(), "invalid offsetof must fail");

    let (ok_dot, d_dot) = check_c(
        "c-dot-on-int",
        "c11",
        "int main(void) { int x = 1; return x.foo; }\n",
    );
    assert!(
        !ok_dot && d_dot.iter().any(|(c, _)| c == "E-TYPE-UNKNOWN-FIELD"),
        "expected E-TYPE-UNKNOWN-FIELD, got {d_dot:?}"
    );

    // 2. Python void/implicit None return + C/Python bridge edge cases.
    let dir = TempDir::new("py-void-10d");
    dir.write(
        "main.py",
        "def noop(x: int) -> None:\n    if x > 0:\n        return\n    y = x + 1\n    if y < 0:\n        return\nnoop(1)\nprint(7)\n",
    );
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
    let exe = dir.path("py_void");
    Session::new()
        .build_native_artifact(
            &input,
            &exe,
            &NativeBuildRequest {
                emit: EmitKind::Executable,
                ..NativeBuildRequest::default()
            },
        )
        .expect("py void build");
    let run = Command::new(&exe).output().expect("run py void");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7\n");

    // 3. IR verifier FpTrunc/FpExt/BitCast error coverage.
    let mut b = SsaModuleBuilder::new("bad-casts", "x86_64-unknown-linux-gnu");
    let mut f = b.begin_function(
        "bad",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I64,
        false,
    );
    let entry = f.new_block("entry");
    f.set_entry(entry);
    let x = f.param_value(0);
    let _t1 = f.emit(
        entry,
        SsaTypeTable::F32,
        Inst::FpCast {
            op: utiny_compiler::ir::ssa::FpCastOp::FpTrunc,
            val: x,
            to: SsaTypeTable::F32,
        },
    );
    let _t2 = f.emit(
        entry,
        SsaTypeTable::F64,
        Inst::FpCast {
            op: utiny_compiler::ir::ssa::FpCastOp::FpExt,
            val: x,
            to: SsaTypeTable::F64,
        },
    );
    let t3 = f.emit(
        entry,
        SsaTypeTable::I64,
        Inst::BitCast {
            val: x,
            to: SsaTypeTable::I64,
        },
    );
    f.terminate(entry, Term::Ret(Some(t3)));
    b.finish_function(f);
    let err = verify_ssa(b.finish()).expect_err("invalid casts must fail verify_ssa");
    assert!(
        err.items().iter().any(|d| d.code == "E-SSA-TYPE"),
        "expected E-SSA-TYPE, got {:?}",
        err.items()
    );
}

// TEST-V2-W10-10D-COV-PY-AOT-AND-MIXED-LTO-01
#[test]
fn test_v2_w10_10d_cov_python_aot_infer_and_mixed_cpp_lto() {
    // 1. Pure AOT Python SSA lowering (assert `!out.ssa_modules.is_empty()`) hitting
    //    `infer_scalar_ty_with` and float `FCmp` comparisons.
    let py_aot = r#"
import math

def inc_f(x: float) -> float:
    return x + 1.0

def run_all(a: int, b: float) -> float:
    bn = not False
    dv = a / 2
    pw_neg = 2 ** -1
    pw_bi = pow(2, -1)
    bo = (True and False) or (a < b)
    ie = 1.5 if bo else 2.5
    m1 = math.sqrt(4.0)
    m2 = math.fabs(-2.0)
    m3 = math.sin(0.0)
    m4 = math.cos(0.0)
    m5 = math.floor(2.9)
    m6 = math.ceil(2.1)
    vi = int(m1)
    vf = float(vi)
    vb = bool(bn)
    va = abs(-1.5)
    hu = inc_f(vf)
    cmps = 0
    if b == b:
        cmps = cmps + 1
    if a != b:
        cmps = cmps + 1
    if a < b:
        cmps = cmps + 1
    if a <= b:
        cmps = cmps + 1
    if b > a:
        cmps = cmps + 1
    if b >= a:
        cmps = cmps + 1
    flag_i = 1 if vb else 0
    return dv + pw_neg + pw_bi + ie + m1 + m2 + m3 + m4 + m5 + m6 + va + hu + cmps + flag_i

def main() -> int:
    return int(run_all(3, 5.5))
"#;
    let dir_py = TempDir::new("py-aot-10d");
    dir_py.write("main.py", py_aot);
    let mf_py = dir_py.write(
        "project.json",
        r#"{"language_profile":"python","target":"native","files":["main.py"]}"#,
    );
    let inp_py = ProjectInput::from_manifest_file(mf_py).expect("py manifest");
    let snap_py = inp_py.capture_workspace().expect("py snapshot");
    let fe_py = PythonBridgeFrontend;
    let dep_if = BTreeMap::new();
    let py_ctx = BridgeCompileContext {
        workspace: &snap_py,
        module: &snap_py.modules[0],
        target_triple: "x86_64-unknown-linux-gnu",
        sysroot: None,
        freestanding: false,
        opt_level: 0,
        debug: false,
        pic: false,
        lto: false,
        build_kind: BridgeBuildKind::Object,
        link_dirs: &[],
        link_libs: &[],
        sanitizers: &[],
        snapshot_id: &snap_py.snapshot.id,
        dep_interfaces: &dep_if,
        shared_state: None,
        is_mixed: false,
        limits: DiagnosticLimits::default(),
    };
    let py_out = fe_py.compile_bridge(&py_ctx);
    assert!(
        !py_out.ssa_modules.is_empty(),
        "expected pure AOT SSA module from Python bridge, diags={:?}",
        py_out.diagnostics.items()
    );
    let py_ir = emit_ssa_module(&py_out.ssa_modules[0], &EmitOpts::default()).expect("emit py ir");
    for pred in [
        "fcmp oeq", "fcmp une", "fcmp olt", "fcmp ole", "fcmp ogt", "fcmp oge",
    ] {
        assert!(
            py_ir.llvm_ir.contains(pred),
            "expected `{pred}` in Python AOT IR:\n{}",
            py_ir.llvm_ir
        );
    }

    // 2. Mixed C + C++ LTO emitting LlvmIr, Object, StaticLib (hits `artifact_io.rs:801-811`).
    let dir_mix = TempDir::new("mixed-cpp-c-lto");
    dir_mix.write(
        "main.c",
        "extern int cpp_add(int a, int b);\nint main(void) { return cpp_add(19, 23) == 42 ? 0 : 1; }\n",
    );
    dir_mix.write(
        "lib.cpp",
        "extern \"C\" int cpp_add(int a, int b) { return a + b; }\n",
    );
    let mf_mix = dir_mix.write(
        "project.json",
        r#"{
            "schema_version": 2,
            "abi": "utiny.abi.v1",
            "language_profile": "c11-native/0.5",
            "target": "native",
            "target_triple": "x86_64-unknown-linux-gnu",
            "entry_module": "c_app",
            "modules": [
                {"id": "c_app", "language_profile": "c11-native/0.5", "files": ["main.c"]},
                {"id": "cpp_lib", "language_profile": "cpp20/0.1", "files": ["lib.cpp"]}
            ]
        }"#,
    );
    let inp_mix = ProjectInput::from_manifest_file(mf_mix).expect("mixed manifest");
    for (emit, name) in [
        (EmitKind::LlvmIr, "mix.ll"),
        (EmitKind::Object, "mix.o"),
        (EmitKind::StaticLib, "libmix.a"),
    ] {
        let out_p = dir_mix.path(name);
        Session::new()
            .build_native_artifact(
                &inp_mix,
                &out_p,
                &NativeBuildRequest {
                    emit,
                    lto: true,
                    opt_level: 2,
                    ..NativeBuildRequest::default()
                },
            )
            .unwrap_or_else(|e| panic!("mixed LTO {name} failed: {:?}", e.diagnostics));
        assert!(fs::metadata(&out_p).expect("stat").len() > 0);
    }
}
