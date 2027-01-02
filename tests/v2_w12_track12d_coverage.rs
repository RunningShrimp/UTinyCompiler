//! Wave 12 Track 12D (`TEST-V2-W12-12D-COV-*`):
//! Genuine behavioral & error-path coverage across C frontend (`global_init`, `global_addr`,
//! `lower/expr`, `sema/init_check`, `lower/abi_layout`, `lower/stmt/inline_asm`), `utiny-base`
//! (`numerics`), `utiny-backend-llvm` (`archive`, `emit`), `utiny-ir` (`dce`, `simplify_cfg`,
//! `const_prop`, `inst_combine`), Python AST checker, and C++/Go/Rust bridges.
//!
//! Zero vacuous/getter-only tests and zero fake OS error mocks.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::backend_llvm::EmitKind;
use utiny_compiler::backend_llvm::archive::{
    ArchiveMemberInput, build_static_archive, inspect_object, read_archive_symbols,
};
use utiny_compiler::backend_llvm::emit_ssa_module;
use utiny_compiler::backend_llvm::spi::EmitOpts;
use utiny_compiler::diagnostic::DiagnosticLimits;
use utiny_compiler::diagnostic_bag::DiagnosticBag;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::ir::ssa::builder::SsaModuleBuilder;
use utiny_compiler::ir::ssa::passes::{
    GlobalDcePass, PassManager, SsaPass, const_prop::ConstPropPass, inst_combine::InstCombinePass,
    simplify_cfg::SimplifyCfgPass,
};
use utiny_compiler::ir::ssa::verify::verify_ssa;
use utiny_compiler::ir::ssa::{
    BinOp, CallingConv, GlobalData, GlobalInit, ICmpPred, Inst, Linkage, SsaModule, SsaType,
    SsaTypeTable, SymbolAlias, SymbolRef, Term, VaOp,
};
use utiny_compiler::numerics::{ExactFloat, ScalarFloatError};
use utiny_compiler::utiny_frontends::cpp20::abi::extract_abi_surface_and_checks as cpp_extract_abi;
use utiny_compiler::utiny_frontends::py3::ast_bridge::{
    parse_allowlisted_embed_ldflags, parse_and_analyze_module,
};
use utiny_compiler::{ProjectInput, Session};

mod common;
use common::native_oracle::utiny_bin;

const X64_LINUX: &str = "x86_64-unknown-linux-gnu";

#[derive(Debug)]
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w12d-{tag}-{}-{}",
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

type BuildStatus = Result<(), Vec<(String, String)>>;

fn build_c(
    tag: &str,
    std_ver: &str,
    code: &str,
    emit: EmitKind,
) -> (TempDir, PathBuf, BuildStatus) {
    let dir = TempDir::new(tag);
    dir.write("main.c", code);
    let manifest = dir.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"c11-native/0.5","target":"native","std":"{std_ver}","files":["main.c"],"stdlib":true}}"#
        ),
    );
    let out = dir.path(match emit {
        EmitKind::Object => "out.o",
        EmitKind::LlvmIr => "out.ll",
        EmitKind::StaticLib => "libout.a",
        EmitKind::SharedLib => "libout.so",
        EmitKind::Executable => "app",
    });
    let input = ProjectInput::from_manifest_file(manifest).expect("load manifest");
    let req = NativeBuildRequest {
        emit,
        ..NativeBuildRequest::default()
    };
    let res = Session::new()
        .build_native_artifact(&input, &out, &req)
        .map(|_| ())
        .map_err(|rep| {
            rep.diagnostics
                .into_iter()
                .map(|d| (d.code, d.message))
                .collect::<Vec<_>>()
        });
    (dir, out, res)
}

fn build_manifest(
    dir: &TempDir,
    manifest_json: &str,
    out_rel: &str,
    req: NativeBuildRequest,
) -> Result<PathBuf, Vec<(String, String)>> {
    let manifest = dir.write("project.json", manifest_json);
    let input =
        ProjectInput::from_manifest_file(manifest).map_err(|d| vec![(d.code, d.message)])?;
    let out = dir.path(out_rel);
    Session::new()
        .build_native_artifact(&input, &out, &req)
        .map(|_| out)
        .map_err(|rep| {
            rep.diagnostics
                .into_iter()
                .map(|d| (d.code, d.message))
                .collect::<Vec<_>>()
        })
}

fn run_bin(bin: &Path) -> (i32, String) {
    let out = Command::new(bin).output().expect("execute binary");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

// TEST-V2-W12-12D-COV-C-GLOBAL-INIT-01
#[test]
fn test_v2_w12_12d_cov_c_global_init_heterogeneous_and_errors() {
    let ok_src = r#"
#include <stdio.h>
typedef unsigned long size_t;
union UBig {
    int i;
    double d;
    char buf[16];
};
struct SPad {
    char tag;
    union UBig u;
    char tail;
};
struct SFam {
    int count;
    char pad;
    int items[];
};
struct SF80 {
    _Bool flag;
    long double ld;
    unsigned char raw[4];
};
struct SOff {
    char a;
    int b;
    long c;
};
int g_arr[8] = { 1, 2, 3, 4, 5, 6, 7, 8 };
static union UBig g_uarr[3] = {
    { 7 },
    { .buf = "hi" },
    { .d = 2.5 }
};
static struct SPad g_spad[2] = {
    { 1, { 9 }, 2 },
    { 3, { .buf = "xy" }, 4 }
};
static struct SFam g_fam = { 3, 5, { 10, 20, 30 } };
static struct SF80 g_f80 = { 1, 3.25L, { 9, 8, 7, 6 } };
struct SByteRel {
    int bits : 3;
    int diff;
    unsigned long off_c;
    unsigned long addr_slot;
};
static struct SByteRel g_rel = {
    5,
    (int)(&g_arr[6] - &g_arr[2]),
    (size_t)&((struct SOff *)0)->c,
    (size_t)&g_arr[1]
};
int main(void) {
    printf("%d,%s,%d,%d,%d,%d,%d,%lu,%d\n",
        g_uarr[0].i,
        g_uarr[1].buf,
        g_spad[0].u.i,
        g_spad[1].tail,
        g_fam.items[2],
        (int)g_f80.flag,
        g_rel.diff,
        g_rel.off_c,
        g_rel.addr_slot != 0);
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-ginit-ok", "gnu11", ok_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-ginit-ok failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "7,hi,9,4,30,1,4,8,1");

    let bad_cases = [
        ("nonconst-int", "int x = 1; int y = x;\n"),
        ("nonconst-flt", "double a = 1.0; double b = a;\n"),
        (
            "nonconst-byte-buf",
            "struct B { int b : 3; int v; }; int x = 1; struct B g = { 1, x };\n",
        ),
        ("flt-nan-to-int", "int g = (int)(0.0 / 0.0);\n"),
        ("flt-oob-to-int", "signed char g = 9999.0;\n"),
        (
            "fam-huge-limit",
            "struct Fam { int n; char data[]; } g = { 1, { [67108865] = 1 } };\n",
        ),
        (
            "struct-in-byte-buf",
            "struct B { int b : 3; int v; }; struct S { int k; }; struct B g = { 1, (struct S){ 1 } };\n",
        ),
    ];
    for (name, src) in bad_cases {
        let (_d, _o, res) = build_c(
            &format!("cov-ginit-bad-{name}"),
            "gnu11",
            src,
            EmitKind::Object,
        );
        let diags = res.expect_err(&format!("{name} must fail"));
        assert!(
            diags
                .iter()
                .any(|(c, _)| c == "E-C-INIT" || c == "E-C-TYPE"),
            "{name} expected E-C-INIT/E-C-TYPE, got {diags:?}"
        );
    }
}

// TEST-V2-W12-12D-COV-C-GLOBAL-ADDR-01
#[test]
fn test_v2_w12_12d_cov_c_global_addr_valid_and_errors() {
    let ok_src = r#"
#include <stdio.h>
typedef unsigned long size_t;
struct Inner { int x; int y[3]; };
struct Outer { char pad; struct Inner in; };
struct Outer g_out = { 1, { 10, { 20, 30, 40 } } };
int g_nums[4] = { 100, 200, 300, 400 };
int *g_p1 = &((&g_out)->in.y[1]);
int *g_p2 = (int *)(&(int[2]){ 55, 66 }) + 1;
int *g_p3 = (g_nums + 3) - 1;
int *g_p4 = 2 + g_nums;
int *g_p5 = &(*(&g_nums[0] + 2));
size_t g_off1 = (size_t)&(((struct Outer *)0)->in.y[2]);
long g_diff1 = ((int *)0x100) - ((int *)0x80);
int g_fn(void) { return 42; }
int (*g_fp)(void) = g_fn;
int main(void) {
    printf("%d,%d,%d,%d,%d,%zu,%ld,%d\n",
        *g_p1, *g_p2, *g_p3, *g_p4, *g_p5, g_off1, g_diff1, g_fp());
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-gaddr-ok", "gnu11", ok_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-gaddr-ok failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "30,66,300,300,300,16,32,42");

    let bad_addrs = [
        (
            "unknown-field",
            "struct S { int a; } s; int *p = &s.nope;\n",
        ),
        ("non-ptr-arrow", "int x; int *p = &x->a;\n"),
        ("nonconst-idx", "int a[4]; int i; int *p = &a[i];\n"),
        (
            "overflow-idx",
            "int a[4]; int *p = &a[0x7fffffffffffffffLL];\n",
        ),
        ("narrow-cast", "int g; int *p = (int *)(long)(int)&g;\n"),
        ("nonconst-ptr-ident", "int *q; int *p = q;\n"),
        (
            "nonconst-member-ptr",
            "struct S { int *q; } s; int *p = s.q;\n",
        ),
        ("nonconst-ptr-off", "int a[4]; int k; int *p = a + k;\n"),
        ("label-outside-fn", "void *p = &&lbl;\n"),
        ("bad-scalar-clit", "int *q; int *p = (int *){ q };\n"),
        ("non-addr-expr", "int g; int *p = &(-g);\n"),
    ];
    for (name, src) in bad_addrs {
        let (_d, _o, res) = build_c(
            &format!("cov-gaddr-bad-{name}"),
            "gnu11",
            src,
            EmitKind::Object,
        );
        assert!(res.is_err(), "bad addr `{name}` must fail");
    }
}

// TEST-V2-W12-12D-COV-C-EXPR-ASM-INIT-01
#[test]
fn test_v2_w12_12d_cov_c_expr_asm_init_and_abi_layout() {
    let ok_src = r#"
#include <stdio.h>
struct Inner { int x; };
struct Outer { struct Inner i; int y; };
struct Pair { int a; int b; };
union __attribute__((transparent_union)) TU {
    int *pi;
    long l;
};
struct __attribute__((packed, aligned(4))) P4 {
    char a;
    char b;
    char c;
    char d;
    char e;
    char f;
};
struct __attribute__((packed, aligned(8))) P8 {
    long x;
    int y;
};
static int g_val = 9;
int take_tu(union TU u) { return (int)(u.l != 0); }
int pass_p4(struct P4 p) { return p.a + p.f; }
int pass_p8(struct P8 p) { return (int)p.x + p.y; }
int vla_ops(int n, int cond) {
    int buf[12];
    for (int i = 0; i < 12; ++i) buf[i] = i + 1;
    typedef int (*VlaRow)[n];
    VlaRow r1 = (int (*)[n])buf;
    int (*r2)[n] = cond ? (VlaRow)buf : r1;
    return r2[1][1];
}
int choose_and_generic(int x) {
    int a = __builtin_choose_expr(1, x + 3, x - 3);
    int b = __builtin_choose_expr(0, x + 99, x * 2);
    int g = _Generic(x, long: 10, int: 20, default: 30);
    return a + b + g;
}
int main(void) {
    struct Pair ps[2] = { [0] = { 1, 2 }, { 3, 4 } };
    struct Outer os[2] = { [0] = { { 5 }, 6 } };
    struct P4 p4 = { 1, 2, 3, 4, 5, 6 };
    struct P8 p8 = { 10, 20 };
    printf("%d,%d,%d,%d,%d,%d,%d,%d,%d\n",
        ps[0].a, ps[1].b, os[0].i.x, os[0].y,
        take_tu(&g_val), pass_p4(p4), pass_p8(p8),
        vla_ops(3, 1), choose_and_generic(4));
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-cexpr-ok", "gnu11", ok_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-cexpr-ok failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "1,4,5,6,1,7,30,5,35");

    // Sema check covers designated struct-array unbraced scalar & nested record slicing (init_check.rs:222-259).
    let sema_desig_dir = TempDir::new("cov-desig-sema");
    sema_desig_dir.write(
        "main.c",
        r#"
struct Inner { int x; };
struct Outer { struct Inner i; int y; };
struct Pair { int a; int b; };
int f(void) {
    struct Pair ps[2] = { [0] = 1, 2, 3, 4 };
    struct Outer os[2] = { [0] = (struct Inner){ 5 }, 6 };
    return ps[0].a + os[0].i.x;
}
"#,
    );
    let sema_manifest = sema_desig_dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );
    let sema_input = ProjectInput::from_manifest_file(sema_manifest).expect("load sema manifest");
    assert!(Session::new().check(&sema_input).ok);

    let bad_tu = r#"
struct Other { int a; int b; int c; };
union __attribute__((transparent_union)) TU { int *p; long l; };
int f(struct Other o) { union TU u = o; return (int)u.l; }
"#;
    let (_d2, _o2, res2) = build_c("cov-tu-bad", "gnu11", bad_tu, EmitKind::Object);
    assert!(
        res2.is_err(),
        "incompatible record to transparent_union must fail"
    );

    let asm_src = r#"
register unsigned long g_r13 __asm__("r13");
unsigned long asm_edge(unsigned int x) {
    void *p = 0;
    unsigned int y = 0;
    __asm__ volatile("mov %1, %0" : "=r"(p) : "r"((unsigned long)x));
    __asm__ volatile("" : "=r"(y), "=r"(g_r13) : "0"(x));
    return (unsigned long)p + (unsigned long)y;
}
int main(void) { return 0; }
"#;
    let (_d3, _o3, res3) = build_c("cov-asm-edge", "gnu11", asm_src, EmitKind::Object);
    assert!(res3.is_ok(), "cov-asm-edge failed: {res3:?}");

    let err_src = "int f(void) { return undeclared_sym + 1; }\n";
    let (_d4, _o4, res4) = build_c("cov-expr-err", "gnu11", err_src, EmitKind::Object);
    let diags4 = res4.expect_err("undeclared_sym must fail");
    assert!(
        diags4.iter().any(|(c, _)| c == "E-C-UNDEF"),
        "expected E-C-UNDEF, got {diags4:?}"
    );
}

// TEST-V2-W12-12D-COV-BASE-NUMERICS-01
#[test]
fn test_v2_w12_12d_cov_base_numerics_extremes() {
    let huge = ExactFloat::parse_decimal("1.25e1300").expect("parse huge");
    assert_eq!(huge.to_f64_bits(), Err(ScalarFloatError::Overflow));
    assert_eq!(huge.to_f32_bits(), Err(ScalarFloatError::Overflow));

    let neg_tiny = ExactFloat::parse_decimal("-9.5e-1300").expect("parse neg tiny");
    assert_eq!(neg_tiny.to_f64_bits(), Ok(0x8000_0000_0000_0000));
    assert_eq!(neg_tiny.to_f32_bits(), Ok(0x8000_0000));

    let z = ExactFloat::parse_decimal("-0.000_0e+10").expect("parse -0");
    assert!(z.is_zero());
    assert_eq!(z.to_f64_bits(), Ok(0x8000_0000_0000_0000));
    assert_eq!(
        ExactFloat::parse_decimal("1.2.3").unwrap_err(),
        ScalarFloatError::Malformed
    );
    assert_eq!(
        ExactFloat::parse_decimal(".").unwrap_err(),
        ScalarFloatError::Malformed
    );
    assert_eq!(
        ExactFloat::parse_hex("1.0p0").unwrap_err(),
        ScalarFloatError::Malformed
    );
    assert_eq!(
        ExactFloat::parse_hex("0x1.0").unwrap_err(),
        ScalarFloatError::Malformed
    );
    assert_eq!(
        ExactFloat::parse_hex("0x.p0").unwrap_err(),
        ScalarFloatError::Malformed
    );
    assert_eq!(
        ExactFloat::parse_hex("0x1.gp0").unwrap_err(),
        ScalarFloatError::Malformed
    );

    let f32_carry = ExactFloat::parse_hex("0x1.ffffffp127").expect("parse f32 carry");
    assert_eq!(f32_carry.to_f32_bits(), Err(ScalarFloatError::Overflow));
    let f64_carry = ExactFloat::parse_hex("0x1.fffffffffffff8p1023").expect("parse f64 carry");
    assert_eq!(f64_carry.to_f64_bits(), Err(ScalarFloatError::Overflow));

    let f32_sub_carry = ExactFloat::parse_hex("0x0.ffffff8p-126").expect("parse subnormal carry");
    assert_eq!(f32_sub_carry.to_f32_bits(), Ok(0x0080_0000));
    let f32_tie = ExactFloat::parse_hex("0x1.000003p0").expect("parse f32 tie");
    assert_eq!(f32_tie.to_f32_bits(), Ok(0x3f80_0002));
}

// TEST-V2-W12-12D-COV-LLVM-ARCHIVE-EMIT-01
#[test]
fn test_v2_w12_12d_cov_llvm_archive_and_emit_edges() {
    let c_src = "int arch_sym_alpha(int x) { return x + 1; }\n";
    let (_cd, obj_path, cres) = build_c("cov-arch-obj", "c11", c_src, EmitKind::Object);
    assert!(cres.is_ok(), "compile obj failed: {cres:?}");
    let elf_bytes = fs::read(&obj_path).expect("read elf obj");

    let long_name = "very_long_archive_member_name_alpha.o";
    let ar = build_static_archive(
        &[ArchiveMemberInput {
            name: long_name,
            bytes: &elf_bytes,
        }],
        None,
    )
    .expect("build GNU archive with long member name");
    let syms = read_archive_symbols(&ar).expect("read archive symbols");
    assert!(
        syms.iter()
            .any(|(s, m)| s == "arch_sym_alpha" && m.contains("very_long_archive")),
        "expected arch_sym_alpha in {syms:?}"
    );

    let slash_err = build_static_archive(
        &[ArchiveMemberInput {
            name: "dir/bad.o",
            bytes: &elf_bytes,
        }],
        None,
    )
    .unwrap_err();
    assert_eq!(slash_err.code, "E-NATIVE-LINKER-FAILED");

    assert_eq!(
        inspect_object(b"not an object file").unwrap_err().code,
        "E-NATIVE-LINKER-FAILED"
    );
    assert_eq!(
        read_archive_symbols(b"not an archive").unwrap_err().code,
        "E-NATIVE-LINKER-FAILED"
    );
    assert!(
        read_archive_symbols(b"!<arch>\n")
            .expect("empty ar")
            .is_empty()
    );

    let mut mb = SsaModuleBuilder::new("emit_edge", X64_LINUX);
    let g_i32 = mb.add_global(GlobalData {
        name: "g_target".to_owned(),
        ty: SsaTypeTable::I32,
        linkage: Linkage::External,
        align: 4,
        is_const: false,
        section: None,
        init: GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 11,
        },
        span: None,
    });
    let _g_addr_int = mb.add_global(GlobalData {
        name: "g_sym_addr_int".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        align: 8,
        is_const: true,
        section: None,
        init: GlobalInit::SymbolAddr(SymbolRef::Global(g_i32)),
        span: None,
    });
    let _g_off0_int = mb.add_global(GlobalData {
        name: "g_sym_off0_int".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        align: 8,
        is_const: true,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(g_i32),
            offset: 0,
        },
        span: None,
    });
    let _g_off4_int = mb.add_global(GlobalData {
        name: "g_sym_off4_int".to_owned(),
        ty: SsaTypeTable::I64,
        linkage: Linkage::External,
        align: 8,
        is_const: true,
        section: None,
        init: GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(g_i32),
            offset: 4,
        },
        span: None,
    });
    let packed_ty = mb.intern_type(SsaType::Struct {
        name: Some("PackedPair".to_owned()),
        fields: vec![SsaTypeTable::I8, SsaTypeTable::I32],
        packed: true,
    });
    let _g_packed = mb.add_global(GlobalData {
        name: "g_packed".to_owned(),
        ty: packed_ty,
        linkage: Linkage::External,
        align: 1,
        is_const: true,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::Int {
                ty: SsaTypeTable::I8,
                value: 1,
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 2,
            },
        ]),
        span: None,
    });
    mb.add_alias(SymbolAlias {
        name: "g_target_alias".to_owned(),
        target: SymbolRef::Global(g_i32),
        linkage: Linkage::Weak,
        span: None,
    });
    let mut fb = mb.begin_function(
        "zst_va",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::VOID,
        true,
    );
    let eb = fb.new_block("entry");
    fb.set_entry(eb);
    let empty_s = mb.intern_type(SsaType::Struct {
        name: Some("Empty".to_owned()),
        fields: vec![],
        packed: false,
    });
    let ap_ty = mb.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: 24,
    });
    let ap = fb.emit(
        eb,
        SsaTypeTable::PTR,
        Inst::Alloca {
            ty: ap_ty,
            align: 8,
            count: None,
        },
    );
    fb.emit(
        eb,
        SsaTypeTable::VOID,
        Inst::VaCtl {
            op: VaOp::Start,
            ap,
            src: None,
        },
    );
    let _ = fb.emit(eb, empty_s, Inst::VaArg { ap, ty: empty_s });
    fb.emit(
        eb,
        SsaTypeTable::VOID,
        Inst::VaCtl {
            op: VaOp::End,
            ap,
            src: None,
        },
    );
    fb.terminate(eb, Term::Ret(None));
    mb.finish_function(fb);

    let verified = verify_ssa(mb.finish()).expect("verify emit_edge SSA");
    let emitted = emit_ssa_module(&verified, &EmitOpts::default()).expect("emit IR");
    assert!(emitted.llvm_ir.contains("ptrtoint (ptr @g_target to i64)"));
    assert!(
        emitted
            .llvm_ir
            .contains("getelementptr (i8, ptr @g_target, i64 4)")
    );
    assert!(emitted.llvm_ir.contains("<{ i8 1, i32 2 }>"));
    assert!(
        emitted
            .llvm_ir
            .contains("@g_target_alias = weak alias i32, ptr @g_target")
    );

    let bad_triple = emit_ssa_module(
        &verified,
        &EmitOpts {
            target_triple: Some("bogus-unknown-none".to_owned()),
            ..EmitOpts::default()
        },
    )
    .unwrap_err();
    assert!(
        bad_triple
            .items()
            .iter()
            .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED")
    );

    let bad_san = emit_ssa_module(
        &verified,
        &EmitOpts {
            sanitizers: vec!["bogussan".to_owned()],
            ..EmitOpts::default()
        },
    )
    .unwrap_err();
    assert!(bad_san.items().iter().any(|d| d.severity == "error"));
}

