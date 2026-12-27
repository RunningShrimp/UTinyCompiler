//! Milestone 2B-2 tests for `utiny_frontend_c::c_v2::lower` (C11/C23/GNU11 -> SSA IR v3).
//!
//! Covers:
//! - Scalars, arithmetic, signed/unsigned ops, casts, `_Complex`, control flow
//! - Aggregates, pointers, array decay, flexible arrays, packed/straddling bitfields, VLAs
//! - File-scope globals, string literals, designated/range initializers, compound literals, static locals
//! - Real parameter names, K&R defs, function pointers, variadics/`va_list`, linkage/section/cleanup
//! - `_Atomic`, `__atomic_*`, `__sync_*`, GNU `__builtin_*`, `_Generic`, `__builtin_choose_expr`
//! - Statement expressions, computed `goto *p`, basic/extended `asm`, `asm goto` (`CallBr`), file asm
//! - Real host system headers (`<stdint.h>`, `<stdio.h>`, `<stdlib.h>`) + `qsort` callback TU
//! - DWARF5 `debug_subprogram` and `DebugLoc` metadata
//! - Multi-TU linking via `link_ssa_modules`
//! - Deterministic repeated lowering
//!
//! Test IDs: `TEST-V2-C-LOW-*`.

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_c::c_v2::{
    CLowerConfig, CSemaConfig, check_parsed, extract_macro_origins, lower_checked_unit,
    parse_translation_unit_with_pragmas,
};
use utiny_frontend_c::preproc::{
    CStandard, FsHeaderProvider, MemoryHeaderProvider, PreprocConfig, default_sysroot_include_dirs,
    preprocess,
};
use utiny_frontend_kit::TargetSpec;
use utiny_ir::ssa::{
    AtomicRmwOp, BinOp, FpCastOp, GlobalInit, ICmpPred, Inst, Linkage, SsaModule, SsaType, Term,
    Verified, dump_ssa_module, link_ssa_modules,
};

fn target() -> TargetSpec {
    TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("supported target triple")
}

fn lower_src(module_id: &str, file: &str, src: &str, standard: CStandard) -> SsaModule<Verified> {
    let t = target();
    let pp_cfg = PreprocConfig::new(t, standard);
    let pp = preprocess(file, src, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(
        !pp.diagnostics.has_errors(),
        "preproc errors in {file}:\n{:#?}",
        pp.diagnostics.items()
    );
    let parsed =
        parse_translation_unit_with_pragmas(&pp.tokens, &pp.pragma_visibilities, t, standard);
    assert!(
        !parsed.diagnostics.has_errors(),
        "parse errors in {file}:\n{:#?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, standard);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = extract_macro_origins(&pp.tokens);
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "sema errors in {file}:\n{:#?}",
        checked.diagnostics.items()
    );
    let lower_cfg = CLowerConfig {
        module_id: module_id.to_owned(),
        source_file: Some(file.to_owned()),
        target: t,
        standard,
        freestanding: false,
    };
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let lowered = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut diags);
    assert!(
        !diags.has_errors(),
        "lower/verify errors in {file}:\n{:#?}",
        diags.items()
    );
    lowered.expect("expected verified SsaModule")
}

fn find_func<'a>(module: &'a SsaModule<Verified>, name: &str) -> &'a utiny_ir::ssa::SsaFunction {
    module
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("missing function `{name}` in:\n{module}"))
}

fn find_global<'a>(module: &'a SsaModule<Verified>, name: &str) -> &'a utiny_ir::ssa::GlobalData {
    module
        .globals()
        .iter()
        .map(|(_, g)| g)
        .find(|g| g.name == name)
        .unwrap_or_else(|| panic!("missing global `{name}` in:\n{module}"))
}

fn any_inst<F>(func: &utiny_ir::ssa::SsaFunction, mut pred: F) -> bool
where
    F: FnMut(&Inst) -> bool,
{
    func.blocks
        .iter()
        .any(|(_, b)| b.insts.iter().any(|n| pred(&n.inst)))
}

fn any_term<F>(func: &utiny_ir::ssa::SsaFunction, mut pred: F) -> bool
where
    F: FnMut(&Term) -> bool,
{
    func.blocks.iter().any(|(_, b)| pred(&b.term))
}