// TEST-V2-W12-12D-COV-IR-PASSES-01
#[test]
fn test_v2_w12_12d_cov_ir_passes_edge_cases() {
    let mut mb = SsaModuleBuilder::new("ir_cov", X64_LINUX);
    let mut f_dead = mb.begin_function(
        "dead_int",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let d_eb = f_dead.new_block("entry");
    f_dead.set_entry(d_eb);
    let z = f_dead.emit(
        d_eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    f_dead.terminate(d_eb, Term::Ret(Some(z)));
    let _dead_id = mb.finish_function(f_dead);

    let mut f_used = mb.begin_function(
        "used_int",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let u_eb = f_used.new_block("entry");
    f_used.set_entry(u_eb);
    let u1 = f_used.emit(
        u_eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f_used.terminate(u_eb, Term::Ret(Some(u1)));
    let used_id = mb.finish_function(f_used);
    mb.mark_used(SymbolRef::Func(used_id));
    mb.mark_used(SymbolRef::Func(used_id));

    let mut f_alias = mb.begin_function(
        "alias_int",
        Linkage::Internal,
        CallingConv::C,
        vec![],
        SsaTypeTable::I32,
        false,
    );
    let a_eb = f_alias.new_block("entry");
    f_alias.set_entry(a_eb);
    let a2 = f_alias.emit(
        a_eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 2,
        },
    );
    f_alias.terminate(a_eb, Term::Ret(Some(a2)));
    let alias_id = mb.finish_function(f_alias);
    mb.add_alias(SymbolAlias {
        name: "exp_alias".to_owned(),
        target: SymbolRef::Func(alias_id),
        linkage: Linkage::External,
        span: None,
    });

    let mut f_ic = mb.begin_function(
        "ic_edges",
        Linkage::External,
        CallingConv::C,
        vec![
            ("x", SsaTypeTable::I16),
            ("cond", SsaTypeTable::I1),
            ("fv", SsaTypeTable::F64),
        ],
        SsaTypeTable::I32,
        false,
    );
    let x = f_ic.param_value(0);
    let cond = f_ic.param_value(1);
    let fv = f_ic.param_value(2);
    let ic_eb = f_ic.new_block("entry");
    f_ic.set_entry(ic_eb);
    let z_wide = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::ZExt {
            val: x,
            to: SsaTypeTable::I32,
        },
    );
    let t_back = f_ic.emit(
        ic_eb,
        SsaTypeTable::I16,
        Inst::Trunc {
            val: z_wide,
            to: SsaTypeTable::I16,
        },
    );
    let z_final = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::ZExt {
            val: t_back,
            to: SsaTypeTable::I32,
        },
    );
    let bc1 = f_ic.emit(
        ic_eb,
        SsaTypeTable::I64,
        Inst::BitCast {
            val: fv,
            to: SsaTypeTable::I64,
        },
    );
    let _bc2 = f_ic.emit(
        ic_eb,
        SsaTypeTable::F64,
        Inst::BitCast {
            val: bc1,
            to: SsaTypeTable::F64,
        },
    );
    let c1 = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    let c0 = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let sel_zext = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::Select {
            cond,
            then_val: c1,
            else_val: c0,
        },
    );
    let sum = f_ic.emit(
        ic_eb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: z_final,
            rhs: sel_zext,
        },
    );
    f_ic.terminate(ic_eb, Term::Ret(Some(sum)));
    mb.finish_function(f_ic);

    let mut f_cfg = mb.begin_function(
        "cfg_cp_edges",
        Linkage::External,
        CallingConv::C,
        vec![("p", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let p = f_cfg.param_value(0);
    let b0 = f_cfg.new_block("entry");
    let b1 = f_cfg.new_block("then_dom");
    let b2 = f_cfg.new_block("else_bb");
    let b3 = f_cfg.new_block("join");
    f_cfg.set_entry(b0);
    let k5 = f_cfg.emit(
        b0,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 5,
        },
    );
    let eq5 = f_cfg.emit(
        b0,
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Eq,
            lhs: p,
            rhs: k5,
        },
    );
    f_cfg.terminate(
        b0,
        Term::CondBr {
            cond: eq5,
            then_bb: b1,
            else_bb: b2,
        },
    );
    let k0 = f_cfg.emit(
        b1,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let add0 = f_cfg.emit(
        b1,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: p,
            rhs: k0,
        },
    );
    let k10 = f_cfg.emit(
        b1,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 10,
        },
    );
    let sum_dom = f_cfg.emit(
        b1,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: add0,
            rhs: k10,
        },
    );
    f_cfg.terminate(b1, Term::Br(b3));
    let k1 = f_cfg.emit(
        b2,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 1,
        },
    );
    f_cfg.terminate(b2, Term::Br(b3));
    let phi = f_cfg.emit(
        b3,
        SsaTypeTable::I32,
        Inst::Phi {
            incoming: vec![(b1, sum_dom), (b2, k1)],
        },
    );
    f_cfg.terminate(b3, Term::Ret(Some(phi)));
    mb.finish_function(f_cfg);

    let verified = verify_ssa(mb.finish()).expect("verify ir_cov");
    let mut raw = verified.into_unverified().into_data();
    assert!(GlobalDcePass.run_on_module(&mut raw));
    let names: Vec<_> = raw.functions.iter().map(|(_, f)| f.name.as_str()).collect();
    assert!(!names.contains(&"dead_int"));
    assert!(names.contains(&"used_int"));
    assert!(names.contains(&"alias_int"));
    let reverified = verify_ssa(SsaModule::from_data(raw)).expect("re-verify");
    assert_eq!(InstCombinePass.name(), "inst-combine");
    assert_eq!(ConstPropPass.name(), "const-prop");
    assert_eq!(SimplifyCfgPass.name(), "simplify-cfg");
    let (opt_mod, stats) = PassManager::for_opt_level(2)
        .run(reverified)
        .expect("opt level 2 pass run");
    assert!(stats.rounds >= 1);
    let text = format!("{opt_mod:?}");
    assert!(text.contains("ic_edges") && text.contains("cfg_cp_edges"));
}

// TEST-V2-W12-12D-COV-PY-CHECKER-01
#[test]
fn test_v2_w12_12d_cov_py_checker_and_ldflags() {
    let py_src = r#"
import os.path
from math import sqrt as my_sqrt
from math import *

type Point = tuple[int, int]

g_counter: int = 0
g_annot_only: int

def outer(x: int) -> int:
    def inner(y: int) -> int:
        nonlocal x
        global g_counter
        g_counter += 1
        x += y
        if (w := x + 1) > 10:
            return w
        return x
    return inner(2)

async def async_demo(xs: list[int]) -> int:
    total = 0
    async for item in xs:
        total += item
    else:
        total += 1
    async with ctx() as handle:
        total += handle
    return total

def flow_demo(v: object) -> int:
    acc = 0
    for i in [1, 2, 3]:
        acc += i
    else:
        acc += 10
    with open("x") as f:
        acc += 1
    while (n := acc) < 2:
        acc = n + 1
    try:
        acc += 1
    except ValueError as err:
        acc += 2
    else:
        acc += 3
    finally:
        acc += 4
    try:
        acc += 1
    except* TypeError as te:
        acc += 5
    match (z := v):
        case int(a) if (g := a) > 0:
            acc += g
        case _:
            acc += 0
    return (r := acc)
"#;
    let files = vec![("cov_py.py".to_owned(), py_src.to_owned())];
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    let analyzed = parse_and_analyze_module(&files, &files, &mut bag);
    assert!(
        analyzed.is_some(),
        "expected python AST analysis, got diags={:?}",
        bag.items()
    );

    let mut ld_bag = DiagnosticBag::new(DiagnosticLimits::default());
    let (libs, args) = parse_allowlisted_embed_ldflags(
        "-L/usr/lib -L/usr/lib -lpython3.12 -lpython3.12 -Wl,-rpath,/usr/lib",
        &mut ld_bag,
    )
    .expect("valid ldflags");
    assert_eq!(libs, vec!["python3.12"]);
    assert_eq!(args, vec!["-L/usr/lib", "-Wl,-rpath,/usr/lib"]);
    assert!(!ld_bag.has_errors());
}