#[test]
fn test_v2_c_low_01_scalars_arith_casts_complex_and_cfg() {
    let src = r#"
int scalar_ops(int a, int b, unsigned int ua, unsigned int ub, long long ll, __int128 big) {
    int sdiv = a / b;
    int srem = a % b;
    unsigned int udiv = ua / ub;
    unsigned int urem = ua % ub;
    int scmp = a < b;
    int ucmp = ua < ub;
    int sshr = a >> 2;
    unsigned int ushr = ua >> 2;
    long long cast_s = (long long)a + ll;
    __int128 big2 = big + (__int128)cast_s;
    return (int)(sdiv + srem + (int)udiv + (int)urem + scmp + ucmp + sshr + (int)ushr + (int)big2);
}

double float_and_complex(float f, double d, long double ld) {
    _Complex double c1 = d + 1.0i;
    _Complex double c2 = (double)f + (double)ld;
    _Complex double c3 = c1 + c2;
    _Complex double c4 = c1 * c2;
    _Complex double c5 = c3 - c4;
    double r = (double)c5;
    return r + (double)(f > 0.0f);
}

int ctrl_flow(int n, int x) {
    int acc = 0;
    if (x > 0) {
        acc += 1;
    } else {
        acc -= 1;
    }
    int i = 0;
    while (i < n) {
        i++;
        if (i == 2) continue;
        if (i == 5) break;
        acc += i;
    }
    do {
        acc += 1;
    } while (acc < 0);
    for (int k = 0; k < 3; k++) {
        acc += k;
    }
    switch (x) {
        case 0:
            acc += 10;
        case 1 ... 5:
            acc += 20;
            break;
        default:
            acc += 30;
            break;
    }
    if (acc > 100 && n > 0 || x == 7) {
        goto fwd;
    }
    acc = (x > 2 ? acc : -acc);
    acc = (x ?: 42);
    acc = (acc += 1, acc + 2);
back:
    return acc;
fwd:
    acc += 5;
    if (acc < 10) goto back;
    return acc;
}
"#;
    let m = lower_src("m1", "scalars.c", src, CStandard::Gnu11);
    let dump = dump_ssa_module(m.data());
    assert!(dump.contains("module \"m1\""), "dump:\n{dump}");

    let sop = find_func(&m, "scalar_ops");
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::SDiv,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::UDiv,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::SRem,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::URem,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::AShr,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::LShr,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::ICmp {
            pred: ICmpPred::Slt,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(
        i,
        Inst::ICmp {
            pred: ICmpPred::Ult,
            ..
        }
    )));
    assert!(any_inst(sop, |i| matches!(i, Inst::SExt { .. })));

    let fc = find_func(&m, "float_and_complex");
    assert!(any_inst(fc, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::FAdd,
            ..
        }
    )));
    assert!(any_inst(fc, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::FMul,
            ..
        }
    )));
    assert!(any_inst(fc, |i| matches!(
        i,
        Inst::BinOp {
            op: BinOp::FSub,
            ..
        }
    )));
    assert!(any_inst(fc, |i| matches!(
        i,
        Inst::FpCast {
            op: FpCastOp::FpExt,
            ..
        }
    )));
    assert!(any_inst(fc, |i| matches!(i, Inst::FCmp { .. })));

    let cf = find_func(&m, "ctrl_flow");
    assert!(any_term(
        cf,
        |t| matches!(t, Term::Switch { cases, .. } if cases.len() >= 6)
    ));
    assert!(any_term(cf, |t| matches!(t, Term::CondBr { .. })));
}