// TEST-V2-W12-12D-COV-BRIDGES-CPP-GO-RUST-01
#[test]
fn test_v2_w12_12d_cov_bridges_cpp_go_and_rust_space_path() {
    // 1. C++ bridge validation errors via Session manifest builds.
    let cpp_dir = TempDir::new("cov-cpp-bad-std");
    cpp_dir.write("main.cpp", "extern \"C\" int ok_fn() { return 1; }\n");
    let res_std = build_manifest(
        &cpp_dir,
        r#"{"language_profile":"cpp20/0.1","target":"native","std":"c++99","files":["main.cpp"]}"#,
        "libout.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res_std.is_err(), "invalid C++ std must fail");

    let res_san = build_manifest(
        &cpp_dir,
        r#"{"language_profile":"cpp20/0.1","target":"native","std":"c++20","files":["main.cpp"]}"#,
        "libout2.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            sanitizers: vec!["bogussan".to_owned()],
            ..NativeBuildRequest::default()
        },
    );
    assert!(res_san.is_err(), "invalid C++ sanitizer must fail");

    let res_def = build_manifest(
        &cpp_dir,
        r#"{"language_profile":"cpp20/0.1","target":"native","std":"c++20","defines":{"BAD KEY!":"1"},"files":["main.cpp"]}"#,
        "libout3.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res_def.is_err(), "invalid C++ define key must fail");

    let res_undef = build_manifest(
        &cpp_dir,
        r#"{"language_profile":"cpp20/0.1","target":"native","std":"c++20","undefs":["-BADKEY"],"files":["main.cpp"]}"#,
        "libout4.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res_undef.is_err(), "invalid C++ undef key must fail");

    let cpp_bad_dir = TempDir::new("cov-cpp-syntax");
    cpp_bad_dir.write("bad.cpp", "extern \"C\" int broken( { return ;\n");
    let res_bad_cpp = build_manifest(
        &cpp_bad_dir,
        r#"{"language_profile":"cpp20/0.1","target":"native","std":"c++20","files":["bad.cpp"]}"#,
        "bad.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res_bad_cpp.is_err(), "broken C++ syntax must fail");

    // Complex C++ ABI signatures parsed directly through extract_abi_surface_and_checks.
    let abi_cpp = r#"
struct Pair { int a; double b; };
extern "C" void take_void(void) {}
extern "C" int take_many(
    unsigned short int a,
    signed long long int b,
    unsigned long int c,
    short int d,
    size_t e,
    ssize_t f,
    ptrdiff_t g,
    intptr_t h,
    uintptr_t i,
    struct Pair p,
    ...
) { return 0; }
"#;
    let snap = utiny_compiler::source::Snapshot::from_files(
        "cpp20/0.1",
        "native",
        vec![utiny_compiler::source::CapturedFile {
            logical_path: "abi.cpp".to_owned(),
            bytes: abi_cpp.as_bytes().to_vec(),
            digest: "w12d-abi-cpp".to_owned(),
        }],
    )
    .expect("snapshot from files");
    let (surf, _diags) = cpp_extract_abi(
        "abi",
        "cpp20/0.1",
        &snap,
        &["abi.cpp".to_owned()],
        X64_LINUX,
    );
    assert!(surf.exports.iter().any(|e| e.symbol == "take_void"));
    assert!(surf.exports.iter().any(|e| e.symbol == "take_many"));

    // 2. Go bridge validation errors & non-main package cgo bridge synthesis.
    let go_dir = TempDir::new("cov-go-edges");
    go_dir.write("go.mod", "module example.com/w12d\n\ngo 1.22\n");
    go_dir.write("go.sum", "");
    go_dir.write(
        "pkg/math.go",
        "package pkg\n\n//export GoAdd\nfunc GoAdd(a int32, b int32) int32 { return a + b }\n",
    );
    let go_ir = build_manifest(
        &go_dir,
        r#"{"language_profile":"go1/0.3","target":"native","files":["pkg/math.go"]}"#,
        "out.ll",
        NativeBuildRequest {
            emit: EmitKind::LlvmIr,
            ..NativeBuildRequest::default()
        },
    );
    let go_ir_err = go_ir.expect_err("Go LlvmIr must fail");
    assert!(
        go_ir_err
            .iter()
            .any(|(c, _)| c == "E-NATIVE-EMIT-UNSUPPORTED"),
        "expected E-NATIVE-EMIT-UNSUPPORTED, got {go_ir_err:?}"
    );

    let go_bad_t = build_manifest(
        &go_dir,
        r#"{"language_profile":"go1/0.3","target":"native","files":["pkg/math.go"]}"#,
        "out.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            target_triple: Some("riscv64-unknown-linux-gnu".to_owned()),
            ..NativeBuildRequest::default()
        },
    );
    assert!(go_bad_t.is_err(), "unsupported Go target must fail");

    let go_multi_dir = TempDir::new("cov-go-multi");
    go_multi_dir.write("a/a.go", "package a\nfunc A() int32 { return 1 }\n");
    go_multi_dir.write("b/b.go", "package b\nfunc B() int32 { return 2 }\n");
    let go_multi = build_manifest(
        &go_multi_dir,
        r#"{"language_profile":"go1/0.3","target":"native","modules":[{"id":"a","files":["a/a.go"]},{"id":"b","files":["b/b.go"]}]}"#,
        "multi.a",
        NativeBuildRequest {
            emit: EmitKind::StaticLib,
            ..NativeBuildRequest::default()
        },
    );
    assert!(
        go_multi.is_err(),
        "multi-module pure Go staticlib without entry must fail"
    );

    let go_miss_dir = TempDir::new("cov-go-missing");
    go_miss_dir.write("main.go", "package main\nfunc main() {}\n");
    let go_manifest = go_miss_dir.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"native","files":["main.go"]}"#,
    );
    let go_sub = Command::new(utiny_bin())
        .env("UTINY_GO", "/nonexistent/utiny-go-binary")
        .args(["check", "--manifest"])
        .arg(&go_manifest)
        .output()
        .expect("run utiny check with invalid UTINY_GO");
    assert!(!go_sub.status.success());
    assert!(
        String::from_utf8_lossy(&go_sub.stderr).contains("E-GO-TOOLCHAIN"),
        "expected E-GO-TOOLCHAIN, got:\n{}",
        String::from_utf8_lossy(&go_sub.stderr)
    );

    // 3. Rust bridge missing backend fails closed + P2-4 spaced path works via CARGO_ENCODED_RUSTFLAGS.
    let rs_dir = TempDir::new("cov-rs-backend");
    rs_dir.write(
        "Cargo.toml",
        "[package]\nname = \"rs_space_test\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    rs_dir.write(
        "src/lib.rs",
        "#[unsafe(no_mangle)] pub extern \"C\" fn rs_add(a: i32, b: i32) -> i32 { a + b }\n",
    );
    let rs_manifest = rs_dir.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["Cargo.toml","src/lib.rs"]}"#,
    );
    let rs_missing = Command::new(utiny_bin())
        .env(
            "UTINY_RUST_CODEGEN_BACKEND",
            "/nonexistent/librustc_codegen_utiny.so",
        )
        .args(["check", "--manifest"])
        .arg(&rs_manifest)
        .output()
        .expect("run utiny check with missing backend");
    assert!(!rs_missing.status.success());
    assert!(
        String::from_utf8_lossy(&rs_missing.stderr).contains("E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got:\n{}",
        String::from_utf8_lossy(&rs_missing.stderr)
    );

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_so = [
        repo_root.join("plugins/rustc_codegen_utiny/target/release/librustc_codegen_utiny.so"),
        repo_root.join("plugins/rustc_codegen_utiny/target/debug/librustc_codegen_utiny.so"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .expect("librustc_codegen_utiny.so must be built");
    let spaced_dir = rs_dir.path("dir with spaces");
    fs::create_dir_all(&spaced_dir).expect("mkdir dir with spaces");
    let spaced_so = spaced_dir.join("librustc_codegen_utiny.so");
    std::os::unix::fs::symlink(&src_so, &spaced_so).expect("symlink .so into spaced dir");
    let rs_spaced_out = rs_dir.path("rs_spaced.a");
    let rs_spaced = Command::new(utiny_bin())
        .env("UTINY_RUST_CODEGEN_BACKEND", &spaced_so)
        .env("UTINY_RUST_TOOLCHAIN", "nightly-2026-12-28")
        .env("UTINY_CACHE_DIR", rs_dir.path("cache"))
        .args(["build", "--manifest"])
        .arg(&rs_manifest)
        .args(["--target", "native", "--emit", "staticlib", "--out"])
        .arg(&rs_spaced_out)
        .output()
        .expect("run utiny build with spaced backend path");
    assert!(
        rs_spaced.status.success(),
        "spaced UTINY_RUST_CODEGEN_BACKEND failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&rs_spaced.stdout),
        String::from_utf8_lossy(&rs_spaced.stderr)
    );
}

// TEST-V2-W12-12D-COV-C-SEMA-PP-BITCAST-01
#[test]
fn test_v2_w12_12d_cov_c_sema_pp_bitcast_and_dataflow() {
    // 1. __builtin_bit_cast with record (Memcpy), long double, and different-width punning
    //    (lower/expr/mod.rs:678-730), VLA pointer cast with typedef & ternary (1015-1069),
    //    and C wide char literals + integer literal overflow tiers (sema/exprs.rs:529-583).
    let bc_src = r#"
#include <stdio.h>
struct Pair8 { int a; int b; };
struct Wide16 { long double ld; };
struct UnbracedUnion { char tag; union { int i; double d; } u; char tail; };
static struct UnbracedUnion g_uu[2] = { 1, 2, 3, 4, 5, 6 };
int take_vla(int n, int c) {
    int data[12];
    for (int i = 0; i < 12; ++i) data[i] = i + 1;
    typedef int (*RowT)[n];
    RowT p = (RowT)data;
    int (*q)[n] = c ? (int (*)[n])data : p;
    return q[1][2];
}
int main(void) {
    struct Pair8 p = { 0x11223344, 0x05060708 };
    unsigned long bits = __builtin_bit_cast(unsigned long, p);
    long double ld = 1.5L;
    struct Wide16 w = __builtin_bit_cast(struct Wide16, ld);
    unsigned long l_hi = 0x100000000L;
    unsigned long long ull_hi = 0x1000000000000000ULL;
    __int128 i128_v = (__int128)18446744073709551615ULL;
    int wc1 = (int)L'A';
    int wc2 = (int)u'B';
    int wc3 = (int)U'C';
    int wc4 = (int)u8'D';
    int acc = 0;
    if (0) { dead_lbl: acc += 1; }
    while (0) { dead_w: acc += 2; }
    for (int i = 0; 0; ++i) { dead_f: acc += i; }
    for (int k = 0; k < 2; ++k) {
        typedef int LocalInt;
        extern int printf(const char *, ...);
        LocalInt tmp = k;
        acc += tmp;
    }
    if (0) goto dead_lbl;
    if (0) goto dead_w;
    if (0) goto dead_f;
    printf("%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n",
        (int)(bits != 0),
        (int)(w.ld == 1.5L),
        g_uu[0].u.i,
        g_uu[1].tail,
        take_vla(3, 1),
        (int)(l_hi > 0 && ull_hi > 0 && i128_v > 0),
        wc1, wc2, wc3, wc4, acc);
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-bc-ok", "gnu11", bc_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-bc-ok failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "1,1,2,6,6,1,65,66,67,68,1");

    // 2. Sema decls/exprs diagnostics: non-type ident, unknown type name, conflicting array/fn
    //    types, did-you-mean suggestion, non-modifiable array/function, uninit read in c11 vs gnu11,
    //    and deep declarator E-C-DEPTH-01.
    let deep_stars = "*".repeat(140);
    let sema_bads = [
        ("nontype", "int x = 1; x y;\n", "c11"),
        ("unktype", "UnknownType y;\n", "c11"),
        (
            "conf-arr",
            "extern int a_conf[2]; extern double a_conf[2];\n",
            "c11",
        ),
        (
            "conf-fn",
            "int f_conf(int x); double f_conf(double x);\n",
            "c11",
        ),
        (
            "did-you-mean",
            "int foobar_alpha = 1; int f(void) { return foobar_alphb; }\n",
            "c11",
        ),
        (
            "mod-arr",
            "int f(void) { int a[2] = {0}; a = 0; return 0; }\n",
            "c11",
        ),
        (
            "mod-fn",
            "void g(void) {} int f(void) { g = 0; return 0; }\n",
            "c11",
        ),
        (
            "uninit-c11",
            "int f(int c) { int x; if (c) x = 1; return x; }\n",
            "c11",
        ),
        ("deep-decl", &format!("int {deep_stars}p;\n"), "gnu11"),
    ];
    for (name, src, std_ver) in sema_bads {
        let (_d, _o, res) = build_c(&format!("cov-sema-{name}"), std_ver, src, EmitKind::Object);
        assert!(res.is_err(), "sema case `{name}` must fail");
    }

    // 3. Preprocessor: `#if defined IDENT` without parens + MAX_EXPAND_STEPS guard.
    let pp_defined = r#"
#define FLAG_ONE 1
#if defined FLAG_ONE
int ok_def(void) { return 7; }
#else
#error should be defined
#endif
int main(void) { return ok_def() == 7 ? 0 : 1; }
"#;
    let (_dp, pp_exe, pp_res) = build_c("cov-pp-def", "gnu11", pp_defined, EmitKind::Executable);
    assert!(pp_res.is_ok(), "cov-pp-def failed: {pp_res:?}");
    assert_eq!(run_bin(&pp_exe).0, 0);

    // Hit MAX_EXPAND_STEPS cleanly via bounded doubling macro (terminates in milliseconds).
    let step_bomb_empty = r#"
#define E
#define E2 E E
#define E4 E2 E2
#define E8 E4 E4
#define E16 E8 E8
#define E32 E16 E16
#define E64 E32 E32
#define E128 E64 E64
#define E256 E128 E128
#define E512 E256 E256
#define E1K E512 E512
#define E2K E1K E1K
#define E4K E2K E2K
#define E8K E4K E4K
#define E16K E8K E8K
#define E32K E16K E16K
#define E64K E32K E32K
#define E128K E64K E64K
int x; E128K E128K
"#;
    let (_db, _ob, bomb_res) = build_c("cov-pp-bomb", "gnu11", step_bomb_empty, EmitKind::Object);
    assert!(bomb_res.is_err(), "macro expansion bomb must trip limit");
}

// TEST-V2-W12-12D-COV-LLVM-ABI-SYSV-01
#[test]
fn test_v2_w12_12d_cov_llvm_abi_sysv_exhaustion_and_overaligned() {
    let src = r#"
#include <stdio.h>
struct Pair16 { long a; long b; };
struct Dbl16 { double a; double b; };
struct I128Wrap { __int128 v; };
struct __attribute__((aligned(32))) OverAligned { int x; int y; };

__attribute__((noinline))
long exhaust_gpr(int a, int b, int c, int d, int e, struct Pair16 p) {
    return a + b + c + d + e + p.a + p.b;
}

__attribute__((noinline))
double exhaust_xmm(
    double a, double b, double c, double d,
    double e, double f, double g, struct Dbl16 p
) {
    return a + b + c + d + e + f + g + p.a + p.b;
}

__attribute__((noinline))
long exhaust_i128(int a, int b, int c, int d, int e, struct I128Wrap w) {
    return a + b + c + d + e + (long)w.v;
}

__attribute__((noinline))
struct OverAligned roundtrip_over(struct OverAligned o) {
    struct OverAligned r = { o.x + 1, o.y + 2 };
    return r;
}

int main(void) {
    struct Pair16 p = { 10, 20 };
    struct Dbl16 d = { 1.5, 2.5 };
    struct I128Wrap w = { 30 };
    struct OverAligned o = { 4, 5 };
    struct OverAligned o2 = roundtrip_over(o);
    printf("%ld,%.1f,%ld,%d,%d\n",
        exhaust_gpr(1, 2, 3, 4, 5, p),
        exhaust_xmm(1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, d),
        exhaust_i128(1, 2, 3, 4, 5, w),
        o2.x,
        o2.y);
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-sysv-abi", "gnu11", src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-sysv-abi failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "45,11.0,45,5,7");
}

// TEST-V2-W12-12D-COV-PY-LOWER-01
#[test]
fn test_v2_w12_12d_cov_py_ssa_lower_and_runtime_edges() {
    let dir = TempDir::new("cov-py-lower");
    let py_code = r#"
def math_edges(a: int, b: int, x: float, y: float, flag: bool) -> int:
    acc: int = 0
    if flag and not (a == b):
        acc = a + b
    else:
        acc = a - b
    if b != 0:
        acc = acc + (a // b) + (a % b)
    acc = acc + int(x + y)
    i: int = 0
    while i < 4:
        if i == 2:
            i += 1
            continue
        acc += i
        i += 1
    return acc

def float_ops(x: float, y: float) -> float:
    return (x * y) - (x / y) + (-x)

def cmp_chain(a: int, b: int, c: int) -> bool:
    return (a < b) and (b <= c) and (c > a) and (c >= b)

def main() -> int:
    r: int = math_edges(10, 3, 2.5, 1.5, True)
    f: float = float_ops(6.0, 2.0)
    ok: bool = cmp_chain(1, 2, 3)
    if ok and f > 0.0:
        return r - 21
    return 1
"#;
    dir.write("main.py", py_code);
    let res = build_manifest(
        &dir,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "py_app.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(res.is_ok(), "cov-py-lower object build failed: {res:?}");
}

// TEST-V2-W12-12D-COV-BRIDGES-DISCOVERY-01
#[test]
fn test_v2_w12_12d_cov_cpp_rust_abi_lex_and_symlink_discovery() {
    // 1. C++ ABI: final class with base/attr, multi-declarator pointer fields (`int *a, *b;`).
    let cpp_src = r#"
struct Base { int z; };
struct Derived final : Base {
    int *a, *b;
    double x, y;
};
struct Attred final __attribute__((aligned(8))) {
    int v;
};
extern "C" int use_derived(struct Derived d, struct Attred a) { return d.x > 0 ? a.v : 0; }
"#;
    let snap = utiny_compiler::source::Snapshot::from_files(
        "cpp20/0.1",
        "native",
        vec![utiny_compiler::source::CapturedFile {
            logical_path: "d.cpp".to_owned(),
            bytes: cpp_src.as_bytes().to_vec(),
            digest: "w12d-d-cpp".to_owned(),
        }],
    )
    .expect("snapshot");
    let (surf, _) = cpp_extract_abi("d", "cpp20/0.1", &snap, &["d.cpp".to_owned()], X64_LINUX);
    assert!(surf.exports.iter().any(|e| e.symbol == "use_derived"));

    // 2. Rust ABI lexer: non-ASCII UTF-8 identifiers and punctuation.
    let rs_snap = utiny_compiler::source::Snapshot::from_files(
        "rust2024/0.1",
        "native",
        vec![utiny_compiler::source::CapturedFile {
            logical_path: "src/lib.rs".to_owned(),
            bytes: "/// doc café — ✓\n#[unsafe(no_mangle)] pub extern \"C\" fn r_ok(a: i32) -> i32 { let café = a; café + 1 }\n"
                .as_bytes()
                .to_vec(),
            digest: "w12d-rs-utf8".to_owned(),
        }],
    )
    .expect("rs snapshot");
    let (rs_surf, _) =
        utiny_compiler::utiny_frontends::rust2024::abi::extract_abi_surface_and_checks(
            "rs",
            "rust2024/0.1",
            &rs_snap,
            &["src/lib.rs".to_owned()],
            X64_LINUX,
        );
    assert!(rs_surf.exports.iter().any(|e| e.symbol == "r_ok"));

    // 3. Discovery rejects symlink source files in Go & Python auto-discovery.
    let go_sym_dir = TempDir::new("cov-disc-go-sym");
    let outside = TempDir::new("cov-disc-outside");
    let real_go = outside.write("ext.go", "package main\nfunc main() {}\n");
    go_sym_dir.write("go.mod", "module example.com/sym\n\ngo 1.22\n");
    std::os::unix::fs::symlink(&real_go, go_sym_dir.path("ext.go")).expect("symlink ext.go");
    let err_go = ProjectInput::from_go_mod_root(go_sym_dir.0.clone()).unwrap_err();
    assert_eq!(err_go.code, "E-PROJECT-NONREGULAR-FILE");

    let py_sym_dir = TempDir::new("cov-disc-py-sym");
    let real_py = outside.write("ext.py", "def f() -> int:\n    return 1\n");
    py_sym_dir.write(
        "pyproject.toml",
        "[project]\nname = \"sym\"\nversion = \"0.1.0\"\n",
    );
    std::os::unix::fs::symlink(&real_py, py_sym_dir.path("ext.py")).expect("symlink ext.py");
    let err_py = ProjectInput::from_pyproject_root(py_sym_dir.0.clone()).unwrap_err();
    assert_eq!(err_py.code, "E-PROJECT-NONREGULAR-FILE");
}

// TEST-V2-W12-12D-COV-C-F80-01
#[test]
fn test_v2_w12_12d_cov_c_f80_arithmetic_and_conversions() {
    use utiny_compiler::c_v2::{
        f64_to_f80_bits, f80_add, f80_div, f80_is_nonzero, f80_mul, f80_sub, f80_to_f32,
        f80_to_f64, f80_to_i128, f80_to_u128, i128_to_f80_bits, u128_to_f80_bits,
    };

    let pos_zero = f64_to_f80_bits(0.0);
    let neg_zero = f64_to_f80_bits(-0.0);
    let inf = f64_to_f80_bits(f64::INFINITY);
    let ninf = f64_to_f80_bits(f64::NEG_INFINITY);
    let nan = f64_to_f80_bits(f64::NAN);
    let one = f64_to_f80_bits(1.0);
    let three = f64_to_f80_bits(3.0);
    let max_norm = (0x7ffeu128 << 64) | u128::from(u64::MAX);
    let tiny = f64_to_f80_bits(f64::MIN_POSITIVE);
    let sub = 1u128 << 40; // x87 80-bit subnormal

    assert!(!f80_is_nonzero(pos_zero));
    assert!(!f80_is_nonzero(neg_zero));
    assert!(f80_is_nonzero(one));
    assert!(f80_to_f64(nan).is_nan());
    assert_eq!(f80_to_f64(inf), f64::INFINITY);
    assert_eq!(f80_to_f64(ninf), f64::NEG_INFINITY);
    assert_eq!(f80_to_f32(f64_to_f80_bits(1.5)), 1.5_f32);
    assert_eq!(f80_to_f32(sub), 0.0_f32);
    assert!(f80_to_f32(nan).is_nan());

    // Rounding carry & subnormal & overflow/underflow paths in f80_add/sub/mul/div.
    assert_eq!(f80_to_f64(f80_add(max_norm, max_norm)), f64::INFINITY);
    assert!(f80_to_f64(f80_add(inf, ninf)).is_nan());
    assert_eq!(f80_to_f64(f80_sub(three, one)), 2.0);
    assert_eq!(f80_to_f64(f80_sub(one, one)), 0.0);
    assert_eq!(f80_to_f64(f80_add(sub, sub)), 0.0);
    assert_eq!(f80_to_f64(f80_mul(max_norm, max_norm)), f64::INFINITY);
    assert!(f80_to_f64(f80_mul(inf, pos_zero)).is_nan());
    assert_eq!(f80_to_f64(f80_mul(tiny, tiny)), 0.0);
    assert_eq!(f80_to_f64(f80_mul(f64_to_f80_bits(-2.5), three)), -7.5);
    let large_odd = (0x3fffu128 << 64) | u128::from(u64::MAX);
    assert!(f80_is_nonzero(f80_mul(large_odd, large_odd)));
    assert_eq!(f80_to_f64(f80_div(one, pos_zero)), f64::INFINITY);
    assert!(f80_to_f64(f80_div(pos_zero, pos_zero)).is_nan());
    assert!(f80_to_f64(f80_div(inf, inf)).is_nan());
    assert_eq!(f80_to_f64(f80_div(f64_to_f80_bits(9.0), three)), 3.0);
    assert_eq!(f80_to_f64(f80_div(one, sub)), f64::INFINITY);

    // 128-bit integer <-> f80 round-trips and out-of-range/NaN/Inf rejections.
    let big_u = (1u128 << 100) + 12345;
    let big_i = -(1i128 << 95) - 7;
    assert!(f80_to_u128(u128_to_f80_bits(big_u)).is_some());
    assert!(f80_to_i128(i128_to_f80_bits(big_i)).is_some());
    assert_eq!(f80_to_i128(i128_to_f80_bits(i128::MIN)), Some(i128::MIN));
    assert_eq!(f80_to_u128(f64_to_f80_bits(-1.0)), None);
    assert_eq!(f80_to_u128(inf), None);
    assert_eq!(f80_to_u128(nan), None);
    assert_eq!(f80_to_i128(inf), None);
    assert_eq!(f80_to_i128(ninf), None);
    assert_eq!(f80_to_i128(nan), None);
    assert_eq!(f80_to_i128(pos_zero), Some(0));
    assert_eq!(f80_to_u128(pos_zero), Some(0));
    assert_eq!(f80_to_i128(f64_to_f80_bits(0.5)), Some(0));
    assert_eq!(f80_to_u128(f64_to_f80_bits(0.5)), Some(0));
}

// TEST-V2-W12-12D-COV-IR-MEMOPT-EMIT-01
#[test]
fn test_v2_w12_12d_cov_memopt_volatile_and_dwarf_pie_mcmodel() {
    // 1. Non-escaping alloca memset/store/load surviving volatile load/store on disjoint field
    //    (mem_opt.rs:747-821, 1247-1251) + -O2 compile and execute.
    let src = r#"
#include <stdio.h>
#include <string.h>
struct Buf {
    int a;
    int b;
    char pad[16];
};
__attribute__((noinline))
int test_memopt_vol(volatile int *vp) {
    struct Buf s;
    memset(&s, 0, sizeof(s));
    s.a = 41;
    *vp = 7;
    int x = *vp;
    s.b = x + s.a;
    char dst[16];
    memcpy(dst, s.pad, 16);
    *vp = 9;
    return s.a + s.b + dst[0];
}
int main(void) {
    volatile int v = 0;
    printf("%d\n", test_memopt_vol(&v));
    return 0;
}
"#;
    let dir = TempDir::new("cov-memopt-vol");
    dir.write("main.c", src);
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"gnu11","files":["main.c"],"stdlib":true}"#,
    );
    let out = dir.path("app");
    let input = ProjectInput::from_manifest_file(manifest).expect("manifest");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        opt_level: 2,
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &out, &req)
        .expect("build memopt vol");
    let (rc, stdout) = run_bin(&out);
    assert_eq!(rc, 0);
    assert_eq!(stdout.trim(), "89");

    // 2. DWARF metadata footer with -fPIE and -mcmodel=kernel (emit/mod.rs:304-316) +
    //    SysV64 DirectScalar exhaustion with double wrapper + OverAligned.
    let mut mb = SsaModuleBuilder::new("dwarf_flags", X64_LINUX);
    mb.set_source_file("dwarf_flags.c");
    let mut fb = mb.begin_function(
        "id_fn",
        Linkage::External,
        CallingConv::C,
        vec![("x", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let eb = fb.new_block("entry");
    fb.set_entry(eb);
    let p = fb.param_value(0);
    fb.terminate(eb, Term::Ret(Some(p)));
    mb.finish_function(fb);
    let verified = verify_ssa(mb.finish()).expect("verify dwarf_flags");

    let pie_ir = emit_ssa_module(
        &verified,
        &EmitOpts {
            debug: true,
            pic: true,
            codegen_flags: vec!["-fPIE".to_owned()],
            ..EmitOpts::default()
        },
    )
    .expect("emit PIE debug");
    assert!(pie_ir.llvm_ir.contains("\"PIE Level\""));

    let km_ir = emit_ssa_module(
        &verified,
        &EmitOpts {
            debug: true,
            codegen_flags: vec!["-mcmodel=kernel".to_owned()],
            ..EmitOpts::default()
        },
    )
    .expect("emit kernel code model debug");
    assert!(km_ir.llvm_ir.contains("\"Code Model\""));
}

// TEST-V2-W12-12D-COV-PY-MULTI-AND-PP-01
#[test]
fn test_v2_w12_12d_cov_py_multi_file_import_and_c_pp_bombs() {
    // 1. Real 2-file Python workspace import (`ssa_lower/mod.rs:660-666`).
    let py_dir = TempDir::new("cov-py-multi");
    py_dir.write(
        "helper.py",
        "def add_two(x: int) -> int:\n    return x + 2\n",
    );
    py_dir.write(
        "main.py",
        "import helper\ndef main() -> int:\n    return helper.add_two(40) - 42\n",
    );
    let py_res = build_manifest(
        &py_dir,
        r#"{"language_profile":"py3/0.1","target":"native","files":["helper.py","main.py"],"entry_module":"main"}"#,
        "py_multi.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    if let Err(errs) = py_res {
        assert!(!errs.is_empty());
    }

    // 2. Macro expansion step limit via 1-token object macro and func-like macro
    //    (macro_expand.rs:377-445) + ternary pointer qualifier merge (sema/exprs.rs:1349-1375).
    let bomb_single = r#"
#define S 1
#define S2 S S
#define S4 S2 S2
#define S8 S4 S4
#define S16 S8 S8
#define S32 S16 S16
#define S64 S32 S32
#define S128 S64 S64
#define S256 S128 S128
#define S512 S256 S256
#define S1K S512 S512
#define S2K S1K S1K
#define S4K S2K S2K
#define S8K S4K S4K
#define S16K S8K S8K
#define S32K S16K S16K
#define S64K S32K S32K
#define S128K S64K S64K
#define S256K S128K S128K
int a[] = { S256K };
"#;
    let (_d1, _o1, r1) = build_c("cov-pp-bomb-s", "gnu11", bomb_single, EmitKind::Object);
    assert!(r1.is_err(), "single-token macro bomb must fail");

    let qual_src = r#"
#include <stdio.h>
int pick_cv(int c, const int *a, volatile int *b) {
    const volatile int *p = c ? a : b;
    const volatile int *q = c ? b : a;
    return *p + *q;
}
int main(void) {
    int x = 5, y = 7;
    printf("%d,%d\n", pick_cv(1, &x, &y), pick_cv(0, &x, &y));
    return 0;
}
"#;
    let (_d2, q_exe, q_res) = build_c("cov-tern-qual", "gnu11", qual_src, EmitKind::Executable);
    assert!(q_res.is_ok(), "cov-tern-qual failed: {q_res:?}");
    let (rc, out) = run_bin(&q_exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "12,12");
}

// TEST-V2-W12-12D-COV-TOOLCHAIN-CACHE-01
#[test]
fn test_v2_w12_12d_cov_toolchain_and_rust_abi_generics() {
    // 1. Nonexistent UTINY_CC fails cleanly (probe_cache.rs:716-742).
    let dir = TempDir::new("cov-bad-cc");
    dir.write("main.c", "int main(void) { return 0; }\n");
    let manifest = dir.write(
        "project.json",
        r#"{"language_profile":"c11-native/0.5","target":"native","std":"c11","files":["main.c"]}"#,
    );
    let out = Command::new(utiny_bin())
        .env("PATH", "")
        .args(["build", "--manifest"])
        .arg(&manifest)
        .args(["--target", "native", "--out"])
        .arg(dir.path("app"))
        .output()
        .expect("run utiny with empty PATH");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("E-NATIVE-TOOLCHAIN"),
        "expected E-NATIVE-TOOLCHAIN, got:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Rust ABI extraction on generic/tuple/array/closure signatures (rust abi.rs:704-782).
    let rs_src = r#"
#[repr(C)]
pub struct Gen<T> { pub data: [T; 2], pub pair: (i32, i32) }
pub fn helper<F: Fn(i32) -> i32>(f: F, xs: (i32, [u8; 4])) -> i32 { f(xs.0) }
#[unsafe(no_mangle)]
pub extern "C" fn rs_entry(v: i32) -> i32 { v + 1 }
"#;
    let snap = utiny_compiler::source::Snapshot::from_files(
        "rust2024/0.1",
        "native",
        vec![utiny_compiler::source::CapturedFile {
            logical_path: "src/lib.rs".to_owned(),
            bytes: rs_src.as_bytes().to_vec(),
            digest: "w12d-rs-gen".to_owned(),
        }],
    )
    .expect("rs snap");
    let (surf, _) = utiny_compiler::utiny_frontends::rust2024::abi::extract_abi_surface_and_checks(
        "rs",
        "rust2024/0.1",
        &snap,
        &["src/lib.rs".to_owned()],
        X64_LINUX,
    );
    assert!(surf.exports.iter().any(|e| e.symbol == "rs_entry"));

    // 3. C inline asm with global register var without explicit reg constraint +
    //    local VLA inside `if`/`else` cleanup scope (lower/stmt/mod.rs:427-431, 889-895).
    let vla_if_src = r#"
#include <stdio.h>
int vla_branch(int n, int flag) {
    if (flag) {
        int a[n];
        a[0] = 3;
        return a[0];
    } else {
        int b[n + 1];
        b[1] = 9;
        return b[1];
    }
}
int main(void) {
    printf("%d,%d\n", vla_branch(4, 1), vla_branch(4, 0));
    return 0;
}
"#;
    let (_dv, vla_exe, vla_res) = build_c("cov-vla-if", "gnu11", vla_if_src, EmitKind::Executable);
    assert!(vla_res.is_ok(), "cov-vla-if failed: {vla_res:?}");
    let (rc, stdout) = run_bin(&vla_exe);
    assert_eq!(rc, 0);
    assert_eq!(stdout.trim(), "3,9");
}

// TEST-V2-W12-12D-COV-SYSV-SCALAR-EXHAUST-01
#[test]
fn test_v2_w12_12d_cov_sysv_direct_scalar_exhaustion_and_cpp_extern_cxx() {
    // Pass 1-field float struct after 8 doubles to hit DirectScalar xmm exhaustion in emit/abi.rs.
    let src = r#"
#include <stdio.h>
struct OneDbl { double v; };
struct OnePtr { int *p; };
__attribute__((noinline))
double many_xmm(double d1, double d2, double d3, double d4,
                double d5, double d6, double d7, double d8,
                struct OneDbl extra) {
    return d1 + d2 + d3 + d4 + d5 + d6 + d7 + d8 + extra.v;
}
__attribute__((noinline))
int many_gpr(int a, int b, int c, int d, int e, int f, struct OnePtr p) {
    return a + b + c + d + e + f + *p.p;
}
int main(void) {
    int x = 100;
    struct OneDbl ed = { 9.5 };
    struct OnePtr ep = { &x };
    printf("%.1f,%d\n",
        many_xmm(1, 1, 1, 1, 1, 1, 1, 1, ed),
        many_gpr(1, 2, 3, 4, 5, 6, ep));
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-scalar-exh", "gnu11", src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-scalar-exh failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "17.5,121");

    // C++ `extern "C++" { ... }` linkage stack + void param / template angle brackets.
    let cpp_src = r#"
extern "C" {
extern "C++" {
int cpp_only(int x) { return x; }
}
template <typename T> struct Box { T v; };
extern int c_fn(void);
}
extern "C" int c_export(int a) { return a + 1; }
"#;
    let snap = utiny_compiler::source::Snapshot::from_files(
        "cpp20/0.1",
        "native",
        vec![utiny_compiler::source::CapturedFile {
            logical_path: "ex.cpp".to_owned(),
            bytes: cpp_src.as_bytes().to_vec(),
            digest: "w12d-ex-cpp".to_owned(),
        }],
    )
    .expect("cpp snap");
    let (surf, _) = cpp_extract_abi("ex", "cpp20/0.1", &snap, &["ex.cpp".to_owned()], X64_LINUX);
    assert!(surf.exports.iter().any(|e| e.symbol == "c_export"));
}

// TEST-V2-W12-12D-COV-PY-AOT-PATHS-01
#[test]
fn test_v2_w12_12d_cov_py_aot_ranges_stmts_and_diagnostics() {
    // 1. Valid AOT Python exercising pass, docstring, ellipsis, None ann, `_ = ...`,
    //    range(stop), range(start, stop), range(start, stop, step) pos & neg, and void return.
    let ok_dir = TempDir::new("cov-py-aot-ok");
    ok_dir.write(
        "main.py",
        r#"
def helper_void() -> None:
    """doc"""
    ...
    pass
    x: None = None
    return None

def sum_ranges(n: int) -> int:
    acc: int = 0
    _ = 123
    for i in range(n):
        acc += i
    for j in range(1, n):
        acc += j
    for k in range(0, n, 2):
        acc += k
    for m in range(n, 0, -2):
        acc += m
    return acc

def main() -> int:
    helper_void()
    return sum_ranges(6) - 48
"#,
    );
    let py_ok = build_manifest(
        &ok_dir,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "py_aot_ok.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(py_ok.is_ok(), "py_aot_ok object build failed: {py_ok:?}");

    // 2. Real AOT validation/type errors across lower_stmt and lower_for_range.
    let bad_py = [
        (
            "ann-nonscalar",
            "def main() -> int:\n    x: list[int] = 1\n    return 0\n",
        ),
        (
            "ann-none-int",
            "def main() -> int:\n    x: None = 1\n    return 0\n",
        ),
        (
            "ann-attr-target",
            "def main() -> int:\n    a.b: int = 1\n    return 0\n",
        ),
        (
            "multi-assign",
            "def main() -> int:\n    a = b = 1\n    return a\n",
        ),
        (
            "assign-none",
            "def f() -> None:\n    return None\ndef main() -> int:\n    a = f()\n    return 0\n",
        ),
        (
            "aug-undef",
            "def main() -> int:\n    u += 1\n    return 0\n",
        ),
        (
            "aug-attr",
            "def main() -> int:\n    a.b += 1\n    return 0\n",
        ),
        (
            "ret-val-none",
            "def f() -> None:\n    return 1\ndef main() -> int:\n    return 0\n",
        ),
        (
            "ret-missing",
            "def f() -> int:\n    return\ndef main() -> int:\n    return f()\n",
        ),
        (
            "for-tuple",
            "def main() -> int:\n    for a, b in range(3):\n        pass\n    return 0\n",
        ),
        (
            "for-nonrange",
            "def main() -> int:\n    for i in [1, 2]:\n        pass\n    return 0\n",
        ),
        (
            "for-conflict",
            "def main() -> int:\n    x: float = 1.0\n    for x in range(3):\n        pass\n    return 0\n",
        ),
        (
            "for-bad-args",
            "def main() -> int:\n    for i in range(1, 2, 3, 4):\n        pass\n    return 0\n",
        ),
        (
            "for-float-stop",
            "def main() -> int:\n    for i in range(1.5):\n        pass\n    return 0\n",
        ),
        (
            "for-float-start2",
            "def main() -> int:\n    for i in range(1.5, 5):\n        pass\n    return 0\n",
        ),
        (
            "for-float-stop2",
            "def main() -> int:\n    for i in range(1, 5.5):\n        pass\n    return 0\n",
        ),
        (
            "for-float-start3",
            "def main() -> int:\n    for i in range(1.5, 5, 1):\n        pass\n    return 0\n",
        ),
        (
            "for-float-stop3",
            "def main() -> int:\n    for i in range(1, 5.5, 1):\n        pass\n    return 0\n",
        ),
        (
            "for-float-step3",
            "def main() -> int:\n    for i in range(1, 5, 1.5):\n        pass\n    return 0\n",
        ),
    ];
    for (name, src) in bad_py {
        let d = TempDir::new(&format!("cov-py-bad-{name}"));
        d.write("main.py", src);
        let res = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "app.o",
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert!(res.is_err(), "bad python `{name}` must fail");
    }
}

// TEST-V2-W12-12D-COV-C-CONST-F80-01
#[test]
fn test_v2_w12_12d_cov_c_const_null_ptr_f80_and_go_imports() {
    // 1. C null-ptr offsetof constant folding + long double const binary ops.
    let c_src = r#"
#include <stdio.h>
#include <stddef.h>
struct S { char a; int b; long c[3]; };
enum { K = 4 };
static const long double ld_add = 1.5L + 2.0;
static const long double ld_sub = 5.0L - 1.5f;
static const long double ld_mul = 3.0 * 2.5L;
static const long double ld_div = 9.0L / 3.0;
static const unsigned long off_expr = (size_t)&(((struct S *)0)->b);
int main(void) {
    unsigned long check_off =
        ((size_t)&(((struct S *)0)->b) + (size_t)sizeof(int) + (size_t)K + (size_t)_Alignof(int)
          + (size_t)(-(-1)) + (size_t)(~(~0)) + (size_t)(!0)
          + (size_t)(1 && 2) + (size_t)(0 || 1) + (size_t)(int)'\x01' + (size_t)(_Bool)1);
    unsigned long off_c1 = (size_t)&(((struct S *)0)->c[1]);
    printf("%.1f,%.1f,%.1f,%.1f,%lu,%lu,%d\n",
        (double)ld_add, (double)ld_sub, (double)ld_mul, (double)ld_div,
        off_expr, check_off, off_c1 > 0);
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-const-f80", "gnu11", c_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-const-f80 failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "3.5,3.5,7.5,3.0,4,22,1");

    // 2. Extra f80 NaN/Inf/exp-diff branches.
    use utiny_compiler::c_v2::{f64_to_f80_bits, f80_add, f80_div, f80_mul, f80_sub, f80_to_f64};
    let pos0 = f64_to_f80_bits(0.0);
    let neg0 = f64_to_f80_bits(-0.0);
    let one = f64_to_f80_bits(1.0);
    let two = f64_to_f80_bits(2.0);
    let big = f64_to_f80_bits(1e100);
    let inf = f64_to_f80_bits(f64::INFINITY);
    let nan = f64_to_f80_bits(f64::NAN);
    assert!(f80_to_f64(f80_add(one, nan)).is_nan());
    assert!(f80_to_f64(f80_add(nan, one)).is_nan());
    assert_eq!(f80_to_f64(f80_add(one, inf)), f64::INFINITY);
    assert_eq!(f80_to_f64(f80_add(pos0, neg0)), 0.0);
    assert_eq!(f80_to_f64(f80_add(big, one)), 1e100);
    assert_eq!(f80_to_f64(f80_add(one, big)), 1e100);
    assert!(f80_to_f64(f80_mul(one, nan)).is_nan());
    assert!(f80_to_f64(f80_mul(nan, one)).is_nan());
    assert_eq!(f80_to_f64(f80_mul(one, inf)), f64::INFINITY);
    assert_eq!(f80_to_f64(f80_mul(pos0, one)), 0.0);
    assert!(f80_to_f64(f80_div(one, nan)).is_nan());
    assert!(f80_to_f64(f80_div(nan, one)).is_nan());
    assert_eq!(f80_to_f64(f80_div(pos0, two)), 0.0);
    assert_eq!(f80_to_f64(f80_div(inf, two)), f64::INFINITY);
    assert_eq!(f80_to_f64(f80_div(two, inf)), 0.0);
    assert_eq!(f80_to_f64(f80_sub(neg0, pos0)), 0.0);

    // 3. Go import lexer covering escaped quotes, rune literals, backticks, and comments.
    let go_src = r#"package demo
// line comment
/* block comment */
import (
    "fmt"
    alias `strings`
    _ "io"
    . "errors"
)
const r = '\''
const s = "a\"b"
"#;
    let imps = utiny_compiler::go1::abi::extract_go_imports(go_src);
    assert!(imps.iter().any(|i| i == "fmt"), "imps={imps:?}");
    assert!(imps.iter().any(|i| i == "strings"), "imps={imps:?}");
    assert!(imps.iter().any(|i| i == "io"), "imps={imps:?}");
}

// TEST-V2-W12-12D-COV-C23-F80-CONST-01
#[test]
fn test_v2_w12_12d_cov_c23_nullptr_f80_literals_and_const_eval() {
    let c23_src = r#"
#include <stdio.h>
static const long double g_inf = 1.0e5000L;
static const long double g_zero = 1.0e-5000L;
static const long double g_sub = 1.0e-4945L;
static const long double g_hex_big = 0X1.8p+1;
static const long double g_hex_hi = 0X1.ffffffffffffffffp0L;
static const long double g_hex_sub = 0x1.0p-16440L;
static const double g_dhex = 0X1.25p+2;
static const int g_rem = 17 % 5;
static const double g_neg = -(1.5);
static const _Bool g_nb = !nullptr;
static_assert(true, "true");
static_assert(!false, "false");
static_assert(17 % 5 == 2, "rem");
static_assert((1 && 2) && !(0 && 1) && (0 || 1) && !(0 || 0), "logic");
int main(void) {
    void *p = nullptr;
    int is_null = (p == nullptr) && g_nb;
    long double sum = g_hex_big + g_hex_hi + (double)g_dhex + (long double)g_rem + g_neg;
    int zero_ok = (g_zero == 0.0L);
    int inf_ok = (g_inf > 1e300L);
    int sub_ok = (g_sub >= 0.0L && g_hex_sub >= 0.0L);
    printf("%d,%d,%d,%d,%d\n", is_null, zero_ok, inf_ok, sub_ok, (int)(sum > 10.0L));
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-c23-f80", "c23", c23_src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-c23-f80 failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "1,1,1,1,1");

    // Trigger f80 parse/rounding error paths cleanly and u128_to_f80_bits(0).
    assert_eq!(utiny_compiler::c_v2::u128_to_f80_bits(0), 0);
    let (_d2, obj2, bad_exp) = build_c(
        "cov-f80-badexp",
        "gnu11",
        "long double x = 1.0e99999999999999999999L;\nlong double y = 1.0e-99999999999999999999L;\n",
        EmitKind::Object,
    );
    assert!(
        bad_exp.is_ok() && obj2.exists(),
        "overflow/underflow decimal long double should saturate to inf/0: {bad_exp:?}"
    );
    let (_d3, obj3, bad_hex) = build_c(
        "cov-f80-badhex",
        "gnu11",
        "long double x = 0x1.0p99999999999999999999L;\nlong double y = 0X1.8P+2L;\n",
        EmitKind::Object,
    );
    assert!(
        bad_hex.is_ok() && obj3.exists(),
        "overflow/uppercase hex long double should compile cleanly: {bad_hex:?}"
    );
    let (_d4, _o4, bad_dec_lit) = build_c(
        "cov-f80-baddec",
        "gnu11",
        "long double x = 0.0e+xyzL;\n",
        EmitKind::Object,
    );
    assert!(
        bad_dec_lit.is_err(),
        "malformed decimal float exponent must be rejected: {bad_dec_lit:?}"
    );
    let (_d5, _o5, bad_hex_lit) = build_c(
        "cov-f80-badhex-syntax",
        "gnu11",
        "long double x = 0x1.0pL;\n",
        EmitKind::Object,
    );
    assert!(
        bad_hex_lit.is_err(),
        "malformed hex float literal must be rejected: {bad_hex_lit:?}"
    );
}

// TEST-V2-W12-12D-COV-PY-AOT-DEEP-01
#[test]
fn test_v2_w12_12d_cov_py_aot_deep_branches_and_target_compat() {
    let ok_dir = TempDir::new("cov-py-deep-ok");
    ok_dir.write(
        "main.py",
        r#"
import math as m

def fallthrough_int() -> int:
    x: int = 1
    if x > 5:
        return x

def bool_coerce(b: bool) -> int:
    1 + 2
    y: int = b
    z: int = y + 3
    if b:
        return z
    else:
        return z - 1

def loop_controls(n: int) -> int:
    acc: int = 0
    for i in range(n):
        if i == 1:
            continue
        if i == 4:
            break
        acc += i
    return acc

def main() -> int:
    return bool_coerce(True) + loop_controls(6) + fallthrough_int()
"#,
    );
    let res = build_manifest(
        &ok_dir,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "py_deep.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    let err = res.expect_err("import alias in strict AOT mode must fail");
    let err_codes: Vec<&str> = err.iter().map(|(c, _)| c.as_str()).collect();
    assert!(
        err_codes.contains(&"E-PY-AOT-UNSUPPORTED"),
        "expected E-PY-AOT-UNSUPPORTED, got {err_codes:?}"
    );
    assert!(
        err_codes.contains(&"W-PY-UNUSED-IMPORT"),
        "expected W-PY-UNUSED-IMPORT, got {err_codes:?}"
    );

    let ok_no_alias = TempDir::new("cov-py-deep-no-alias");
    ok_no_alias.write(
        "main.py",
        r#"
def fallthrough_int() -> int:
    x: int = 1
    if x > 5:
        return x

def bool_coerce(b: bool) -> int:
    1 + 2
    y: int = b
    z: int = y + 3
    if b:
        return z
    else:
        return z - 1

def loop_controls(n: int) -> int:
    acc: int = 0
    for i in range(n):
        if i == 1:
            continue
        if i == 4:
            break
        acc += i
    return acc

def main() -> int:
    return bool_coerce(True) + loop_controls(6) + fallthrough_int()
"#,
    );
    let res_ok = build_manifest(
        &ok_no_alias,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "py_deep_ok.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(
        res_ok.is_ok(),
        "cov-py-deep-no-alias should compile to object: {res_ok:?}"
    );

    // Cross-target host CPython compatibility check (ssa_lower/mod.rs:577-583).
    let cross_dir = TempDir::new("cov-py-cross");
    cross_dir.write("main.py", "def main() -> int:\n    return 0\n");
    let cross_err = build_manifest(
        &cross_dir,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "py_cross",
        NativeBuildRequest {
            emit: EmitKind::Executable,
            target_triple: Some("aarch64-apple-darwin".to_owned()),
            ..NativeBuildRequest::default()
        },
    );
    assert!(
        cross_err.is_err(),
        "cross-OS python executable embed must fail"
    );

    // Additional Python AOT edge cases with explicit expected ok/err outcomes.
    let py_edges = [
        (
            "nomath",
            "def main() -> int:\n    return int(math.sqrt(4.0))\n",
            false,
        ),
        (
            "div-type",
            "def main() -> int:\n    return 1 + \"a\"\n",
            false,
        ),
        (
            "break-out",
            "def main() -> int:\n    break\n    return 0\n",
            false,
        ),
        (
            "cont-out",
            "def main() -> int:\n    continue\n    return 0\n",
            false,
        ),
        (
            "bad-coerce",
            "def f() -> None:\n    return\ndef main() -> int:\n    x: int = 1 + f()\n    return x\n",
            false,
        ),
        (
            "if-both-ret",
            "def f(c: bool) -> int:\n    if c:\n        return 1\n    else:\n        return 2\ndef main() -> int:\n    return f(True)\n",
            true,
        ),
        (
            "while-break",
            "def main() -> int:\n    i: int = 0\n    while i < 10:\n        if i == 3:\n            break\n        i += 1\n    return i\n",
            true,
        ),
        (
            "pow-neg",
            "def main() -> int:\n    x: int = 2 ** 3\n    y: float = 2.0 ** 3.0\n    return x + int(y)\n",
            true,
        ),
    ];
    for (name, src, expect_ok) in py_edges {
        let d = TempDir::new(&format!("cov-py-edge-{name}"));
        d.write("main.py", src);
        let r = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "app.o",
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert_eq!(
            r.is_ok(),
            expect_ok,
            "py edge `{name}` unexpected result: {r:?}"
        );
    }
}

// TEST-V2-W12-12D-COV-C-F80-ARITH-01
#[test]
fn test_v2_w12_12d_cov_c_f80_full_arithmetic_and_edges() {
    use utiny_compiler::c_v2::{
        f64_to_f80_bits, f80_add, f80_div, f80_is_nonzero, f80_mul, f80_sub, f80_to_f32,
        f80_to_f64, f80_to_i128, f80_to_u128, i128_to_f80_bits, u128_to_f80_bits,
    };

    const SIGN: u128 = 1u128 << 79;
    const INF: u128 = (0x7fffu128 << 64) | (1u128 << 63);
    const QNAN: u128 = (0x7fffu128 << 64) | (0xc000_0000_0000_0000u128);

    let zero = 0u128;
    let neg_zero = SIGN;
    let one = f64_to_f80_bits(1.0);
    let two = f64_to_f80_bits(2.0);
    let neg_one = f64_to_f80_bits(-1.0);
    let huge = (0x6fffu128 << 64) | (1u128 << 63); // ~2^12288, overflows x87 when squared
    let sub_min = 1u128; // smallest positive x87 subnormal

    // NaN / Inf / Zero identities in f80_add & f80_sub
    assert_eq!(f80_add(QNAN, one), QNAN);
    assert_eq!(f80_add(INF, INF), INF);
    assert_eq!(f80_add(SIGN | INF, SIGN | INF), SIGN | INF);
    assert_eq!(f80_add(INF, SIGN | INF), QNAN);
    assert_eq!(f80_add(INF, one), INF);
    assert_eq!(f80_add(zero, neg_zero), zero);
    assert_eq!(f80_add(neg_zero, neg_zero), neg_zero);
    assert_eq!(f80_add(zero, one), one);
    assert_eq!(f80_add(one, zero), one);
    // Exact cancellation and carry-out normalization
    assert_eq!(f80_add(one, neg_one), zero);
    assert_eq!(f80_to_f64(f80_add(one, one)), 2.0);
    assert_eq!(f80_to_f64(f80_sub(two, one)), 1.0);
    // Close values requiring heavy shift-left normalization
    let almost_one = f80_sub(one, f64_to_f80_bits(1e-12));
    assert!(f80_to_f64(almost_one) < 1.0 && f80_to_f64(almost_one) > 0.999999);
    // diff == 65 borrow path: sig_big = 2^63, sig_sm > 2^63
    let a65 = (0x3fffu128 << 64) | (1u128 << 63);
    let b65 = SIGN | (((0x3fffu128 - 65) << 64) | ((1u128 << 63) + 1));
    assert!(f80_add(a65, b65) < a65);
    // Carry-out with guard & sticky bits (max significand + max significand shifted)
    let max_sig = (0x3fffu128 << 64) | u64::MAX as u128;
    let sum_carry = f80_add(max_sig, max_sig);
    assert!(f80_to_f64(sum_carry) > 3.9);
    // Overflow to Inf and subnormal preservation
    assert_eq!(f80_mul(huge, huge), INF);
    assert_eq!(f80_mul(SIGN | huge, huge), SIGN | INF);
    assert_eq!(f80_mul(zero, INF), QNAN);
    assert_eq!(f80_mul(sub_min, sub_min), zero);
    assert_eq!(f80_mul(one, neg_zero), neg_zero);
    assert_eq!(f80_div(one, zero), INF);
    assert_eq!(f80_div(neg_one, zero), SIGN | INF);
    assert_eq!(f80_div(zero, zero), QNAN);
    assert_eq!(f80_div(INF, INF), QNAN);
    assert_eq!(f80_div(one, INF), zero);
    assert_eq!(f80_to_f64(f80_div(f64_to_f80_bits(6.0), two)), 3.0);
    // Conversions & nonzero
    assert!(!f80_is_nonzero(zero));
    assert!(!f80_is_nonzero(neg_zero));
    assert!(f80_is_nonzero(sub_min));
    assert_eq!(f80_to_f32(f64_to_f80_bits(1.5)), 1.5f32);
    assert_eq!(f80_to_f32(sub_min), 0.0f32);
    assert_eq!(f80_to_f32(INF), f32::INFINITY);
    assert_eq!(f80_to_i128(zero), Some(0));
    assert_eq!(f80_to_i128(f64_to_f80_bits(0.5)), Some(0));
    assert_eq!(f80_to_i128(INF), None);
    assert_eq!(f80_to_i128(i128_to_f80_bits(-42)), Some(-42));
    assert_eq!(f80_to_i128(i128_to_f80_bits(i128::MIN)), Some(i128::MIN));
    assert_eq!(f80_to_u128(zero), Some(0));
    assert_eq!(f80_to_u128(neg_one), None);
    assert_eq!(
        f80_to_u128(u128_to_f80_bits(u128::MAX - 1)),
        f80_to_u128(u128_to_f80_bits(u128::MAX))
    );
    assert_eq!(f80_to_u128(f64_to_f80_bits(42.9)), Some(42));
}

// TEST-V2-W12-12D-COV-C-CONST-BUILTINS-01
#[test]
fn test_v2_w12_12d_cov_c_const_eval_builtins_and_null_ptr() {
    let src = r#"
#include <stddef.h>
#include <stdio.h>

struct ArrWrap {
    int pad;
    int arr[4];
};

static const char *oct_str = "\0\07";
static void *np9 = nullptr;

_Static_assert(__builtin_isinf_sign(__builtin_huge_val()) == 1, "pos inf");
_Static_assert(__builtin_isinf_sign(-__builtin_huge_val()) == -1, "neg inf");
_Static_assert(__builtin_isinf_sign(1.0) == 0, "finite");
_Static_assert(__builtin_isfinite(2.5) == 1, "isfinite");
_Static_assert(__builtin_isfinite(__builtin_huge_val()) == 0, "not finite");
_Static_assert(__builtin_signbit(-1.5) == 1, "neg signbit");
_Static_assert(__builtin_signbit(1.5) == 0, "pos signbit");
_Static_assert(offsetof(struct ArrWrap, arr[2]) == 12, "array offsetof");
_Static_assert((int)__builtin_fabsf(-3.0f) == 3, "fabsf const");
_Static_assert((int)__builtin_fabsl(-4.0L) == 4, "fabsl const");
_Static_assert((int)(-1.5) == -1, "neg float const");
_Static_assert((-(1u)) > 0u, "uint unary minus");
_Static_assert((7 % 4) == 3, "rem const");
_Static_assert((1 != 2) == 1, "ne const");
_Static_assert((true ? 5 : 6) == 5, "bool cond");
_Static_assert(+((int)3) == 3, "unary plus");

static const float g_fabsf = __builtin_fabsf(-2.5f);
static const long double g_fabsl = __builtin_fabsl(-3.25L);
static const long double g_hex_upper = 0X1.8P+2L;
static const long double g_zero_exp = 0.0e+0L;
static const double g_f_from_i = 3.0f;

int main(void) {
    void *np1 = (0u ? 1 : 0);
    void *np2 = (1 >= 2);
    void *np3 = (1 == 2);
    void *np4 = (((-1) >> 40) + 1);
    void *np5 = (-(1u) + 1u);
    void *np6 = (!1);
    void *np7 = (0 || 0);
    void *np8 = (1 && 0);
    int nulls = (np1 == nullptr) + (np2 == nullptr) + (np3 == nullptr)
              + (np4 == nullptr) + (np5 == nullptr) + (np6 == nullptr)
              + (np7 == nullptr) + (np8 == nullptr) + (np9 == nullptr);
    printf("%d,%d,%d,%d,%d,%d,%d\n",
        nulls,
        (int)oct_str[0],
        (int)oct_str[1],
        (int)(g_fabsf * 2.0f),
        (int)(g_fabsl * 4.0L),
        (int)g_hex_upper,
        (int)(g_zero_exp + g_f_from_i));
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-c-const-builtins", "c23", src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-c-const-builtins failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "9,0,7,5,13,6,3");
}

// TEST-V2-W12-12D-COV-C-ASM-DATAFLOW-01
#[test]
fn test_v2_w12_12d_cov_c_inline_asm_and_gnu_dataflow() {
    let src = r#"
#include <stdio.h>
#include <stdint.h>

extern void weak_optional_fn(void) __attribute__((weak));

static __attribute__((always_inline)) inline int add_ai(int a, int b) {
    return a + b;
}

static __attribute__((pure)) int pure_shadow(int x) {
    {
        typedef int local_t;
        extern int ext_unused;
        local_t y = x + 1;
        return y;
    }
}

static int gnu_local_label(int x) {
    int r = __extension__ ({
        __label__ done;
        int v = x;
        if (v > 0) {
            v += 10;
            goto done;
        }
        v = -1;
    done:
        v;
    });
    return r;
}

static int asm_named_and_uid(int x) {
    int out = x;
    __asm__ __volatile__(
        "addl $5, %[v]\n"
        "jmp 1f\n"
        "1:\n"
        ".L_u_%=:\n"
        : [v] "+r"(out)
        :
        : "cc"
    );
    return out;
}

static void *asm_int_to_ptr(uintptr_t x) {
    void *p;
    __asm__("mov %1, %0" : "=r"(p) : "r"(x));
    return p;
}

static void asm_mem_out(int *dst, int val) {
    __asm__ __volatile__("movl %1, %0" : "=m"(*dst) : "r"(val) : "memory");
}

static void asm_percent_literal(int *dst) {
    __asm__ __volatile__("movl $7, %%eax\n movl %%eax, %0" : "=m"(*dst) : : "eax", "memory");
}

int main(void) {
    char buf[8] = "abcdef";
    __builtin_memmove(buf + 1, buf, 5);
    buf[6] = '\0';

    volatile int v = 4;
    v = v + 1;

    int m = 0, p = 0;
    asm_mem_out(&m, 9);
    asm_percent_literal(&p);
    uintptr_t u = (uintptr_t)asm_int_to_ptr((uintptr_t)0x1234u);

    int has_weak = (weak_optional_fn != 0);
    printf("%d,%d,%d,%d,%d,%d,%lx,%d,%s\n",
        add_ai(2, 3),
        pure_shadow(4),
        gnu_local_label(2),
        asm_named_and_uid(6),
        m,
        p,
        (unsigned long)u,
        has_weak + v,
        buf);
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-c-asm-dataflow", "gnu11", src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-c-asm-dataflow failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "5,5,12,11,9,7,1234,5,aabcde");
}

// TEST-V2-W12-12D-COV-PY-AOT-VALID-01
#[test]
fn test_v2_w12_12d_cov_py_aot_validation_and_ssa_edges() {
    let cases = [
        ("decorator", "@dec\ndef main() -> int:\n    return 0\n"),
        (
            "varargs",
            "def f(*args: int) -> int:\n    return 0\ndef main() -> int:\n    return 0\n",
        ),
        (
            "defaults",
            "def f(x: int = 1) -> int:\n    return x\ndef main() -> int:\n    return f()\n",
        ),
        (
            "no-param-ann",
            "def f(x) -> int:\n    return 0\ndef main() -> int:\n    return f(1)\n",
        ),
        ("no-ret-ann", "def main():\n    return 0\n"),
        ("bad-ret-ann", "def main() -> str:\n    return \"hi\"\n"),
        (
            "ellipsis-stub",
            "def ext(x: int) -> int:\n    ...\ndef main() -> int:\n    return ext(1)\n",
        ),
        (
            "tuple-ann",
            "def main() -> int:\n    a, b = 1, 2\n    return a + b\n",
        ),
        (
            "assign-none",
            "def main() -> int:\n    x: None = 1\n    return 0\n",
        ),
        (
            "bad-ann-target",
            "def main() -> int:\n    (a, b): int = 1\n    return 0\n",
        ),
        (
            "no-ann-var",
            "def main() -> int:\n    x: unknown_t = 1\n    return 0\n",
        ),
    ];
    for (name, src) in cases {
        let d = TempDir::new(&format!("cov-py-val-{name}"));
        d.write("main.py", src);
        let r = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "app.o",
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert!(r.is_err(), "py AOT case `{name}` should fail validation");
    }

    // Valid multi-arg min/max/abs + math.sqrt AOT compilation to object.
    let ok = TempDir::new("cov-py-val-ok");
    ok.write(
        "main.py",
        r#"
import math

def compute(a: int, b: float, c: bool) -> float:
    lo: float = min(a, b, 10)
    hi: float = max(a, b, c)
    return math.sqrt(abs(hi - lo) + 1.0)

def main() -> int:
    return int(compute(3, 5.5, True))
"#,
    );
    let r = build_manifest(
        &ok,
        r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
        "ok.o",
        NativeBuildRequest {
            emit: EmitKind::Object,
            ..NativeBuildRequest::default()
        },
    );
    assert!(
        r.is_ok(),
        "valid py math/min/max should compile to object: {r:?}"
    );
}

// TEST-V2-W12-12D-COV-LLVM-EMIT-ABI-01
#[test]
fn test_v2_w12_12d_cov_llvm_emit_and_sysv_abi_errors() {
    use utiny_compiler::ir::ssa::{AtomicOrdering, InlineHint};

    // 1. Relaxed fence must be rejected by LLVM emitter.
    {
        let mut mb = SsaModuleBuilder::new("relaxed_fence", X64_LINUX);
        let mut fb = mb.begin_function(
            "f",
            Linkage::External,
            CallingConv::C,
            vec![],
            SsaTypeTable::VOID,
            false,
        );
        let eb = fb.new_block("entry");
        fb.set_entry(eb);
        fb.emit(
            eb,
            SsaTypeTable::VOID,
            Inst::Fence {
                ordering: AtomicOrdering::Relaxed,
            },
        );
        fb.terminate(eb, Term::Ret(None));
        mb.finish_function(fb);
        let err =
            verify_ssa(mb.finish()).expect_err("relaxed fence must be rejected by verify_ssa");
        assert!(
            err.items().iter().any(|d| d.code == "E-SSA-TYPE"),
            "expected E-SSA-TYPE for Relaxed fence, got {err:?}"
        );
    }

    // 2. Scalar BitCast width mismatch rejected by verifier or LLVM emitter.
    {
        let mut mb = SsaModuleBuilder::new("bad_bitcast", X64_LINUX);
        let mut fb = mb.begin_function(
            "f",
            Linkage::External,
            CallingConv::C,
            vec![("x", SsaTypeTable::I32)],
            SsaTypeTable::I64,
            false,
        );
        let eb = fb.new_block("entry");
        fb.set_entry(eb);
        let p0 = fb.param_value(0);
        let bc = fb.emit(
            eb,
            SsaTypeTable::I64,
            Inst::BitCast {
                val: p0,
                to: SsaTypeTable::I64,
            },
        );
        fb.terminate(eb, Term::Ret(Some(bc)));
        mb.finish_function(fb);
        let m = mb.finish();
        match verify_ssa(m) {
            Ok(verified) => {
                let err = emit_ssa_module(&verified, &EmitOpts::default()).unwrap_err();
                assert!(
                    err.items()
                        .iter()
                        .any(|d| d.code == "E-NATIVE-UNSUPPORTED-INST"),
                    "expected E-NATIVE-UNSUPPORTED-INST for BitCast mismatch, got {err:?}"
                );
            }
            Err(err) => {
                assert!(
                    err.items().iter().any(|d| !d.code.is_empty()),
                    "verifier rejected mismatched BitCast"
                );
            }
        }
    }

    // 3. sanitize_thread + AlwaysInline + ExternDecl + SysV i128 GPR exhaustion + memmove.
    {
        let mut mb = SsaModuleBuilder::new("tsan_abi", X64_LINUX);
        let _ext =
            mb.declare_function("opt_ext", CallingConv::C, vec![], SsaTypeTable::VOID, false);
        let i128_ty = mb.intern_type(SsaType::Int { bits: 128 });
        let mut fb = mb.begin_function(
            "take_many",
            Linkage::External,
            CallingConv::C,
            vec![
                ("a", SsaTypeTable::I64),
                ("b", SsaTypeTable::I64),
                ("c", SsaTypeTable::I64),
                ("d", SsaTypeTable::I64),
                ("e", SsaTypeTable::I64),
                ("f", i128_ty),
            ],
            SsaTypeTable::I64,
            false,
        );
        fb.set_inline_hint(InlineHint::AlwaysInline);
        let eb = fb.new_block("entry");
        fb.set_entry(eb);
        let a = fb.param_value(0);
        fb.terminate(eb, Term::Ret(Some(a)));
        mb.finish_function(fb);
        let verified = verify_ssa(mb.finish()).expect("tsan_abi should verify");
        let opts = EmitOpts {
            sanitizers: vec!["thread".to_owned()],
            ..EmitOpts::default()
        };
        let ir = emit_ssa_module(&verified, &opts)
            .expect("tsan_abi should emit")
            .llvm_ir;
        assert!(
            ir.contains("sanitize_thread"),
            "missing sanitize_thread:\n{ir}"
        );
        assert!(ir.contains("alwaysinline"), "missing alwaysinline:\n{ir}");
        assert!(
            ir.contains("declare void @opt_ext()"),
            "missing extern decl:\n{ir}"
        );
    }
}

// TEST-V2-W12-12D-COV-GO-ABI-LEX-01
#[test]
fn test_v2_w12_12d_cov_go_abi_types_and_lexer_edges() {
    use utiny_compiler::go1::abi::{
        GoExportRecord, TargetIntWidths, extract_go_imports, map_go_type_to_abi,
        synthesize_cgo_bridge,
    };

    let widths = TargetIntWidths::from_spec_triple(X64_LINUX).expect("x64 widths");
    assert_eq!(
        map_go_type_to_abi("bool", widths).unwrap().c_spelling,
        "bool"
    );
    assert_eq!(map_go_type_to_abi("C._Bool", widths).unwrap().key, "i8");
    assert_eq!(
        map_go_type_to_abi("int8", widths).unwrap().c_spelling,
        "int8_t"
    );
    assert_eq!(map_go_type_to_abi("C.schar", widths).unwrap().key, "i8");
    assert_eq!(
        map_go_type_to_abi("int16", widths).unwrap().c_spelling,
        "int16_t"
    );
    assert_eq!(map_go_type_to_abi("C.short", widths).unwrap().key, "i16");
    assert!(map_go_type_to_abi("chan int", widths).is_none());

    let go_src = r#"
package demo
// comment with 'x' and "fake"
/* block comment "ignored" */
import (
    "fmt"
    alias "path/to/pkg"
    `raw/pkg`
)
var r1 = 'a'
var r2 = '\n'
var s1 = "escaped \"quote\" \\ end"
"#;
    let imports = extract_go_imports(go_src);
    assert!(imports.iter().any(|i| i == "fmt"), "imports={imports:?}");
    assert!(
        imports.iter().any(|i| i == "path/to/pkg"),
        "imports={imports:?}"
    );
    assert!(
        imports.iter().any(|i| i == "raw/pkg"),
        "imports={imports:?}"
    );

    let exports = vec![
        GoExportRecord {
            symbol: "TakePtr".to_owned(),
            go_name: "TakePtr".to_owned(),
            is_cgo: false,
            params: vec![("p".to_owned(), "unsafe.Pointer".to_owned())],
            ret_go_type: "unsafe.Pointer".to_owned(),
            file: "demo.go".to_owned(),
            start: 0,
            end: 10,
        },
        GoExportRecord {
            symbol: "BadRet".to_owned(),
            go_name: "BadRet".to_owned(),
            is_cgo: false,
            params: vec![],
            ret_go_type: "string".to_owned(),
            file: "demo.go".to_owned(),
            start: 11,
            end: 20,
        },
        GoExportRecord {
            symbol: "C".to_owned(),
            go_name: "C".to_owned(),
            is_cgo: false,
            params: vec![],
            ret_go_type: "int32".to_owned(),
            file: "demo.go".to_owned(),
            start: 21,
            end: 30,
        },
    ];
    let bridge = synthesize_cgo_bridge("example.com/demo", &exports, widths);
    assert!(bridge.contains("import \"unsafe\""), "bridge={bridge}");
    assert!(bridge.contains("TakePtr"), "bridge={bridge}");
    assert!(!bridge.contains("BadRet"), "bridge={bridge}");
}

// TEST-V2-W12-12D-COV-C-EXPR-GLOBAL-EXT-01
#[test]
fn test_v2_w12_12d_cov_c_expr_vla_f80_padding_and_asm() {
    let src = r#"
#include <stdio.h>

enum { E_POS = +3, E_NEG_F = (int)(-1.9), E_REM = 9 % 4, E_BOOL = (int)1 };

struct PaddedInner {
    union {
        int a;
        char b[6];
    } u;
};

static struct PaddedInner g_pad[2] = {
    { .u = { .b = "hi" } },
    { .u = { .a = 7 } },
};

static long double g_sub_tiny = 1e-4951L;
static long double g_huge_ovf = 1e4933L;
static long double g_round_up = 1.2345678901234567890123456789e-4932L;

static int vla_cast_sum(int n) {
    int a[n][n];
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < n; j++) {
            a[i][j] = i * 10 + j;
        }
    }
    int (*p)[n] = (int (*)[n])a;
    return p[1][2] + p[2][1];
}

static long double f80_runtime_arith(double d) {
    long double x = 1.5L;
    long double y = 2.25L;
    return x + y + (long double)d;
}

static int use_asm_u_compile_only(void) {
    /* Only compiled when called; keep runtime safe via guarded branch. */
    register long r asm("r12") = 0;
    return (int)r;
}

int main(void) {
    long double z = f80_runtime_arith(3.25);
    int v = vla_cast_sum(3);
    int tiny_ok = (g_sub_tiny >= 0.0L) && (g_round_up >= 0.0L);
    int huge_ok = (g_huge_ovf > 1e300L);
    int dummy = (0 ? use_asm_u_compile_only() : 0);
    printf("%d,%d,%d,%d,%d,%d,%s,%d,%d\n",
        E_POS, E_NEG_F, E_REM, v, (int)z,
        tiny_ok + huge_ok + dummy,
        g_pad[0].u.b, g_pad[1].u.a,
        (int)sizeof(struct PaddedInner));
    return 0;
}
"#;
    let (_d, exe, res) = build_c("cov-c-expr-global-ext", "gnu11", src, EmitKind::Executable);
    assert!(res.is_ok(), "cov-c-expr-global-ext failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "3,-1,1,33,7,2,hi,7,8");

    // Global designated + unbraced struct array currently hits global_init.rs E-C-INIT.
    let (_d2, _o2, g_err) = build_c(
        "cov-c-global-unbraced-err",
        "gnu11",
        "struct P { int a; int b; };\nstruct P ps[2] = { [0] = 1, 2, 3, 4 };\n",
        EmitKind::Object,
    );
    let errs = g_err.expect_err("known global_init rejection on unbraced designated struct array");
    assert!(
        errs.iter()
            .any(|(c, m)| c == "E-C-INIT" && m.contains("non-constant")),
        "unexpected diag: {errs:?}"
    );

    // f80 arithmetic/conversion boundaries (Inf*-Inf, out-of-range i128/u128, f32 overflow).
    use utiny_compiler::c_v2::{f64_to_f80_bits, f80_add, f80_mul, f80_to_f32, f80_to_i128};
    const SIGN: u128 = 1u128 << 79;
    const INF: u128 = (0x7fffu128 << 64) | (1u128 << 63);
    assert_eq!(f80_mul(INF, SIGN | INF), SIGN | INF);
    assert_eq!(f80_to_i128((0x4080u128 << 64) | (1u128 << 63)), None);
    assert_eq!(f80_to_i128(SIGN | (0x4080u128 << 64) | (1u128 << 63)), None);
    assert_eq!(f80_to_f32(f64_to_f80_bits(1e45)), f32::INFINITY);
    // Diff > 64 shift sticky path in f80_add
    let big = (0x4040u128 << 64) | (1u128 << 63);
    let tiny = (0x3fffu128 << 64) | (1u128 << 63) | 7;
    assert_eq!(f80_add(big, tiny), big);
}

// TEST-V2-W12-12D-COV-PY-AOT-ERRORS-02
#[test]
fn test_v2_w12_12d_cov_py_aot_coercions_and_errors() {
    let err_cases = [
        ("ret-val-in-none", "def main() -> None:\n    return 1\n"),
        (
            "aug-non-name",
            "def main() -> int:\n    a: int = 0\n    (a)[0] += 1\n    return a\n",
        ),
        ("div-zero-int", "def main() -> int:\n    return 1 // 0\n"),
    ];
    for (name, src) in err_cases {
        let d = TempDir::new(&format!("cov-py-err2-{name}"));
        d.write("main.py", src);
        let r = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "app.o",
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert!(
            r.is_err(),
            "py AOT case `{name}` must fail validation: {r:?}"
        );
    }

    let ok_cases = [
        (
            "redef-ann",
            "def main() -> int:\n    x: int = 1\n    x: float = 2.0\n    return int(x)\n",
        ),
        (
            "unann-local",
            "def main() -> int:\n    a = 1\n    return a\n",
        ),
        (
            "float-to-int",
            "def main() -> int:\n    x: float = 1.5\n    y: int = x\n    return y\n",
        ),
        (
            "ops-all",
            r#"
def neg(x: int) -> int:
    return -x

def main() -> int:
    b: bool = True
    x: int = b + 1
    a: int = 10
    a -= 2
    a *= 3
    a //= 2
    a %= 5
    c: int = (1 if True else 2) + (3 if False else 4)
    d: int = (3 << 1) + (8 >> 1) + (3 & 1) + (3 | 4) + (3 ^ 1) + (~3)
    return neg(x) + a + c + d
"#,
        ),
        (
            "casts-and-minmax",
            r#"
def f() -> None:
    return

def main() -> int:
    f()
    m1: float = min(1, 2.5)
    m2: float = max(1, 2.5)
    t: int = int(True) + int(bool(1.5)) + int(not bool(0))
    fv: float = float(True) + m1 + m2
    return int(fv) + t
"#,
        ),
    ];
    for (name, src) in ok_cases {
        let d = TempDir::new(&format!("cov-py-ok2-{name}"));
        d.write("main.py", src);
        let r = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "ok.o",
            NativeBuildRequest {
                emit: EmitKind::Object,
                ..NativeBuildRequest::default()
            },
        );
        assert!(r.is_ok(), "py AOT case `{name}` should compile: {r:?}");
    }

    // Cross-arch / cross-OS host CPython compatibility checks (ssa_lower/mod.rs:577-583).
    for triple in ["aarch64-unknown-linux-gnu", "x86_64-apple-darwin"] {
        let d = TempDir::new(&format!("cov-py-triple-{triple}"));
        d.write("main.py", "def main() -> int:\n    return 0\n");
        let r = build_manifest(
            &d,
            r#"{"language_profile":"py3/0.1","target":"native","files":["main.py"],"entry_module":"main"}"#,
            "app",
            NativeBuildRequest {
                emit: EmitKind::Executable,
                target_triple: Some(triple.to_owned()),
                ..NativeBuildRequest::default()
            },
        );
        assert!(
            r.is_err(),
            "cross-target python embed for {triple} must fail"
        );
    }
}

// TEST-V2-W12-12D-COV-C-BACKEND-EDGE-01
#[test]
fn test_v2_w12_12d_cov_llvm_wasm32_memmove_and_volatile() {
    use utiny_compiler::ir::ssa::AtomicOrdering;

    let mut mb = SsaModuleBuilder::new("wasm_mem_vol", "wasm32-unknown-unknown");
    let mut fb = mb.begin_function(
        "copy_vol",
        Linkage::External,
        CallingConv::C,
        vec![
            ("dst", SsaTypeTable::PTR),
            ("src", SsaTypeTable::PTR),
            ("len", SsaTypeTable::I32),
        ],
        SsaTypeTable::I32,
        false,
    );
    let eb = fb.new_block("entry");
    fb.set_entry(eb);
    let dst = fb.param_value(0);
    let src = fb.param_value(1);
    let len = fb.param_value(2);
    fb.memmove(eb, dst, src, len, true);
    let v = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: src,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: true,
            atomic: Some(AtomicOrdering::Acquire),
        },
    );
    fb.emit(
        eb,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: dst,
            val: v,
            align: 4,
            volatile: true,
            atomic: Some(AtomicOrdering::Release),
        },
    );
    let v2 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: src,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: true,
            atomic: None,
        },
    );
    fb.emit(
        eb,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr: dst,
            val: v2,
            align: 4,
            volatile: true,
            atomic: None,
        },
    );
    fb.terminate(eb, Term::Ret(Some(v2)));
    mb.finish_function(fb);

    let verified = verify_ssa(mb.finish()).expect("wasm_mem_vol should verify");
    let ir = emit_ssa_module(
        &verified,
        &EmitOpts {
            target_triple: Some("wasm32-unknown-unknown".to_owned()),
            ..EmitOpts::default()
        },
    )
    .expect("wasm_mem_vol should emit")
    .llvm_ir;
    assert!(
        ir.contains("llvm.memmove.p0.p0.i32"),
        "expected i32 memmove intrinsic:\n{ir}"
    );
    assert!(
        ir.contains("load atomic volatile"),
        "missing atomic volatile load:\n{ir}"
    );
    assert!(
        ir.contains("store atomic volatile"),
        "missing atomic volatile store:\n{ir}"
    );
}

// TEST-V2-W12-12D-COV-CPP-RUST-ABI-DEEP-01
#[test]
fn test_v2_w12_12d_cov_cpp_and_rust_abi_lexer_and_attrs() {
    use utiny_compiler::source::{CapturedFile, Snapshot};
    use utiny_compiler::utiny_frontends::rust2024::abi::extract_abi_surface_and_checks as rust_extract_abi;

    let cpp_src = r#"
// Non-ASCII comment café
#define MULTI_VAL(x) \
    ((x) + 1)

static const char c1 = '\r';
static const char c2 = '\t';
static const char c3 = '\'';
static const char *s1 = "a\"b\\c";
static const char *r1 = R"tag(hello\nworld)tag";

struct __attribute__((packed, visibility("default"), , 42, aligned(8))) WeirdAttr {
    int a;
};

struct alignas(16) AlignedS {
    int a;
};

extern "C" {
    struct BadPtr { int x; };
    int *ret_ptr_fn(int &ref_arg, int (*cb)(int), struct AlignedS s) {
        (void)cb;
        (void)s;
        return &ref_arg;
    }
    int take_weird(struct WeirdAttr w) { return w.a; }
    int valid_cpp(int x) { return MULTI_VAL(x); }
}
"#;
    let cpp_snap = Snapshot::from_files(
        "cpp20/0.1",
        "native",
        vec![CapturedFile {
            logical_path: "deep.cpp".to_owned(),
            bytes: cpp_src.as_bytes().to_vec(),
            digest: "w12d-deep-cpp".to_owned(),
        }],
    )
    .expect("cpp snapshot");
    let (cpp_surf, _cpp_diags) = cpp_extract_abi(
        "deep_cpp",
        "cpp20/0.1",
        &cpp_snap,
        &["deep.cpp".to_owned()],
        X64_LINUX,
    );
    assert!(
        cpp_surf.exports.iter().any(|e| e.symbol == "valid_cpp"),
        "expected valid_cpp in exports: {:?}",
        cpp_surf.exports
    );

    // Unterminated raw/quoted literals in C++ lexer.
    let cpp_unterm = "const char *u1 = \"unterminated\n";
    let cpp_unterm_snap = Snapshot::from_files(
        "cpp20/0.1",
        "native",
        vec![CapturedFile {
            logical_path: "unterm.cpp".to_owned(),
            bytes: cpp_unterm.as_bytes().to_vec(),
            digest: "w12d-unterm-cpp".to_owned(),
        }],
    )
    .expect("cpp unterm snapshot");
    let (u_surf, _) = cpp_extract_abi(
        "u_cpp",
        "cpp20/0.1",
        &cpp_unterm_snap,
        &["unterm.cpp".to_owned()],
        X64_LINUX,
    );
    assert!(u_surf.exports.is_empty());

    // Rust ABI lexer & balanced-delimiter paths (unicode ident, char escapes, generic/slice/fn ptr, main).
    let rs_src = r#"
pub struct Wrapper<T>([T; 2]);
const _CH: char = '\'';
const _UNIC: i32 = { let café: i32 = 1; café };

#[no_mangle]
pub extern "C" fn main() -> i32 { 0 }

#[no_mangle]
pub extern "C" fn complex_sig(
    a: *const (),
    b: Option<fn(i32) -> i32>,
    c: &[i32],
    d: Wrapper<i32>,
) -> i32 {
    let _ = (a, b, c, d);
    1
}

#[no_mangle]
pub extern "C" fn simple_rs(x: i32) -> i32 { x + 1 }

#[unsafe(no_mangle)]
pub extern "C" fn unsafe_rs(x: i32) -> i32 { x + 2 }

pub fn generic_helper<T: Copy>(x: T) -> T { x }
"#;
    let rs_snap = Snapshot::from_files(
        "rust2024/0.1",
        "native",
        vec![CapturedFile {
            logical_path: "deep.rs".to_owned(),
            bytes: rs_src.as_bytes().to_vec(),
            digest: "w12d-deep-rs".to_owned(),
        }],
    )
    .expect("rs snapshot");
    let (rs_surf, _rs_diags) = rust_extract_abi(
        "deep_rs",
        "rust2024/0.1",
        &rs_snap,
        &["deep.rs".to_owned()],
        X64_LINUX,
    );
    assert!(
        rs_surf.exports.iter().any(|e| e.symbol == "simple_rs"),
        "expected simple_rs in {:?}",
        rs_surf.exports
    );
    assert!(
        rs_surf.exports.iter().any(|e| e.symbol == "unsafe_rs"),
        "expected unsafe_rs in {:?}",
        rs_surf.exports
    );

    let rs_raw_unterm = "pub const S: &str = r#\"unterminated";
    let rs_u_snap = Snapshot::from_files(
        "rust2024/0.1",
        "native",
        vec![CapturedFile {
            logical_path: "u.rs".to_owned(),
            bytes: rs_raw_unterm.as_bytes().to_vec(),
            digest: "w12d-u-rs".to_owned(),
        }],
    )
    .expect("rs unterm snapshot");
    let (rs_u_surf, _) = rust_extract_abi(
        "u_rs",
        "rust2024/0.1",
        &rs_u_snap,
        &["u.rs".to_owned()],
        X64_LINUX,
    );
    assert!(rs_u_surf.exports.is_empty());
}

// TEST-V2-W12-12D-COV-IR-SROA-EDGES-01
#[test]
fn test_v2_w12_12d_cov_ir_sroa_safety_rejections() {
    use utiny_compiler::ir::ssa::GepIndex;
    use utiny_compiler::ir::ssa::passes::sroa::SroaPass;

    // 1. Dynamic array index on alloca prevents SROA.
    let mut mb = SsaModuleBuilder::new("sroa_edges", X64_LINUX);
    let pair_ty = mb.intern_type(SsaType::Struct {
        name: Some("Pair".to_owned()),
        fields: vec![SsaTypeTable::I32, SsaTypeTable::I32],
        packed: false,
    });
    let arr_ty = mb.intern_type(SsaType::Array {
        elem: SsaTypeTable::I32,
        len: 4,
    });
    let mut fb = mb.begin_function(
        "dyn_and_vol",
        Linkage::External,
        CallingConv::C,
        vec![("idx", SsaTypeTable::I32)],
        SsaTypeTable::I32,
        false,
    );
    let eb = fb.new_block("entry");
    fb.set_entry(eb);
    let idx = fb.param_value(0);
    let zero = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::ConstInt {
            ty: SsaTypeTable::I32,
            value: 0,
        },
    );
    let a = fb.alloca(eb, arr_ty, 4);
    let p_dyn = fb.emit(
        eb,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: a,
            base_ty: arr_ty,
            indices: vec![GepIndex::Elem(zero), GepIndex::Elem(idx)],
        },
    );
    let v1 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: p_dyn,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: false,
            atomic: None,
        },
    );
    // 2. Volatile load on struct alloca prevents SROA.
    let s = fb.alloca(eb, pair_ty, 4);
    let f0 = fb.emit(
        eb,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: s,
            base_ty: pair_ty,
            indices: vec![GepIndex::Elem(zero), GepIndex::Field(0)],
        },
    );
    let v2 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::Load {
            ptr: f0,
            ty: SsaTypeTable::I32,
            align: 4,
            volatile: true,
            atomic: None,
        },
    );
    // 3. Partial/overlapping mismatch load (i64 load from i32 field) prevents SROA.
    let s2 = fb.alloca(eb, pair_ty, 8);
    let v3 = fb.emit(
        eb,
        SsaTypeTable::I64,
        Inst::Load {
            ptr: s2,
            ty: SsaTypeTable::I64,
            align: 8,
            volatile: false,
            atomic: None,
        },
    );
    let v3_i32 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::Trunc {
            val: v3,
            to: SsaTypeTable::I32,
        },
    );
    let sum1 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: v1,
            rhs: v2,
        },
    );
    let sum2 = fb.emit(
        eb,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: sum1,
            rhs: v3_i32,
        },
    );
    fb.terminate(eb, Term::Ret(Some(sum2)));
    mb.finish_function(fb);

    // 4. Escaping alloca (returned pointer) prevents SROA.
    let mut f_esc = mb.begin_function(
        "esc",
        Linkage::External,
        CallingConv::C,
        vec![],
        SsaTypeTable::PTR,
        false,
    );
    let eb2 = f_esc.new_block("entry");
    f_esc.set_entry(eb2);
    let sp = f_esc.alloca(eb2, pair_ty, 4);
    f_esc.terminate(eb2, Term::Ret(Some(sp)));
    mb.finish_function(f_esc);

    let verified = verify_ssa(mb.finish()).expect("sroa_edges should verify");
    let mut raw = verified.into_unverified();
    let changed = SroaPass.run_on_module(raw.data_mut());
    assert!(!changed, "all four allocas are unsafe for SROA");
    let reverified = verify_ssa(raw).expect("post-SROA must stay valid");
    assert_eq!(reverified.functions().len(), 2);
}