#[test]
fn test_v2_c_low_02_aggregates_pointers_bitfields_and_vlas() {
    let src = r#"
struct Inner {
    int x;
    int y;
};

struct Outer {
    struct {
        int anon_a;
        union {
            int anon_u_i;
            float anon_u_f;
        };
    };
    struct Inner inner;
    int flex[];
};

union U {
    int i;
    double d;
};

struct __attribute__((packed)) PackedBF {
    unsigned char tag : 3;
    int sval : 5;
    unsigned long long straddle : 40;
};

struct Inner copy_and_ret(struct Inner s) {
    struct Inner local = s;
    local.x += 1;
    return local;
}

int read_anon_and_flex(struct Outer *o, int idx) {
    o->anon_a = 7;
    o->anon_u_i = 9;
    return o->anon_a + o->anon_u_i + o->flex[idx] + o->inner.y;
}

int ptr_and_md_array(int *p, int n) {
    int *q = p + 3;
    int diff = (int)(q - p);
    int grid[2][3];
    grid[1][2] = diff + n;
    return grid[1][2] + *q;
}

int bitfield_rw(struct PackedBF *bf, int v) {
    bf->tag = 5;
    bf->sval = v;
    bf->straddle = 0x123456789BULL;
    return (int)bf->tag + bf->sval + (int)(bf->straddle >> 32);
}

int vla_sum(int n) {
    int arr[n];
    for (int i = 0; i < n; i++) arr[i] = i;
    return arr[n - 1];
}

double union_copy(union U u) {
    union U u2 = u;
    return u2.d;
}
"#;
    let m = lower_src("m2", "agg.c", src, CStandard::Gnu11);

    let cr = find_func(&m, "copy_and_ret");
    assert!(any_inst(cr, |i| matches!(i, Inst::Memcpy { .. })));

    let pa = find_func(&m, "ptr_and_md_array");
    assert!(any_inst(pa, |i| matches!(i, Inst::Gep { .. })));

    let bf = find_func(&m, "bitfield_rw");
    // Signed 5-bit bitfield read must sign-extend (AShr or SExt).
    assert!(
        any_inst(bf, |i| matches!(
            i,
            Inst::BinOp {
                op: BinOp::AShr,
                ..
            } | Inst::SExt { .. }
        )),
        "expected sign-extension for signed bitfield in:\n{m}"
    );
    // Straddling 40-bit bitfield needs >= 64-bit integer operations (or multi-byte loads).
    let has_wide_bf = any_inst(bf, |i| {
        matches!(
            i,
            Inst::Load { ty, .. } if matches!(m.types().get(*ty), Some(SsaType::Int { bits }) if *bits >= 64)
        ) || matches!(
            i,
            Inst::BinOp {
                op: BinOp::Shl | BinOp::LShr | BinOp::Or,
                ..
            }
        )
    });
    assert!(
        has_wide_bf,
        "expected wide/multi-byte bitfield access in:\n{m}"
    );

    let vla = find_func(&m, "vla_sum");
    assert!(any_inst(vla, |i| matches!(i, Inst::Alloca { .. })));
}

#[test]
fn test_v2_c_low_03_globals_strings_designated_init_and_static_locals() {
    let src = r#"
struct Pair {
    int a;
    int b;
};

struct Nested {
    struct Pair p;
    int arr[4];
};

extern int ext_global;
const int c_global = 42;
int mut_global = 7;
int zero_global;
int *ptr_to_global = &mut_global;
const char *ro_str = "hello";
char mut_str[] = "world";
int range_arr[6] = { [0 ... 3] = 7, [5] = 9 };
struct Nested nested_init = { .p = { .b = 9, .a = 3 }, .arr = { [1] = 11 } };

int static_local_fn(void) {
    static int counter = 5;
    counter += 1;
    struct Pair tmp = (struct Pair){ .a = counter, .b = ext_global };
    return tmp.a + tmp.b + range_arr[2] + nested_init.p.b + mut_str[0] + ro_str[0];
}

int other_static_local(void) {
    static int counter = 100;
    return counter++;
}
"#;
    let m = lower_src("m3", "globals.c", src, CStandard::Gnu11);

    let ext_g = find_global(&m, "ext_global");
    assert_eq!(ext_g.linkage, Linkage::ExternDecl);
    assert!(matches!(ext_g.init, GlobalInit::Extern));

    let cg = find_global(&m, "c_global");
    assert!(cg.is_const);
    assert!(matches!(cg.init, GlobalInit::Int { value: 42, .. }));

    let zg = find_global(&m, "zero_global");
    assert!(matches!(zg.init, GlobalInit::ZeroInit));

    let pg = find_global(&m, "ptr_to_global");
    assert!(matches!(pg.init, GlobalInit::SymbolAddr(_)));

    let ms = find_global(&m, "mut_str");
    assert!(!ms.is_const);
    assert!(matches!(&ms.init, GlobalInit::Bytes(b) if b == b"world\0"));

    // String literal global should be const rodata.
    assert!(
        m.globals()
            .iter()
            .any(|(_, g)| g.name.starts_with(".str.") && g.is_const),
        "expected rodata .str.* global in:\n{m}"
    );

    // Two distinct static locals named `counter` must get unique mangled names.
    let counter_globals: Vec<_> = m
        .globals()
        .iter()
        .filter(|(_, g)| g.name.contains("counter"))
        .map(|(_, g)| g.name.clone())
        .collect();
    assert_eq!(counter_globals.len(), 2, "got {counter_globals:?}");
    assert_ne!(counter_globals[0], counter_globals[1]);
}

#[test]
fn test_v2_c_low_04_functions_param_names_linkage_varargs_and_cleanup() {
    let src = r#"
#pragma GCC visibility push(hidden)
extern int ext_decl(int count, ...);
#pragma GCC visibility pop

static int helper_static(int x) { return x * 2; }
__attribute__((weak)) int weak_fn(int a, int) { return a + 1; }
__attribute__((section(".text.hot"))) int hot_fn(int alpha, int beta) { return alpha + beta; }
extern inline __attribute__((gnu_inline)) int gnu_inl(int v) { return v + 3; }
__attribute__((constructor)) void on_init(void) {}
__attribute__((destructor)) void on_fini(void) {}

int kr_fn(a, b)
    int a;
    int b;
{
    return a - b;
}

int call_via_fp(int (*cb)(int, int), int left, int right) {
    return cb(left, right) + helper_static(left) + weak_fn(left, right) + hot_fn(left, right)
        + ext_decl(2, left, right) + kr_fn(left, right) + gnu_inl(left);
}

int sum_va(int count, ...) {
    __builtin_va_list ap, ap2;
    __builtin_va_start(ap, count);
    __builtin_va_copy(ap2, ap);
    int first = __builtin_va_arg(ap, int);
    __builtin_va_end(ap2);
    __builtin_va_end(ap);
    return first + count;
}

static int cleanup_hits = 0;
static void do_cleanup(int *p) { cleanup_hits += *p; }

int cleanup_test(int flag) {
    int total = 0;
    for (int i = 0; i < 3; i++) {
        __attribute__((cleanup(do_cleanup))) int scoped = i;
        if (i == 0) continue;
        if (i == 2) break;
        total += scoped;
    }
    __attribute__((cleanup(do_cleanup))) int outer = flag;
    if (flag > 0) return total + outer;
    return total;
}
"#;
    let m = lower_src("m4", "funcs.c", src, CStandard::Gnu11);

    let hs = find_func(&m, "helper_static");
    assert_eq!(hs.linkage, Linkage::Internal);
    assert_eq!(hs.params[0].name, "x");

    let wf = find_func(&m, "weak_fn");
    assert_eq!(wf.linkage, Linkage::Weak);
    assert_eq!(wf.params[0].name, "a");
    assert_eq!(wf.params[1].name, "arg1");

    let hf = find_func(&m, "hot_fn");
    assert_eq!(hf.section.as_deref(), Some(".text.hot"));
    assert_eq!(hf.params[0].name, "alpha");
    assert_eq!(hf.params[1].name, "beta");

    let ext = find_func(&m, "ext_decl");
    assert!(ext.is_declaration);
    assert!(ext.variadic);

    let cf = find_func(&m, "call_via_fp");
    assert!(any_inst(cf, |i| matches!(i, Inst::CallIndirect { .. })));

    let cleanup_id = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "do_cleanup")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("do_cleanup func id");
    let ct = find_func(&m, "cleanup_test");
    let cleanup_calls: usize = ct
        .blocks
        .iter()
        .map(|(_, b)| {
            b.insts
                .iter()
                .filter(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == cleanup_id))
                .count()
        })
        .sum();
    // Expect cleanups on continue, break, normal loop exit, and both returns.
    assert!(
        cleanup_calls >= 5,
        "expected >=5 cleanup calls (continue/break/exit/returns), got {cleanup_calls} in:\n{m}"
    );
}