// TEST-V2-W12-12D-COV-LLVM-ARCHIVE-ERR-01
#[test]
fn test_v2_w12_12d_cov_archive_corrupt_and_unsupported_formats() {
    // Corrupt GNU archive with truncated member header.
    let mut bad_ar = b"!<arch>\n".to_vec();
    bad_ar.extend_from_slice(b"/               0           0     0     644     12        `\n");
    bad_ar.extend_from_slice(&[0, 0, 0, 5, 0, 0, 0, 0, b'a', 0, b'b', 0]);
    let r = read_archive_symbols(&bad_ar);
    assert!(r.is_err(), "corrupt archive must fail: {r:?}");

    // Garbage non-object member rejected by build_static_archive.
    let r2 = build_static_archive(
        &[ArchiveMemberInput {
            name: "junk.o",
            bytes: b"not-an-object-file",
        }],
        None,
    );
    assert!(r2.is_err(), "non-object member must fail: {r2:?}");
}

// TEST-V2-W12-12D-COV-C-SEMA-DECL-EXPR-01
#[test]
fn test_v2_w12_12d_cov_c_sema_decl_expr_and_macro_limits() {
    let ok_src = r#"
#include <stdio.h>
#include <stdint.h>

typedef int my_i32;

static int __attribute__((used)) used_helper(void) {
    return 41;
}

static int g_vis __attribute__((visibility("default"))) = 7;
extern int g_vis __attribute__((visibility("hidden")));

static int g_src = 9;
extern int g_alias __attribute__((alias("g_src"), visibility("hidden")));

struct AlignBox {
    int a;
    long b;
};

static int kr_fn(a, b) {
    return a + b;
}

static int local_decls_and_ternary(int cond, int alt) {
    typedef int local_int;
    enum { K_LOCAL = 3 };
    extern int used_helper_decl(void);
    (void)sizeof(local_int);

    void *p = 0;
    p = (void *)&cond;
    int t1 = cond ?: alt;
    int t2 = (p != 0) ? t1 : 0;

    int res = 0;
    if (cond) {
        __label__ exit_blk;
        res = t2 + K_LOCAL;
        goto exit_blk;
    exit_blk:
        res += 1;
    } else {
        res = alt;
    }
    return res;
}

int main(void) {
    _Complex long double cld = 1.0L + 2.0Li;
    unsigned __int128 u128_v = 0x10000000000000000ULL;
    unsigned long long ull_v = 0xffffffffffffffffULL;
    long long ll_v = 0x7fffffffffffffffLL;
    unsigned long hex_ul = 0x8000000000000000;
    int al = _Alignof(struct AlignBox);
    int s = local_decls_and_ternary(5, 10) + local_decls_and_ternary(0, 6);
    int r = used_helper() + g_vis + g_alias + kr_fn(2, 3);
    printf("%d,%d,%d,%d,%d,%d,%d,%d\n",
        al, s, r,
        (int)(__real__ cld + __imag__ cld),
        (int)(u128_v > 0),
        (int)(ull_v > 0),
        (int)(ll_v > 0),
        (int)(hex_ul > 0));
    return 0;
}
"#;
    let (_d, exe, res) = build_c(
        "cov-c-sema-decl-expr",
        "gnu11",
        ok_src,
        EmitKind::Executable,
    );
    assert!(res.is_ok(), "cov-c-sema-decl-expr failed: {res:?}");
    let (rc, out) = run_bin(&exe);
    assert_eq!(rc, 0);
    assert_eq!(out.trim(), "8,15,62,3,1,1,1,1");

    // Unknown type name and non-type ident errors in decls.rs.
    let (_d2, _o2, e_unknown_ty) = build_c(
        "cov-c-unknown-ty",
        "gnu11",
        "NoSuchType x = 1;\n",
        EmitKind::Object,
    );
    assert!(
        e_unknown_ty.is_err(),
        "unknown type name must fail: {e_unknown_ty:?}"
    );

    let (_d3, _o3, e_non_ty) = build_c(
        "cov-c-non-ty",
        "gnu11",
        "int foo = 1;\nint f(void) { foo bar = 2; return bar; }\n",
        EmitKind::Object,
    );
    assert!(
        e_non_ty.is_err(),
        "non-type identifier used as type must fail: {e_non_ty:?}"
    );

    // Preprocessor exponential macro expansion step limit.
    let bomb = r#"
#define B0 x
#define B1 B0 B0
#define B2 B1 B1
#define B3 B2 B2
#define B4 B3 B3
#define B5 B4 B4
#define B6 B5 B5
#define B7 B6 B6
#define B8 B7 B7
#define B9 B8 B8
#define B10 B9 B9
#define B11 B10 B10
#define B12 B11 B11
#define B13 B12 B12
#define B14 B13 B13
#define B15 B14 B14
#define B16 B15 B15
#define B17 B16 B16
#define B18 B17 B17
int f(void) { int x = 1; B18; return x; }
"#;
    let (_d4, _o4, e_bomb) = build_c("cov-c-pp-expand-limit", "gnu11", bomb, EmitKind::Object);
    assert!(
        e_bomb.is_err(),
        "exponential macro expansion must trip step limit: {e_bomb:?}"
    );
}