#[test]
fn test_v2_c_low_05_atomics_and_gnu_builtins() {
    let src = r#"
int atomic_and_builtins(_Atomic int *ap, int *p, int x, int y, void *dst, const void *src) {
    int old = __atomic_load_n(ap, 5);
    __atomic_store_n(ap, x, 5);
    int ex = __atomic_exchange_n(p, y, 4);
    int expected = ex;
    int ok = __atomic_compare_exchange_n(p, &expected, x, 0, 5, 2);
    int fa = __atomic_fetch_add(p, 1, 5);
    int fs = __atomic_fetch_sub(p, 1, 2);
    int fo = __atomic_fetch_or(p, 2, 3);
    int fn_ = __atomic_fetch_and(p, 7, 0);
    int fx = __atomic_fetch_xor(p, 3, 4);
    __atomic_thread_fence(5);

    int sa = __sync_fetch_and_add(p, 4);
    int sb = __sync_bool_compare_and_swap(p, sa, x);
    int sv = __sync_val_compare_and_swap(p, x, y);
    __sync_synchronize();

    int bm = __builtin_clz((unsigned)x) + __builtin_ctz((unsigned)x)
           + __builtin_ffs(x) + __builtin_popcount((unsigned)x)
           + __builtin_parity((unsigned)x) + (int)__builtin_bswap32((unsigned)x)
           + (int)__builtin_bswap16((unsigned short)x) + (int)__builtin_bswap64((unsigned long long)x);

    int ovr = 0;
    int oa = __builtin_add_overflow(x, y, &ovr);
    int os = __builtin_sub_overflow(x, y, &ovr);
    int om = __builtin_mul_overflow(x, y, &ovr);

    long exp = __builtin_expect(x, 1);
    int cp = __builtin_constant_p(123);
    void *stk = __builtin_alloca(16);
    __builtin_memcpy(dst, src, 8);
    __builtin_memset(dst, 0, 8);
    __builtin_memmove(stk, src, 4);
    int ch = __builtin_choose_expr(1, 10, 20);
    int gn = _Generic((x), int: 1, default: 2);

    if (x == 999) __builtin_trap();
    if (x == 888) __builtin_unreachable();

    return old + ex + ok + fa + fs + fo + fn_ + fx + sa + sb + sv + bm + oa + os + om + (int)exp + cp + ch + gn;
}
"#;
    let m = lower_src("m5", "atomics.c", src, CStandard::Gnu11);
    let f = find_func(&m, "atomic_and_builtins");

    assert!(any_inst(f, |i| matches!(
        i,
        Inst::Load {
            atomic: Some(_),
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::Store {
            atomic: Some(_),
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Xchg,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Add,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Sub,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Or,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::And,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(
        i,
        Inst::AtomicRmw {
            op: AtomicRmwOp::Xor,
            ..
        }
    )));
    assert!(any_inst(f, |i| matches!(i, Inst::CmpXchg { .. })));
    assert!(any_inst(f, |i| matches!(i, Inst::Fence { .. })));
    assert!(any_inst(f, |i| matches!(i, Inst::Memcpy { .. })));
    assert!(any_inst(f, |i| matches!(i, Inst::Memset { .. })));
    assert!(any_term(f, |t| matches!(t, Term::Trap(_))));
}

#[test]
fn test_v2_c_low_06_gnu_extensions_asm_and_callbr() {
    let src = r#"
__asm__(".text");

int gnu_ext(int x) {
    int y = ({ int t = x + 1; t * 2; });
    int out = 0;
    __asm__ volatile ("addl %1, %0" : "=r"(out) : "r"(y) : "cc");
    __asm__ goto ("testl %0, %0; jnz %l1" : : "r"(out) : "cc" : nonzero);
    void *target = &&done;
    goto *target;
nonzero:
    out += 10;
done:
    return out;
}
"#;
    let m = lower_src("m6", "gnu.c", src, CStandard::Gnu11);
    let f = find_func(&m, "gnu_ext");
    assert!(any_inst(f, |i| matches!(i, Inst::InlineAsm(_))));
    assert!(any_term(
        f,
        |t| matches!(t, Term::CallBr { indirect, .. } if !indirect.is_empty())
    ));
}

#[test]
fn test_v2_c_low_07_real_system_headers_and_qsort_callback() {
    let src = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static int cmp_i32(const void *a, const void *b) {
    int32_t x = *(const int32_t *)a;
    int32_t y = *(const int32_t *)b;
    return (x > y) - (x < y);
}

int main(void) {
    int32_t *buf = (int32_t *)malloc(4 * sizeof(int32_t));
    if (!buf) return 1;
    buf[0] = 4;
    buf[1] = 2;
    buf[2] = 3;
    buf[3] = 1;
    int32_t copy[4];
    __builtin_memcpy(copy, buf, sizeof(copy));
    qsort(copy, 4, sizeof(int32_t), cmp_i32);
    printf("%d\n", copy[0]);
    free(buf);
    return 0;
}
"#;
    let t = target();
    let mut pp_cfg = PreprocConfig::new(t, CStandard::Gnu11);
    pp_cfg.system_include_dirs = default_sysroot_include_dirs(&t, None);
    let pp = preprocess("sys_smoke.c", src, &pp_cfg, &FsHeaderProvider);
    assert!(
        !pp.diagnostics.has_errors(),
        "preproc errors on system headers:\n{:#?}",
        pp.diagnostics.items()
    );
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        t,
        CStandard::Gnu11,
    );
    assert!(
        !parsed.diagnostics.has_errors(),
        "parse errors on system headers:\n{:#?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, CStandard::Gnu11);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = extract_macro_origins(&pp.tokens);
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "sema errors on system headers:\n{:#?}",
        checked.diagnostics.items()
    );
    let lower_cfg = CLowerConfig {
        module_id: "sys_smoke".to_owned(),
        source_file: Some("sys_smoke.c".to_owned()),
        target: t,
        standard: CStandard::Gnu11,
        freestanding: false,
    };
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let lowered = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut diags)
        .expect("system header TU must verify cleanly");
    assert!(!diags.has_errors(), "lower diags:\n{:#?}", diags.items());
    let _main = find_func(&lowered, "main");
}

#[test]
fn test_v2_c_low_08_dwarf5_debug_locations() {
    let src = "int foo(int a) {\n    int b = a + 1;\n    return b;\n}\n";
    let m = lower_src("m8", "dbg.c", src, CStandard::Gnu11);
    let foo = find_func(&m, "foo");
    let sub = foo
        .debug_subprogram
        .as_ref()
        .expect("expected debug_subprogram");
    assert_eq!(sub.name, "foo");
    assert_eq!(sub.file, "dbg.c");
    assert_eq!(sub.line, 1);
    let has_loc = foo
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            n.debug_loc
                .as_ref()
                .is_some_and(|l| l.file == "dbg.c" && l.line >= 2)
        });
    assert!(has_loc, "expected DebugLoc with file dbg.c and line >= 2");
}

#[test]
fn test_v2_c_low_09_multi_tu_linking_smoke() {
    let lib_src = r#"
int shared_val = 10;
int add_one(int x) { return x + 1 + shared_val; }
static int priv(void) { return 5; }
int use_priv(void) { return priv(); }
"#;
    let main_src = r#"
extern int shared_val;
extern int add_one(int x);
extern int use_priv(void);
static int priv(void) { return 99; }
int main(void) { return add_one(shared_val) + use_priv() + priv(); }
"#;
    let m_lib = lower_src("lib", "lib.c", lib_src, CStandard::Gnu11);
    let m_main = lower_src("main", "main.c", main_src, CStandard::Gnu11);
    let linked = link_ssa_modules("app", &[m_lib, m_main]).expect("link must verify");
    let _main_fn = find_func(&linked, "main");
    let _add_one = find_func(&linked, "add_one");
}

#[test]
fn test_v2_c_low_10_deterministic_repeated_lowering() {
    let src = r#"
static int helper(int x) { return x + 1; }
int compute(int a, int b) {
    const char *s = "abc";
    return helper(a) + b + s[0];
}
"#;
    let m1 = lower_src("det", "det.c", src, CStandard::Gnu11);
    let m2 = lower_src("det", "det.c", src, CStandard::Gnu11);
    assert_eq!(dump_ssa_module(m1.data()), dump_ssa_module(m2.data()));
}
