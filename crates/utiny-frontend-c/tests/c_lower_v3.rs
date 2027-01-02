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
    AtomicOrdering, AtomicRmwOp, BinOp, FpCastOp, GlobalInit, ICmpPred, Inst, Linkage, SsaModule,
    SsaType, SymbolRef, SymbolVisibility, Term, Verified, dump_ssa_module, link_ssa_modules,
};

fn target() -> TargetSpec {
    TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("supported target triple")
}

fn lower_src(module_id: &str, file: &str, src: &str, standard: CStandard) -> SsaModule<Verified> {
    lower_src_for_target(module_id, file, src, standard, target())
}

fn lower_src_for_target(
    module_id: &str,
    file: &str,
    src: &str,
    standard: CStandard,
    t: TargetSpec,
) -> SsaModule<Verified> {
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
        ubsan: false,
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
        ubsan: false,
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

fn lower_src_target(
    triple: &str,
    module_id: &str,
    file: &str,
    src: &str,
    standard: CStandard,
) -> SsaModule<Verified> {
    let t = TargetSpec::from_triple(triple).expect("supported target triple");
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
        ubsan: false,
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

fn all_insts(func: &utiny_ir::ssa::SsaFunction) -> Vec<&utiny_ir::ssa::InstNode> {
    func.blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .collect()
}

#[test]
fn test_v2_c_low_p0_01_signed_add_overflow_no_inversion() {
    let src = r#"
int ovf_add(int a, int b) {
    int r = 0;
    return __builtin_add_overflow(a, b, &r);
}
"#;
    let m = lower_src("p0_01", "p0_01.c", src, CStandard::Gnu11);
    let f = find_func(&m, "ovf_add");
    let insts = all_insts(f);
    // Must compute b_neg ^ r_lt_a directly and ZExt THAT xor result to I8 — NO trailing xor 1!
    let zext_node = insts
        .iter()
        .copied()
        .find(|n| matches!(n.inst, Inst::ZExt { to, .. } if to == utiny_ir::ssa::SsaTypeTable::I8))
        .expect("expected ZExt to I8");
    let Inst::ZExt { val: ovf_val, .. } = zext_node.inst else {
        unreachable!();
    };
    let ovf_def = insts
        .iter()
        .copied()
        .find(|n| n.result == ovf_val)
        .expect("ovf_i1 definition");
    let Inst::BinOp {
        op: BinOp::Xor,
        lhs,
        rhs,
    } = ovf_def.inst
    else {
        panic!(
            "expected ovf_i1 to be Xor(b_neg, r_lt_a), got {:?}\n{m}",
            ovf_def.inst
        );
    };
    let lhs_def = insts.iter().find(|n| n.result == lhs).expect("lhs def");
    let rhs_def = insts.iter().find(|n| n.result == rhs).expect("rhs def");
    assert!(
        matches!(
            (&lhs_def.inst, &rhs_def.inst),
            (
                Inst::ICmp {
                    pred: ICmpPred::Slt,
                    ..
                },
                Inst::ICmp {
                    pred: ICmpPred::Slt,
                    ..
                }
            )
        ),
        "signed add overflow must be Xor(ICmp::Slt, ICmp::Slt) with NO trailing xor 1, got lhs={:?}, rhs={:?}\n{m}",
        lhs_def.inst,
        rhs_def.inst
    );
}

#[test]
fn test_v2_c_low_p0_02_signed_mul_overflow_guards_neg1_int_min() {
    let src = r#"
int ovf_mul(int a, int b) {
    int r = 0;
    return __builtin_mul_overflow(a, b, &r);
}
"#;
    let m = lower_src("p0_02", "p0_02.c", src, CStandard::Gnu11);
    let f = find_func(&m, "ovf_mul");
    let insts = all_insts(f);
    // Must compare against -1 and INT_MIN (0x8000_0000 for i32) to guard SDiv(INT_MIN, -1).
    let has_neg1 = insts.iter().any(|n| {
        matches!(
            n.inst,
            Inst::ConstInt { value, .. } if value == 0xFFFF_FFFF
        )
    });
    let has_int_min = insts.iter().any(|n| {
        matches!(
            n.inst,
            Inst::ConstInt { value, .. } if value == 0x8000_0000
        )
    });
    assert!(
        has_neg1 && has_int_min,
        "signed mul overflow must guard a == -1 && b == INT_MIN (has_neg1={has_neg1}, has_int_min={has_int_min})\n{m}"
    );
    // If SDiv is emitted, its divisor MUST be selected with a guard covering neg1_min (not just a != 0).
    if let Some(sdiv) = insts.iter().find(|n| {
        matches!(
            n.inst,
            Inst::BinOp {
                op: BinOp::SDiv,
                ..
            }
        )
    }) {
        let Inst::BinOp { rhs, .. } = sdiv.inst else {
            unreachable!();
        };
        let sel = insts.iter().find(|n| n.result == rhs).expect("divisor def");
        let Inst::Select { cond, .. } = sel.inst else {
            panic!(
                "SDiv divisor must come from guarded Select, got {:?}\n{m}",
                sel.inst
            );
        };
        let cond_def = insts.iter().find(|n| n.result == cond).expect("cond def");
        assert!(
            matches!(cond_def.inst, Inst::BinOp { op: BinOp::And, .. }),
            "SDiv Select condition must combine a != 0 AND !(a == -1 && b == INT_MIN), got {:?}\n{m}",
            cond_def.inst
        );
    }
}

#[test]
fn test_v2_c_low_p0_03_bool_normalize_from_i8() {
    let src = r#"
_Bool from_uchar(unsigned char c) {
    _Bool b = c;
    return b;
}
_Bool cast_char(char x) {
    return (_Bool)x;
}
_Bool bool_post_inc(void) {
    _Bool b = 1;
    b++;
    return b;
}
_Bool bool_pre_inc(void) {
    _Bool b = 1;
    return ++b;
}
_Bool bool_post_dec(void) {
    _Bool z = 0;
    z--;
    return z;
}
_Bool bool_pre_dec(void) {
    _Bool z = 0;
    return --z;
}
_Bool bool_dec_from_one(void) {
    _Bool b = 1;
    b--;
    return b;
}
"#;
    let m = lower_src("p0_03", "p0_03.c", src, CStandard::Gnu11);
    for fname in ["from_uchar", "cast_char"] {
        let f = find_func(&m, fname);
        assert!(
            any_inst(f, |i| matches!(
                i,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    ..
                }
            )),
            "expected ICmp(Ne, val, 0) for _Bool normalization in {fname}:\n{m}"
        );
        assert!(
            any_inst(f, |i| matches!(
                i,
                Inst::ZExt { to, .. } if *to == utiny_ir::ssa::SsaTypeTable::I8
            )),
            "expected ZExt to I8 for _Bool normalization in {fname}:\n{m}"
        );
    }
    for fname in ["bool_post_inc", "bool_pre_inc"] {
        let f = find_func(&m, fname);
        assert!(
            !any_inst(f, |i| matches!(
                i,
                Inst::BinOp {
                    op: BinOp::Add | BinOp::Sub,
                    ..
                }
            )),
            "_Bool increment in {fname} must not emit raw Add/Sub without normalization:\n{m}"
        );
    }
    for fname in ["bool_post_dec", "bool_pre_dec", "bool_dec_from_one"] {
        let f = find_func(&m, fname);
        assert!(
            !any_inst(f, |i| matches!(
                i,
                Inst::BinOp {
                    op: BinOp::Add | BinOp::Sub,
                    ..
                }
            )),
            "_Bool decrement in {fname} must not emit raw Add/Sub without normalization:\n{m}"
        );
        assert!(
            any_inst(f, |i| matches!(i, Inst::BinOp { op: BinOp::Xor, .. })),
            "_Bool decrement in {fname} must emit Xor with 1 (0->1, 1->0):\n{m}"
        );
    }
}

#[test]
fn test_v2_c_low_p0_04_call_casts_to_param_type_direct_and_indirect() {
    let src = r#"
int fi(int x) { return x; }
int gb(_Bool b) { return b; }
int hc(_Complex double c) { return (int)c; }

int call_direct(int (*pfi)(int), int (*pgb)(_Bool), int (*phc)(_Complex double)) {
    return fi(-1.5) + gb(5) + hc(3.0) + pfi(-2.5) + pgb(7) + phc(4.0);
}
"#;
    let m = lower_src("p0_04", "p0_04.c", src, CStandard::Gnu11);
    let f = find_func(&m, "call_direct");
    let fptosi_count = all_insts(f)
        .iter()
        .filter(|n| {
            matches!(
                n.inst,
                Inst::FpCast {
                    op: FpCastOp::FpToSI,
                    ..
                }
            )
        })
        .count();
    assert!(
        fptosi_count >= 2,
        "expected >=2 FpToSI casts (direct + indirect), got {fptosi_count}:\n{m}"
    );
    let bool_cmp_count = all_insts(f)
        .iter()
        .filter(|n| {
            matches!(
                n.inst,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    ..
                }
            )
        })
        .count();
    assert!(
        bool_cmp_count >= 2,
        "expected >=2 ICmp(Ne, val, 0) for _Bool args (direct + indirect), got {bool_cmp_count}:\n{m}"
    );
    // Complex double arg must construct a 2-field struct (2 stores of f64 into complex slot).
    let complex_f64_stores = all_insts(f)
        .iter()
        .filter(|n| {
            if let Inst::Store { val, .. } = n.inst {
                f.values.get(val.0).map(|d| d.ty) == Some(utiny_ir::ssa::SsaTypeTable::F64)
            } else {
                false
            }
        })
        .count();
    assert!(
        complex_f64_stores >= 4,
        "expected >=4 f64 stores building 2 _Complex double args (direct + indirect), got {complex_f64_stores}:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_05_complex_to_bool_checks_both_parts() {
    let src = r#"
_Bool complex_truth(_Complex double c) {
    return (_Bool)c;
}
"#;
    let m = lower_src("p0_05", "p0_05.c", src, CStandard::Gnu11);
    let f = find_func(&m, "complex_truth");
    let fcmp_count = all_insts(f)
        .iter()
        .filter(|n| matches!(n.inst, Inst::FCmp { .. }))
        .count();
    assert!(
        fcmp_count >= 2,
        "expected >=2 FCmp checks (re != 0 || im != 0) for (_Bool)_Complex, got {fcmp_count}:\n{m}"
    );
    assert!(
        any_inst(f, |i| matches!(i, Inst::BinOp { op: BinOp::Or, .. })),
        "expected Or combining real and imag checks:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_06_store_bitfield_sign_extends() {
    let src = r#"
struct S { int x : 3; };
int assign_bf(struct S *s) {
    return (s->x = -1);
}
"#;
    let m = lower_src("p0_06", "p0_06.c", src, CStandard::Gnu11);
    let f = find_func(&m, "assign_bf");
    assert!(
        any_inst(f, |i| matches!(
            i,
            Inst::BinOp {
                op: BinOp::AShr,
                ..
            } | Inst::SExt { .. }
        )),
        "expected AShr/SExt sign extension on signed bitfield store result:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_07_cmpxchg_stores_expected_only_on_failure() {
    let src = r#"
int cas(int *p, int *expected, int desired) {
    return __atomic_compare_exchange_n(p, expected, desired, 0, 5, 2);
}
"#;
    let m = lower_src("p0_07", "p0_07.c", src, CStandard::Gnu11);
    let f = find_func(&m, "cas");
    assert!(
        any_term(f, |t| matches!(t, Term::CondBr { .. })),
        "expected CondBr guarding *expected store on cmpxchg failure:\n{m}"
    );
    let cmpxchg_bb = f
        .blocks
        .iter()
        .find(|(_, b)| {
            b.insts
                .iter()
                .any(|n| matches!(n.inst, Inst::CmpXchg { .. }))
        })
        .map(|(id, _)| id)
        .expect("block containing CmpXchg");
    let exp_param = f.params[1].value;
    let stores_to_exp_in_same_bb = f.blocks.get(cmpxchg_bb).unwrap().insts.iter().any(|n| {
        if let Inst::Store { ptr, .. } = n.inst {
            // Check not storing to exp_param directly or its alloca copy in same block as CmpXchg.
            ptr == exp_param
                || f.blocks
                    .get(cmpxchg_bb)
                    .unwrap()
                    .insts
                    .iter()
                    .any(|ld| ld.result == ptr && matches!(ld.inst, Inst::Load { .. }))
        } else {
            false
        }
    });
    assert!(
        !stores_to_exp_in_same_bb,
        "*expected must NOT be stored unconditionally in the CmpXchg block:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_08_09_inline_asm_empty_rewrite_mem_and_goto_outputs() {
    let src = r#"
int empty_tied(int y) {
    int x = 0;
    __asm__("" : "=r"(x) : "0"(y));
    return x;
}

int rw_and_named(int x, int y) {
    int out = 0;
    __asm__ volatile ("addl %[rhs], %0" : "+r"(x), "=r"(out) : [rhs] "r"(y) : "cc");
    __asm__ volatile ("movl %%eax, %0" : "=m"(out) : "m"(y));
    return x + out;
}

int goto_with_out(int x) {
    int out = 0;
    __asm__ goto ("addl %1, %0; jz %l2" : "=r"(out) : "r"(x) : "cc" : zero);
    return out;
zero:
    return -1;
}
"#;
    let m = lower_src("p0_08_09", "p0_08_09.c", src, CStandard::Gnu11);

    let et = find_func(&m, "empty_tied");
    assert!(
        any_inst(et, |i| matches!(i, Inst::InlineAsm(_))),
        "empty asm with outputs/tied input must emit Inst::InlineAsm and not drop output:\n{m}"
    );

    let rn = find_func(&m, "rw_and_named");
    let asms: Vec<_> = all_insts(rn)
        .into_iter()
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(asms.len() >= 2, "expected 2 InlineAsm insts:\n{m}");
    assert!(
        asms[0].template.contains("$1") || asms[0].template.contains("$2"),
        "expected %[rhs] translated to LLVM $N, got {:?}\n{m}",
        asms[0].template
    );
    assert!(
        !asms[0].template.contains("%[rhs]") && !asms[0].template.contains("%0"),
        "GCC syntax leaked into LLVM template: {:?}",
        asms[0].template
    );
    assert!(
        asms[0].constraints.contains("=r") && asms[0].constraints.contains(",0"),
        "expected +r rewritten to =r + tied input 0, got {:?}",
        asms[0].constraints
    );
    assert!(
        asms[1].template.contains("%eax") && !asms[1].template.contains("%%eax"),
        "expected %%eax -> %eax, got {:?}",
        asms[1].template
    );
    assert!(
        asms[1].constraints.contains("=*m") && asms[1].constraints.contains("*m"),
        "expected memory constraints rewritten to =*m / *m, got {:?}",
        asms[1].constraints
    );

    let go = find_func(&m, "goto_with_out");
    let normal_bb = go
        .blocks
        .iter()
        .find_map(|(_, b)| match &b.term {
            Term::CallBr { normal, asm, .. } => {
                assert!(
                    asm.template.contains("${2:l}") && asm.template.contains("$0"),
                    "expected asm goto template translated to LLVM syntax, got {:?}",
                    asm.template
                );
                Some(*normal)
            }
            _ => None,
        })
        .expect("CallBr terminator");
    assert!(
        go.blocks
            .get(normal_bb.0)
            .unwrap()
            .insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Store { .. })),
        "asm goto must store outputs on the normal path:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_10_nested_designated_init_merges_global_and_local() {
    let src = r#"
struct Inner { int x, y; };
struct S { struct Inner a; };
struct S g_s = { .a.x = 1, .a.y = 2 };
int g_m[2][2] = { [0][0] = 1, [0][1] = 2 };

int local_merge(void) {
    struct S s = { .a.x = 1, .a.y = 2 };
    int m[2][2] = { [0][0] = 1, [0][1] = 2 };
    return s.a.x + s.a.y + m[0][0] + m[0][1];
}
"#;
    let m = lower_src("p0_10", "p0_10.c", src, CStandard::Gnu11);
    let gs = find_global(&m, "g_s");
    match &gs.init {
        GlobalInit::Aggregate(fields) => match &fields[0] {
            GlobalInit::Aggregate(inner) => {
                assert!(
                    matches!(inner[0], GlobalInit::Int { value: 1, .. }),
                    "lost .a.x: {gs:?}"
                );
                assert!(
                    matches!(inner[1], GlobalInit::Int { value: 2, .. }),
                    "lost .a.y: {gs:?}"
                );
            }
            other => panic!("expected inner Aggregate, got {other:?}"),
        },
        other => panic!("expected Aggregate for g_s, got {other:?}"),
    }
    let gm = find_global(&m, "g_m");
    match &gm.init {
        GlobalInit::Aggregate(rows) => match &rows[0] {
            GlobalInit::Aggregate(cols) => {
                assert!(
                    matches!(cols[0], GlobalInit::Int { value: 1, .. }),
                    "lost [0][0]: {gm:?}"
                );
                assert!(
                    matches!(cols[1], GlobalInit::Int { value: 2, .. }),
                    "lost [0][1]: {gm:?}"
                );
            }
            other => panic!("expected row Aggregate, got {other:?}"),
        },
        other => panic!("expected Aggregate for g_m, got {other:?}"),
    }
    let lf = find_func(&m, "local_merge");
    // Must only memset each local object ONCE (2 total), NOT re-memset on every nested designator!
    let memset_count = all_insts(lf)
        .iter()
        .filter(|n| matches!(n.inst, Inst::Memset { .. }))
        .count();
    assert_eq!(
        memset_count, 2,
        "local nested designated init must zero-fill each object once without wiping siblings (got {memset_count}):\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_11_packed_global_preserves_pointer_relocation() {
    let src = r#"
int g = 42;
struct __attribute__((packed)) P { int a; int *p; };
struct P p = { 1, &g };
union U { long x; int *p; };
union U u = { .p = &g };
struct B { int x : 3; int *p; };
struct B b = { 1, &g };
"#;
    let m = lower_src("p0_11", "p0_11.c", src, CStandard::Gnu11);
    fn contains_sym_addr(init: &GlobalInit) -> bool {
        match init {
            GlobalInit::SymbolAddr(_) => true,
            GlobalInit::Aggregate(items) => items.iter().any(contains_sym_addr),
            _ => false,
        }
    }
    for name in ["p", "u", "b"] {
        let g = find_global(&m, name);
        assert!(
            contains_sym_addr(&g.init),
            "global `{name}` must preserve SymbolAddr relocation, got {:?}\n{m}",
            g.init
        );
    }
}

#[test]
fn test_v2_c_low_p0_12_braced_string_and_brace_elision() {
    let src = r#"
struct S { int a[2]; int b; };
int g_a[2][2] = { 1, 2, 3, 4 };
struct S g_s = { 1, 2, 3 };
char g_c[6] = {"hi"};

int local_inits(void) {
    char s[6] = {"hi"};
    int a[2][2] = { 1, 2, 3, 4 };
    struct S st = { 1, 2, 3 };
    return s[0] + a[1][1] + st.a[1] + st.b;
}
"#;
    let m = lower_src("p0_12", "p0_12.c", src, CStandard::Gnu11);
    let gc = find_global(&m, "g_c");
    assert!(
        matches!(&gc.init, GlobalInit::Bytes(b) if b == b"hi\0\0\0\0"),
        "expected braced string literal bytes for g_c, got {:?}",
        gc.init
    );
    let ga = find_global(&m, "g_a");
    match &ga.init {
        GlobalInit::Aggregate(rows) => {
            assert!(
                matches!(&rows[0], GlobalInit::Aggregate(c) if matches!(c[0], GlobalInit::Int { value: 1, .. }) && matches!(c[1], GlobalInit::Int { value: 2, .. }))
            );
            assert!(
                matches!(&rows[1], GlobalInit::Aggregate(c) if matches!(c[0], GlobalInit::Int { value: 3, .. }) && matches!(c[1], GlobalInit::Int { value: 4, .. }))
            );
        }
        other => panic!("expected Aggregate for g_a, got {other:?}"),
    }
    let gs = find_global(&m, "g_s");
    match &gs.init {
        GlobalInit::Aggregate(fields) => {
            assert!(
                matches!(&fields[0], GlobalInit::Aggregate(c) if matches!(c[0], GlobalInit::Int { value: 1, .. }) && matches!(c[1], GlobalInit::Int { value: 2, .. }))
            );
            assert!(matches!(fields[1], GlobalInit::Int { value: 3, .. }));
        }
        other => panic!("expected Aggregate for g_s, got {other:?}"),
    }
    let lf = find_func(&m, "local_inits");
    assert!(
        any_inst(lf, |i| matches!(i, Inst::Memcpy { .. })),
        "local char s[6] = {{\"hi\"}}; must memcpy string bytes:\n{m}"
    );
    let store_i32_count = all_insts(lf)
        .iter()
        .filter(|n| {
            matches!(n.inst, Inst::Store { val, .. } if lf.values.get(val.0).map(|d| d.ty) == Some(utiny_ir::ssa::SsaTypeTable::I32))
        })
        .count();
    assert!(
        store_i32_count >= 7,
        "expected 7 i32 stores for brace-elided a[2][2] (4) + st (3), got {store_i32_count}:\n{m}"
    );
}

#[test]
fn test_v2_c_low_p0_13_14_alloca_vla_and_va_ops() {
    let src = r#"
void *dyn_alloca(int n) {
    return __builtin_alloca(n);
}

int vla_fn(int n) {
    int a[n];
    a[0] = n;
    return a[0];
}

int va_fn(int n, ...) {
    __builtin_va_list ap, ap2;
    __builtin_va_start(ap, n);
    __builtin_va_copy(ap2, ap);
    int v = __builtin_va_arg(ap, int);
    __builtin_va_end(ap2);
    __builtin_va_end(ap);
    return v;
}
"#;
    let m = lower_src("p0_13_14", "p0_13_14.c", src, CStandard::Gnu11);

    let da = find_func(&m, "dyn_alloca");
    assert!(
        any_inst(da, |i| matches!(
            i,
            Inst::Alloca {
                ty,
                align: 16,
                count: Some(_),
            } if *ty == utiny_ir::ssa::SsaTypeTable::I8
        )),
        "expected dynamic Alloca {{ ty: I8, align: 16, count: Some(_) }} for __builtin_alloca:\n{m}"
    );

    let vf = find_func(&m, "vla_fn");
    assert!(
        any_inst(vf, |i| matches!(
            i,
            Inst::Alloca {
                ty,
                count: Some(_),
                ..
            } if *ty == utiny_ir::ssa::SsaTypeTable::I32
        )),
        "expected dynamic Alloca {{ ty: I32, count: Some(_) }} for VLA:\n{m}"
    );

    let va = find_func(&m, "va_fn");
    assert!(any_inst(va, |i| matches!(
        i,
        Inst::VaCtl {
            op: utiny_ir::ssa::VaOp::Start,
            ..
        }
    )));
    assert!(any_inst(va, |i| matches!(
        i,
        Inst::VaCtl {
            op: utiny_ir::ssa::VaOp::Copy,
            ..
        }
    )));
    assert!(any_inst(va, |i| matches!(
        i,
        Inst::VaCtl {
            op: utiny_ir::ssa::VaOp::End,
            ..
        }
    )));
    assert!(any_inst(
        va,
        |i| matches!(i, Inst::VaArg { ty, .. } if *ty == utiny_ir::ssa::SsaTypeTable::I32)
    ));
}

#[test]
fn test_v2_c_low_p1_builtins_atomics_and_misc() {
    let src = r#"
typedef int wchar_t;
__asm__(".globl test_mod_asm");

_Bool g_bool = 5;
int g_unsized[] = { [5] = 10 };
wchar_t g_ws[] = L"hi";
inline __attribute__((gnu_inline)) int non_ext_gnu_inl(int x) { return x; }

int g_val = 1;
int *g_ptr = &(struct { int v; }){ 7 }.v;
void *g_cl = &(struct { int a; int b; }){ 1, 2 };
void *g_cl_b = &(struct { int a; int b; }){ 1, 2 }.b;
struct { int a; int b; } g_s = { 1, 2 };
int *g_sb = &g_s.b;
int *g_sa = &g_s.a;
int g_arr[4] = { 10, 20, 30, 40 };
int *g_a2 = &g_arr[2];
int *g_a_plus2 = g_arr + 2;
struct { struct { int x; int b[3]; } a; } g_nested = { { 0, { 1, 2, 3 } } };
int *g_nab1 = &g_nested.a.b[1];
struct { int pad; int *p; } g_reloc_rec = { 1, &g_s.b };

int more_builtins(int a, int b, int *p, int *ret, int *valp, int *exp, int *des,
                  const char *s1, const char *s2, void *dst, const void *src,
                  void **pp, volatile struct { int x : 4; } *vbf) {
    int op = __builtin_add_overflow_p(a, b, (signed char)0);
    int op2 = __builtin_sub_overflow_p(a, b, (int)0);
    int op3 = __builtin_mul_overflow_p(a, b, (int)0);
    int ovr_wide_r = 0;
    int ovr_wide = __builtin_add_overflow(300, 1, (unsigned char *)&ovr_wide_r);
    int c1 = __builtin_constant_p(123);
    int fn1 = __atomic_fetch_nand(p, b, 5);
    int fn2 = __atomic_nand_fetch(p, b, 5);
    int sn1 = __sync_fetch_and_nand(p, b);
    int sn2 = __sync_nand_and_fetch(p, b);
    __atomic_load(p, ret, 2);
    __atomic_store(p, valp, 3);
    int ace = __atomic_compare_exchange(p, exp, des, 0, 5, 2);
    __sync_lock_release(p);
    void *oldp = __atomic_fetch_add(pp, 8, 5);
    void *exp_p = __atomic_exchange_n(pp, dst, 5);
    __builtin_memmove(dst, src, 4);
    int pop = __builtin_popcountll(-1);
    unsigned long sl = __builtin_strlen(s1);
    int sc = __builtin_strcmp(s1, s2);
    int snc = __builtin_strncmp(s1, s2, 3);
    int mc = __builtin_memcmp(dst, src, 4);
    unsigned long os = __builtin_object_size(dst, 0);
    vbf->x = 3;
    int vbfr = vbf->x;
    unsigned int fu = (unsigned int)1.5;
    _Complex double c = 1.5 + 0.0i;
    unsigned int cu = (unsigned int)c;
    int empty_sc = {};
    wchar_t ws[] = L"hi";
    return op + op2 + op3 + ovr_wide + c1 + fn1 + fn2 + sn1 + sn2 + ace
        + (oldp != 0) + (exp_p != 0) + pop + (int)sl + sc + snc + mc + (int)os + vbfr
        + (int)fu + (int)cu + empty_sc + (int)ws[0];
}

int ptr_diff_test(int *a, int *b) {
    return (int)(a - b);
}

int switch_promote(signed char c) {
    switch (c) {
        case -1: return 10;
        case 5 ... 2: return 20;
        default: return 30;
    }
}
"#;
    let m = lower_src("p1", "p1.c", src, CStandard::Gnu11);

    // P1 #11: module_asm
    assert!(
        m.data()
            .module_asm
            .iter()
            .any(|s| s.contains("test_mod_asm")),
        "expected module_asm entry, got {:?}",
        m.data().module_asm
    );

    // P1 #9: global _Bool normalized to 1
    let gb = find_global(&m, "g_bool");
    assert!(
        matches!(gb.init, GlobalInit::Int { value: 1, .. }),
        "expected g_bool = 1, got {:?}",
        gb.init
    );

    // P1 #18: unsized global array with designator has length 6
    let gu = find_global(&m, "g_unsized");
    match m.types().get(gu.ty) {
        Some(SsaType::Array { len, .. }) => assert_eq!(*len, 6, "expected len 6 for g_unsized"),
        other => panic!("expected Array for g_unsized, got {other:?}"),
    }

    // P1 #13: wide string global uses code-unit elements (len == 3 for L"hi")
    let gws = find_global(&m, "g_ws");
    match m.types().get(gws.ty) {
        Some(SsaType::Array { elem, len }) => {
            assert_eq!(*len, 3, "expected 3 wide chars for L\"hi\"");
            assert_eq!(m.types().int_bits(*elem), Some(32));
        }
        other => panic!("expected wide Array for g_ws, got {other:?}"),
    }

    // P1 #15: non-extern inline gnu_inline keeps External linkage
    let negi = find_func(&m, "non_ext_gnu_inl");
    assert_eq!(negi.linkage, Linkage::External);

    // P1 #10: global compound literal address + real non-zero SymbolOffset for &s.b, &arr[2], nested
    let gcl = find_global(&m, "g_cl");
    assert!(
        matches!(gcl.init, GlobalInit::SymbolAddr(_)),
        "g_cl: {:?}",
        gcl.init
    );
    let gcl_b = find_global(&m, "g_cl_b");
    assert!(
        matches!(gcl_b.init, GlobalInit::SymbolOffset { offset: 4, .. }),
        "expected g_cl_b offset 4, got {:?}",
        gcl_b.init
    );
    let gs_id = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_s")
        .map(|(id, _)| utiny_ir::ssa::GlobalId(id))
        .expect("g_s id");
    let garr_id = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_arr")
        .map(|(id, _)| utiny_ir::ssa::GlobalId(id))
        .expect("g_arr id");
    let gnested_id = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_nested")
        .map(|(id, _)| utiny_ir::ssa::GlobalId(id))
        .expect("g_nested id");
    let gsa = find_global(&m, "g_sa");
    assert_eq!(
        gsa.init,
        GlobalInit::SymbolAddr(utiny_ir::ssa::SymbolRef::Global(gs_id)),
        "g_sa (&g_s.a) should stay SymbolAddr"
    );
    let gsb = find_global(&m, "g_sb");
    assert_eq!(
        gsb.init,
        GlobalInit::SymbolOffset {
            sym: utiny_ir::ssa::SymbolRef::Global(gs_id),
            offset: 4,
        },
        "g_sb (&g_s.b) must have offset 4"
    );
    let ga2 = find_global(&m, "g_a2");
    assert_eq!(
        ga2.init,
        GlobalInit::SymbolOffset {
            sym: utiny_ir::ssa::SymbolRef::Global(garr_id),
            offset: 8,
        },
        "g_a2 (&g_arr[2]) must have offset 8"
    );
    let gap2 = find_global(&m, "g_a_plus2");
    assert_eq!(
        gap2.init,
        GlobalInit::SymbolOffset {
            sym: utiny_ir::ssa::SymbolRef::Global(garr_id),
            offset: 8,
        },
        "g_a_plus2 (g_arr + 2) must have offset 8"
    );
    let gnab1 = find_global(&m, "g_nab1");
    assert_eq!(
        gnab1.init,
        GlobalInit::SymbolOffset {
            sym: utiny_ir::ssa::SymbolRef::Global(gnested_id),
            offset: 8,
        },
        "g_nab1 (&g_nested.a.b[1]) must have offset 8"
    );
    let greloc = find_global(&m, "g_reloc_rec");
    let has_sb_reloc = match &greloc.init {
        GlobalInit::Aggregate(items) => items.iter().any(|it| {
            *it == GlobalInit::SymbolOffset {
                sym: utiny_ir::ssa::SymbolRef::Global(gs_id),
                offset: 4,
            }
        }),
        _ => false,
    };
    assert!(
        has_sb_reloc,
        "g_reloc_rec must preserve SymbolOffset(g_s, 4), got {:?}",
        greloc.init
    );

    let mb = find_func(&m, "more_builtins");
    // P1 #7: __builtin_memmove uses allow_overlap: true
    assert!(
        any_inst(mb, |i| matches!(
            i,
            Inst::Memcpy {
                allow_overlap: true,
                ..
            }
        )),
        "expected memmove with allow_overlap: true:\n{m}"
    );
    // P1 #3: __builtin_constant_p(123) -> 1 (not 0)
    // Check there's a call to strlen, strcmp, strncmp, memcmp (P1 #1)
    let called_names: Vec<&str> = all_insts(mb)
        .iter()
        .filter_map(|n| match n.inst {
            Inst::Call { callee, .. } => Some(m.functions().get(callee.0).unwrap().name.as_str()),
            _ => None,
        })
        .collect();
    for libfn in ["strlen", "strcmp", "strncmp", "memcmp"] {
        assert!(
            called_names.contains(&libfn),
            "expected call to {libfn}, got {called_names:?}"
        );
    }
    // P1 #8: __builtin_popcountll(-1) must sign-extend -1 (SExt) instead of ZExt
    assert!(any_inst(mb, |i| matches!(i, Inst::SExt { .. })));
    // P1 #12: volatile bitfield must emit volatile load & store
    assert!(any_inst(mb, |i| matches!(
        i,
        Inst::Load { volatile: true, .. }
    )));
    assert!(any_inst(mb, |i| matches!(
        i,
        Inst::Store { volatile: true, .. }
    )));
    // P1 #19: FpToUI used for unsigned destination (both float->uint and complex->uint)
    let fptoui_count = all_insts(mb)
        .iter()
        .filter(|n| {
            matches!(
                n.inst,
                Inst::FpCast {
                    op: FpCastOp::FpToUI,
                    ..
                }
            )
        })
        .count();
    assert!(
        fptoui_count >= 2,
        "expected >=2 FpToUI casts (including complex->unsigned), got {fptoui_count}:\n{m}"
    );
    // P1 #20: __atomic_fetch_add on pointer uses PtrToInt + AtomicRmw + IntToPtr
    assert!(any_inst(mb, |i| matches!(i, Inst::PtrToInt { .. })));
    assert!(any_inst(mb, |i| matches!(i, Inst::IntToPtr { .. })));

    // P1 #16: wasm32 ptr diff uses I32
    let wm = lower_src_target(
        "wasm32-unknown-unknown",
        "p1_wasm",
        "p1_wasm.c",
        "int pd(int *a, int *b) { return (int)(a - b); }",
        CStandard::Gnu11,
    );
    let pd = find_func(&wm, "pd");
    assert!(
        any_inst(
            pd,
            |i| matches!(i, Inst::PtrToInt { to, .. } if *to == utiny_ir::ssa::SsaTypeTable::I32)
        ),
        "wasm32 ptr diff must use I32:\n{wm}"
    );
}

#[test]
fn test_v2_c_low_p1_03_constant_p_evaluates_to_one() {
    let src = "int f(void) { return __builtin_constant_p(123); }\n";
    let m = lower_src("cp", "cp.c", src, CStandard::Gnu11);
    let f = find_func(&m, "f");
    let ret_val = f
        .blocks
        .iter()
        .find_map(|(_, b)| match b.term {
            Term::Ret(Some(v)) => Some(v),
            _ => None,
        })
        .expect("ret value");
    let def = all_insts(f)
        .into_iter()
        .find(|n| n.result == ret_val)
        .expect("ret def");
    assert!(
        matches!(def.inst, Inst::ConstInt { value: 1, .. }),
        "__builtin_constant_p(123) must return 1, got {:?}\n{m}",
        def.inst
    );
}

#[test]
fn test_v2_c_low_p1_04_for_continue_goto_and_switch_cleanups() {
    let src = r#"
static void clean(int *p) { (void)p; }

int cleanup_for_continue(int n) {
    for (__attribute__((cleanup(clean))) int i = 0; i < n; i++) {
        __attribute__((cleanup(clean))) int body_v = i;
        if (i == 1) continue;
        if (i == 2) goto out;
    }
out:
    return n;
}

int cleanup_switch(int x) {
    switch (x) {
        __attribute__((cleanup(clean))) int sv;
        case 1:
            sv = 1;
            return sv;
        default:
            break;
    }
    return x;
}
"#;
    let m = lower_src("p1_04", "p1_04.c", src, CStandard::Gnu11);
    let clean_id = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "clean")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("clean func");
    let fc = find_func(&m, "cleanup_for_continue");
    let calls: usize = all_insts(fc)
        .iter()
        .filter(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == clean_id))
        .count();
    // continue cleans body_v (1), goto out cleans body_v + i (2), normal body end cleans body_v (1), loop end cleans i (1) -> >= 5
    assert!(
        calls >= 5,
        "expected >=5 cleanup calls in cleanup_for_continue (got {calls}):\n{m}"
    );
    // The continue block must clean ONLY body_v (1 call), NOT i!
    let cont_calls = fc
        .blocks
        .iter()
        .filter(|(_, b)| matches!(b.term, Term::Br(dst) if fc.blocks.get(dst.0).unwrap().name.contains("for.step")))
        .map(|(_, b)| {
            b.insts
                .iter()
                .filter(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == clean_id))
                .count()
        })
        .max()
        .unwrap_or(0);
    assert_eq!(
        cont_calls, 1,
        "continue must run only body_v cleanup, NOT for-init var i cleanup (got {cont_calls}):\n{m}"
    );
}

#[test]
fn test_v2_m3d_lower_array_arrow_nested_break_and_fp_builtins() {
    let src = r#"
struct Buf { int a; int b; };
int array_arrow(void) {
    struct Buf buf[1];
    buf->a = 10;
    buf->b = 32;
    return buf->a + buf->b;
}
int nested_break(int x, int n) {
    int i = 0;
    switch (x) {
    case 1:
        for (;;) {
            if (i >= n) break;
            i++;
        }
        return i + 100;
    default:
        return -1;
    }
}
int fp_classify(double d) {
    return __builtin_isnan(d)
        + __builtin_isinf(d)
        + __builtin_isinf_sign(d)
        + __builtin_isfinite(d)
        + __builtin_signbit(d);
}
"#;
    let m = lower_src("m3d", "m3d.c", src, CStandard::Gnu11);
    let aa = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "array_arrow")
        .map(|(_, f)| f)
        .expect("array_arrow");
    let store_count = aa
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter(|n| matches!(n.inst, Inst::Store { .. }))
        .count();
    assert!(
        store_count >= 2,
        "array-of-1 `buf->a = 10; buf->b = 32;` must emit both stores, got {store_count}:\n{m}"
    );

    let nb = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "nested_break")
        .map(|(_, f)| f)
        .expect("nested_break");
    let has_br_to_for_end = nb
        .blocks
        .iter()
        .any(|(_, b)| matches!(b.term, Term::Br(dst) if nb.blocks.get(dst.0).unwrap().name.contains("for.end")));
    assert!(
        has_br_to_for_end,
        "break inside loop nested in switch must branch to for.end, not switch.end:\n{m}"
    );

    let fp = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "fp_classify")
        .map(|(_, f)| f)
        .expect("fp_classify");
    let indirect_calls = fp
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter(|n| matches!(n.inst, Inst::CallIndirect { .. }))
        .count();
    assert_eq!(
        indirect_calls, 0,
        "fp classification builtins must lower to inline SSA ops, not null indirect calls:\n{m}"
    );
}

#[test]
fn test_v2_3a2_02_c11_atomic_builtins() {
    // TEST-V2-3A2-02: RC2 — Complete Clang __c11_atomic_* builtin family,
    // 5-arg compare_exchange indexing, pointer scaling on fetch_add/sub, and is_lock_free.
    let src = r#"
void test_init(_Atomic(int) *a, int v) {
    __c11_atomic_init(a, v);
}
int test_load(_Atomic(int) *a) {
    return __c11_atomic_load(a, 2);
}
void test_store(_Atomic(int) *a, int v) {
    __c11_atomic_store(a, v, 3);
}
int test_xchg(_Atomic(int) *a, int v) {
    return __c11_atomic_exchange(a, v, 4);
}
_Bool test_cas_strong(_Atomic(int) *a, int *exp, int des) {
    return __c11_atomic_compare_exchange_strong(a, exp, des, 4, 0);
}
_Bool test_cas_weak(_Atomic(int) *a, int *exp, int des) {
    return __c11_atomic_compare_exchange_weak(a, exp, des, 5, 2);
}
int test_rmw(_Atomic(int) *a, int x) {
    int r = __c11_atomic_fetch_add(a, x, 5);
    r += __c11_atomic_fetch_sub(a, x, 3);
    r += __c11_atomic_fetch_and(a, x, 2);
    r += __c11_atomic_fetch_or(a, x, 0);
    r += __c11_atomic_fetch_xor(a, x, 4);
    return r;
}
int *test_ptr_rmw(_Atomic(int *) *p, long n) {
    int *q = __c11_atomic_fetch_add(p, n, 5);
    return __c11_atomic_fetch_sub(p, 1, 5) ? q : (void *)0;
}
void test_fences(void) {
    __c11_atomic_thread_fence(5);
    __c11_atomic_signal_fence(4);
}
_Bool test_lock_free_const_ok(void) {
    return __c11_atomic_is_lock_free(4);
}
_Bool test_lock_free_const_bad(void) {
    return __c11_atomic_is_lock_free(3);
}
_Bool test_lock_free_runtime(unsigned long n) {
    return __c11_atomic_is_lock_free(n);
}
_Bool test_lock_free_u128(unsigned __int128 n) {
    return __c11_atomic_is_lock_free(n);
}
"#;
    let m = lower_src("c11_atomics", "c11_atomics.c", src, CStandard::Gnu11);
    let get_fn = |name: &str| {
        m.functions()
            .iter()
            .find(|(_, f)| f.name == name)
            .map(|(_, f)| f)
            .unwrap_or_else(|| panic!("missing fn {name}"))
    };

    // init -> non-atomic Store
    let has_non_atomic_store = get_fn("test_init")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| matches!(n.inst, Inst::Store { atomic: None, .. }));
    assert!(
        has_non_atomic_store,
        "atomic_init must emit non-atomic store:\n{m}"
    );

    // load -> Acquire
    let has_acq_load = get_fn("test_load")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::Load {
                    atomic: Some(AtomicOrdering::Acquire),
                    ..
                }
            )
        });
    assert!(has_acq_load, "atomic_load(2) must emit Acquire load:\n{m}");

    // store -> Release
    let has_rel_store = get_fn("test_store")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::Store {
                    atomic: Some(AtomicOrdering::Release),
                    ..
                }
            )
        });
    assert!(
        has_rel_store,
        "atomic_store(3) must emit Release store:\n{m}"
    );

    // exchange -> AtomicRmw::Xchg
    let has_xchg = get_fn("test_xchg")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::AtomicRmw {
                    op: AtomicRmwOp::Xchg,
                    ordering: AtomicOrdering::AcqRel,
                    ..
                }
            )
        });
    assert!(has_xchg, "atomic_exchange(4) must emit Xchg AcqRel:\n{m}");

    // cas_strong -> 5-arg indexing: args[3]=AcqRel(4), args[4]=Relaxed(0) + *exp store strictly in fail_bb
    let cas_fn = get_fn("test_cas_strong");
    let has_cas_strong = cas_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::CmpXchg {
                    success: AtomicOrdering::AcqRel,
                    failure: AtomicOrdering::Relaxed,
                    ..
                }
            )
        });
    assert!(
        has_cas_strong,
        "cas_strong must use arg 3 (AcqRel) and arg 4 (Relaxed):\n{m}"
    );
    let fail_store_ok = cas_fn.blocks.iter().any(|(_, b)| {
        b.name.contains("cmpxchg.fail")
            && b.insts
                .iter()
                .any(|n| matches!(n.inst, Inst::Store { atomic: None, .. }))
    });
    let non_fail_store = cas_fn.blocks.iter().any(|(_, b)| {
        b.name != "entry"
            && !b.name.contains("cmpxchg.fail")
            && b.insts.iter().any(|n| matches!(n.inst, Inst::Store { .. }))
    });
    assert!(
        fail_store_ok && !non_fail_store,
        "cas_strong must store *expected strictly in fail_bb:\n{m}"
    );

    // cas_weak -> 5-arg indexing: args[3]=SeqCst(5), args[4]=Acquire(2)
    let has_cas_weak = get_fn("test_cas_weak")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::CmpXchg {
                    success: AtomicOrdering::SeqCst,
                    failure: AtomicOrdering::Acquire,
                    ..
                }
            )
        });
    assert!(
        has_cas_weak,
        "cas_weak must use arg 3 (SeqCst) and arg 4 (Acquire):\n{m}"
    );

    // rmw ops + exact orderings
    let rmw_ops: Vec<(AtomicRmwOp, AtomicOrdering)> = get_fn("test_rmw")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match n.inst {
            Inst::AtomicRmw { op, ordering, .. } => Some((op, ordering)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rmw_ops,
        vec![
            (AtomicRmwOp::Add, AtomicOrdering::SeqCst),
            (AtomicRmwOp::Sub, AtomicOrdering::Release),
            (AtomicRmwOp::And, AtomicOrdering::Acquire),
            (AtomicRmwOp::Or, AtomicOrdering::Relaxed),
            (AtomicRmwOp::Xor, AtomicOrdering::AcqRel),
        ],
        "unexpected RMW ops/orderings:\n{m}"
    );

    // ptr scaling on _Atomic(int *) fetch_add/fetch_sub by exact factor 4
    let ptr_fn = get_fn("test_ptr_rmw");
    let has_ptr_mul_4 = ptr_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            if let Inst::BinOp {
                op: BinOp::Mul,
                rhs,
                ..
            } = n.inst
            {
                ptr_fn
                    .blocks
                    .iter()
                    .flat_map(|(_, bb)| bb.insts.iter())
                    .any(|c| c.result == rhs && matches!(c.inst, Inst::ConstInt { value: 4, .. }))
            } else {
                false
            }
        });
    assert!(
        has_ptr_mul_4,
        "__c11_atomic_fetch_add on _Atomic(int*) must scale by sizeof(int)=4:\n{m}"
    );

    // fences
    let fence_ords: Vec<AtomicOrdering> = get_fn("test_fences")
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match n.inst {
            Inst::Fence { ordering } => Some(ordering),
            _ => None,
        })
        .collect();
    assert_eq!(
        fence_ords,
        vec![AtomicOrdering::SeqCst, AtomicOrdering::AcqRel],
        "unexpected fence orderings:\n{m}"
    );

    // is_lock_free const return values (1 and 0) and runtime (zero calls)
    for (fname, want) in [
        ("test_lock_free_const_ok", 1u128),
        ("test_lock_free_const_bad", 0u128),
    ] {
        let f = get_fn(fname);
        let ret_ok = f.blocks.iter().any(|(_, b)| match b.term {
            Term::Ret(Some(v)) => b.insts.iter().any(|n| {
                n.result == v && matches!(n.inst, Inst::ConstInt { value, .. } if value == want)
            }),
            _ => false,
        });
        assert!(ret_ok, "{fname} must fold to constant {want}:\n{m}");
    }
    for fname in [
        "test_lock_free_const_ok",
        "test_lock_free_const_bad",
        "test_lock_free_runtime",
        "test_lock_free_u128",
    ] {
        let indirect = get_fn(fname)
            .blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .filter(|n| matches!(n.inst, Inst::CallIndirect { .. } | Inst::Call { .. }))
            .count();
        assert_eq!(indirect, 0, "{fname} must not emit a call:\n{m}");
    }
    // u128 runtime is_lock_free must NOT truncate to I64 (must inspect I128 width!)
    let u128_fn = get_fn("test_lock_free_u128");
    let has_i128_cmp = u128_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .any(|n| {
            matches!(
                n.inst,
                Inst::ICmp { lhs, .. }
                    if u128_fn
                        .values
                        .get(lhs.0)
                        .and_then(|v| m.types().get(v.ty))
                        == Some(&SsaType::Int { bits: 128 })
            )
        });
    assert!(
        has_i128_cmp,
        "test_lock_free_u128 must compare in i128 without truncating to i64:\n{m}"
    );
    let dump = dump_ssa_module(m.data());
    assert!(dump.contains("test_lock_free_const_ok"), "{dump}");
}

#[test]
fn test_v2_3a3_06_inline_asm_elem_types_and_wasm32_lock_free() {
    let src = r#"
int a_cas(volatile int *p, int t, int s) {
    __asm__ __volatile__(
        "lock ; cmpxchg %3, %1"
        : "=a"(t), "=m"(*p)
        : "a"(t), "r"(s)
        : "memory"
    );
    return t;
}
"#;
    let m = lower_src("test-3a3-06", "cas.c", src, CStandard::Gnu11);
    let f = find_func(&m, "a_cas");
    let asm = f
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match &n.inst {
            Inst::InlineAsm(payload) => Some(payload),
            _ => None,
        })
        .expect("expected InlineAsm in a_cas");
    assert!(
        asm.constraints.contains("={ax}"),
        "expected ={{ax}} constraint, got {}",
        asm.constraints
    );
    assert!(
        asm.constraints.contains("=*m"),
        "expected =*m constraint, got {}",
        asm.constraints
    );
    assert!(
        asm.constraints.contains("{ax}"),
        "expected {{ax}} input constraint, got {}",
        asm.constraints
    );
    assert_eq!(
        asm.arg_elem_types,
        vec![Some(utiny_ir::ssa::SsaTypeTable::I32), None, None],
        "expected elementtype(i32) only on indirect memory operand"
    );
    let dump = dump_ssa_module(m.data());
    assert!(
        dump.contains("cmpxchg"),
        "expected cmpxchg template in dump:\n{dump}"
    );

    // Also test wasm32 __c11_atomic_is_lock_free(8) == 1.
    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm32 target");
    let wsrc = "int lf8(void) { return __c11_atomic_is_lock_free(8); }\n";
    let pp_cfg = PreprocConfig::new(wasm, CStandard::Gnu11);
    let pp = preprocess("lf8.c", wsrc, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(
        !pp.diagnostics.has_errors(),
        "{:#?}",
        pp.diagnostics.items()
    );
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        wasm,
        CStandard::Gnu11,
    );
    assert!(
        !parsed.diagnostics.has_errors(),
        "{:#?}",
        parsed.diagnostics.items()
    );
    let sema_cfg = CSemaConfig::new(wasm, CStandard::Gnu11);
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "{:#?}",
        checked.diagnostics.items()
    );
    let lower_cfg = CLowerConfig {
        module_id: "wasm-lf8".to_owned(),
        source_file: Some("lf8.c".to_owned()),
        target: wasm,
        standard: CStandard::Gnu11,
        freestanding: false,
        ubsan: false,
    };
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let wm = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut diags)
        .expect("verified wasm32 module");
    let lf = find_func(&wm, "lf8");
    let ret_one = lf.blocks.iter().any(|(_, b)| match b.term {
        Term::Ret(Some(mut v)) => {
            for _ in 0..2 {
                if let Some(n) = b.insts.iter().find(|n| n.result == v) {
                    match n.inst {
                        Inst::ZExt { val, .. } => v = val,
                        Inst::ConstInt { value: 1, .. } => return true,
                        _ => return false,
                    }
                } else {
                    return false;
                }
            }
            false
        }
        _ => false,
    });
    assert!(
        ret_one,
        "wasm32 __c11_atomic_is_lock_free(8) must fold to 1:\n{wm}"
    );
}

#[test]
fn test_v2_3a3_07_inline_asm_dollar_and_brace_escapes() {
    let src = r#"
void asm_lock_or(int *dst, int src) {
    __asm__ __volatile__("mov %1, %0 ; lock ; orl $0,(%%rsp)" : "=r"(*dst) : "r"(src) : "memory");
}
unsigned long asm_bsr_xor(unsigned long x) {
    unsigned long r;
    __asm__("bsr %1,%0 ; xor $63,%0" : "=r"(r) : "r"(x));
    return r;
}
void asm_variants(int *dst, int src) {
    __asm__ __volatile__("{mov %1, %0|nop}" : "=r"(*dst) : "r"(src));
}
void asm_literal_braces(int *dst, int src) {
    __asm__ __volatile__("/* %{foo%|bar%} */" : "=r"(*dst) : "r"(src));
}
void asm_basic_literal_dollar(void) {
    __asm__ __volatile__("mov $0, %eax");
}
"#;
    let m = lower_src("test-3a3-07", "asm_esc.c", src, CStandard::Gnu11);
    let get_tpl = |fname: &str| {
        find_func(&m, fname)
            .blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .find_map(|n| match &n.inst {
                Inst::InlineAsm(p) => Some(p.template.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing InlineAsm in {fname}"))
    };
    assert_eq!(get_tpl("asm_lock_or"), "mov $1, $0 ; lock ; orl $$0,(%rsp)");
    assert_eq!(get_tpl("asm_bsr_xor"), "bsr $1,$0 ; xor $$63,$0");
    assert_eq!(get_tpl("asm_variants"), "$(mov $1, $0$|nop$)");
    assert_eq!(get_tpl("asm_literal_braces"), "/* {foo|bar} */");
    assert_eq!(get_tpl("asm_basic_literal_dollar"), "mov $$0, %eax");
}

#[test]
fn test_v2_3a3_08_inline_asm_compound_x86_constraints() {
    let src = r#"
static inline void outb(unsigned char v, unsigned short port) {
    __asm__ __volatile__("outb %0,%1" : : "a"(v), "dN"(port));
}
static inline unsigned char inb(unsigned short port) {
    unsigned char v;
    __asm__ __volatile__("inb %1,%0" : "=a"(v) : "dN"(port));
    return v;
}
static inline void outsb(unsigned short port, const void *buf, unsigned long n) {
    __asm__ __volatile__("rep outsb" : "+S"(buf), "+c"(n) : "d"(port));
}
unsigned char io_demo(unsigned short port, const unsigned char *buf, unsigned long n) {
    outb(1, port);
    outsb(port, buf, n);
    return inb(port);
}
void other_constraints(int *dst, int a, int b, int c) {
    __asm__ __volatile__("/* Nd */" : : "Nd"(a));
    __asm__ __volatile__("/* rm */" : "=rm"(*dst) : "ri"(b), "Yz"(c), "{rax}"(a));
}
"#;
    let m = lower_src("test-3a3-08", "io.c", src, CStandard::Gnu11);
    let get_asm_c = |fname: &str| {
        find_func(&m, fname)
            .blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .find_map(|n| match &n.inst {
                Inst::InlineAsm(p) => Some(p.constraints.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing InlineAsm in {fname}"))
    };
    let outb_c = get_asm_c("outb");
    let inb_c = get_asm_c("inb");
    let outsb_c = get_asm_c("outsb");
    assert!(
        outb_c.starts_with("{ax},{dx}N"),
        "expected outb constraints {{ax}},{{dx}}N, got {outb_c:?}"
    );
    assert!(
        inb_c.starts_with("={ax},{dx}N"),
        "expected inb constraints ={{ax}},{{dx}}N, got {inb_c:?}"
    );
    assert!(
        outsb_c.starts_with("={si},={cx},{dx},0,1"),
        "expected outsb constraints ={{si}},={{cx}},{{dx}},0,1, got {outsb_c:?}"
    );

    let other_fn = find_func(&m, "other_constraints");
    let o_asms: Vec<String> = other_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p.constraints.clone()),
            _ => None,
        })
        .collect();
    assert!(
        o_asms.iter().any(|c| c.starts_with("N{dx}")),
        "expected Nd -> N{{dx}}, got {o_asms:?}"
    );
    assert!(
        o_asms.iter().any(|c| c.contains("=*rm")
            && c.contains("ri")
            && c.contains("Yz")
            && c.contains("{rax}")),
        "expected =*rm, ri, Yz, {{rax}} preserved, got {o_asms:?}"
    );
}

#[test]
fn test_v2_3a3_12_global_bitfield_struct_array_and_nested_relocs() {
    let src = r#"
struct OptEntry {
    const char *name;
    const unsigned int flags : 6;
    const unsigned int arg_flags : 10;
    const unsigned short selector;
};
const struct OptEntry uniform_opts[] = {
    { "metric", 1, 2, 10 },
    { "mtu",    3, 4, 20 },
};
const struct OptEntry mixed_opts[] = {
    { "metric", 1, 2, 10 },
    { (const char *)0, 5, 6, 30 },
    { "pointopoint", 7, 8, 40 },
};
struct OuterNested {
    int tag;
    struct OptEntry single;
    struct OptEntry arr[2];
};
const struct OuterNested outer_val = {
    99,
    { "nested", 9, 10, 50 },
    {
        { "first", 11, 12, 60 },
        { (const char *)0, 13, 14, 70 },
    },
};
const char *get_mixed_name(int i) { return mixed_opts[i].name; }
unsigned int get_mixed_flags(int i) { return mixed_opts[i].flags; }
"#;
    let m = lower_src("test-3a3-12", "ifconfig_opts.c", src, CStandard::Gnu11);
    let _ = find_global(&m, "uniform_opts");
    let _ = find_global(&m, "mixed_opts");
    let _ = find_global(&m, "outer_val");
    let dump = dump_ssa_module(m.data());
    assert!(dump.contains("mixed_opts"), "{dump}");
}

#[test]
fn test_v2_3a3_15_c_lower_extern_weak_and_aliases() {
    let src = r#"
extern __attribute__((weak)) const unsigned long _DYNAMIC[];
extern int later_weak_fn(int x);
extern int later_weak_fn(int x) __attribute__((weak));
extern int later_weak_var;
extern int later_weak_var __attribute__((weak));

static void dummy(void) {}
extern __typeof(dummy) __init_tls __attribute__((__weak__, __alias__("dummy")));

int base_fn(int x) { return x + 41; }
int strong_alias_fn(int x) __attribute__((alias("base_fn")));
extern int weak_alias_fn(int x) __attribute__((weak, alias("base_fn")));
extern int chain_b(int x) __attribute__((alias("base_fn")));
extern int chain_c(int x) __attribute__((weak, alias("chain_b")));

int base_global = 7;
extern int alias_global __attribute__((weak, alias("base_global")));
extern int strong_alias_global __attribute__((alias("base_global")));

int use_all(void) {
    int r = strong_alias_fn(1) + weak_alias_fn(2) + chain_c(3);
    r += alias_global + strong_alias_global;
    if (_DYNAMIC) r += (int)_DYNAMIC[0];
    r += later_weak_fn(0) + later_weak_var;
    __init_tls();
    return r;
}
"#;
    let m = lower_src("test-3a3-15", "aliases.c", src, CStandard::Gnu11);
    let dyn_g = find_global(&m, "_DYNAMIC");
    assert_eq!(dyn_g.linkage, Linkage::ExternWeak);
    assert_eq!(dyn_g.init, GlobalInit::Extern);

    let lwf = find_func(&m, "later_weak_fn");
    assert!(lwf.is_declaration);
    assert_eq!(lwf.linkage, Linkage::ExternWeak);

    let lwv = find_global(&m, "later_weak_var");
    assert_eq!(lwv.linkage, Linkage::ExternWeak);
    assert_eq!(lwv.init, GlobalInit::Extern);

    let alias = |name: &str| {
        m.aliases()
            .iter()
            .find(|a| a.name == name)
            .unwrap_or_else(|| panic!("missing alias `{name}` in {:?}", m.aliases()))
    };
    assert_eq!(alias("__init_tls").linkage, Linkage::Weak);
    assert_eq!(alias("strong_alias_fn").linkage, Linkage::External);
    assert_eq!(alias("weak_alias_fn").linkage, Linkage::Weak);
    assert_eq!(alias("chain_b").linkage, Linkage::External);
    assert_eq!(alias("chain_c").linkage, Linkage::Weak);
    assert_eq!(alias("alias_global").linkage, Linkage::Weak);
    assert_eq!(alias("strong_alias_global").linkage, Linkage::External);

    let dump = dump_ssa_module(m.data());
    assert!(dump.contains("extern_weak"), "{dump}");
    assert!(dump.contains("alias @__init_tls"), "{dump}");
}

#[test]
fn test_v2_3a3_16_c_lower_const_dead_branch_pruning() {
    let src = r#"
extern int BUG_undefined(void);
extern int BUG_dead_then(void);
extern int BUG_dead_else(void);
extern int BUG_dead_while(void);
extern int BUG_dead_for(void);
extern int BUG_wrong_size(void);
extern int BUG_cond_a(void);
extern int BUG_elvis(void);
extern int BUG_and_rhs(void);
extern int BUG_or_rhs(void);
extern int ok(void);
extern int side_effect(void);

int f_after_if(void) {
    if (sizeof(unsigned) == 4)
        return 1;
    return BUG_undefined();
}

int f_if_else(void) {
    int r = 0;
    if (0) { r = BUG_dead_then(); } else { r = ok(); }
    if (1) { r += ok(); } else { r += BUG_dead_else(); }
    return r;
}

int f_loops(void) {
    int i = 0;
    while (0) { BUG_dead_while(); }
    for (i = 0; 0; i++) { BUG_dead_for(); }
    return i;
}

int f_cond_and_logic(void) {
    int a = (sizeof(int) == 4 ? 42 : BUG_wrong_size());
    int b = (0 ? BUG_cond_a() : 7);
    int c = (1 ?: BUG_elvis());
    int d = (0 && BUG_and_rhs());
    int e = (1 || BUG_or_rhs());
    int f = (side_effect() && 0);
    return a + b + c + d + e + f;
}

int f_goto_if_zero(int take) {
    if (take) goto target;
    if (0) {
target:
        return 99;
    }
    return 1;
}

int f_goto_after_ret(int take) {
    if (take) goto target;
    return 1;
target:
    return 99;
}
"#;
    let m = lower_src("test-3a3-16", "dead_prune.c", src, CStandard::Gnu11);
    let dump = dump_ssa_module(m.data());
    for sym in [
        "BUG_undefined",
        "BUG_dead_then",
        "BUG_dead_else",
        "BUG_dead_while",
        "BUG_dead_for",
        "BUG_wrong_size",
        "BUG_cond_a",
        "BUG_elvis",
        "BUG_and_rhs",
        "BUG_or_rhs",
    ] {
        let called = m.functions().iter().any(|(_, f)| {
            !f.is_declaration
                && f.blocks.iter().any(|(_, b)| {
                    b.insts.iter().any(|n| match n.inst {
                        Inst::Call { callee, .. } => {
                            m.functions().get(callee.0).is_some_and(|cf| cf.name == sym)
                        }
                        _ => false,
                    })
                })
        });
        assert!(!called, "dead callee `{sym}` must not be called:\n{dump}");
    }
    // side_effect() in `(side_effect() && 0)` MUST be preserved.
    let se_called = m.functions().iter().any(|(_, f)| {
        f.name == "f_cond_and_logic"
            && f.blocks.iter().any(|(_, b)| {
                b.insts.iter().any(|n| match n.inst {
                    Inst::Call { callee, .. } => m
                        .functions()
                        .get(callee.0)
                        .is_some_and(|cf| cf.name == "side_effect"),
                    _ => false,
                })
            })
    });
    assert!(se_called, "side_effect() must be preserved:\n{dump}");
    // Soundness guard: labeled blocks inside `if (0)` and after `return` must survive.
    for fname in ["f_goto_if_zero", "f_goto_after_ret"] {
        let f = find_func(&m, fname);
        let has_lbl = f.blocks.iter().any(|(_, b)| b.name.contains("target"));
        assert!(has_lbl, "`target` block missing in {fname}:\n{dump}");
    }
}

#[test]
fn test_v2_3a3_17_c_lower_const_expr_folding_accuracy() {
    let src = r#"
extern int BUG_bad_fold(void);

int check_all(void) {
    struct S { char a; int b; double c; };
    if (sizeof(struct S) != 16) return BUG_bad_fold();
    int x = 0;
    if (sizeof(x) != 4) return BUG_bad_fold();
    if (_Alignof(double) != 8) return BUG_bad_fold();
    if (_Alignof(x) != 4) return BUG_bad_fold();
    if (!((1 + 2) * 3 == 9 && 10 - 3 != 6 && 2 < 3 && 3 <= 3 && 5 > 4 && 4 >= 4))
        return BUG_bad_fold();
    if (!(((0x0f & 0x33) == 0x03) && ((0x05 | 0x0a) == 0x0f) && ((0x0f ^ 0x05) == 0x0a)))
        return BUG_bad_fold();
    if (!(((1 << 4) == 16) && ((32 >> 2) == 8) && (~0 == -1)))
        return BUG_bad_fold();
    if (!(!0 && (1 && 2) && (0 || 1)))
        return BUG_bad_fold();
    /* Width-truncating casts MUST fold with exact C widths. */
    if (!((unsigned char)0x100 == 0)) return BUG_bad_fold();
    if (!((signed char)0xff == -1)) return BUG_bad_fold();
    if (!((unsigned short)0x10001 == 1)) return BUG_bad_fold();
    if (!((_Bool)2 == 1)) return BUG_bad_fold();
    if ((-1 < 1U)) return BUG_bad_fold();
    if (((unsigned int)-1) != 0xffffffffU) return BUG_bad_fold();
    return 0;
}
"#;
    let m = lower_src("test-3a3-17", "const_fold.c", src, CStandard::Gnu11);
    let called = m.functions().iter().any(|(_, f)| {
        f.name == "check_all"
            && f.blocks.iter().any(|(_, b)| {
                b.insts.iter().any(|n| match n.inst {
                    Inst::Call { callee, .. } => m
                        .functions()
                        .get(callee.0)
                        .is_some_and(|cf| cf.name == "BUG_bad_fold"),
                    _ => false,
                })
            })
    });
    assert!(
        !called,
        "BUG_bad_fold must be completely pruned:\n{}",
        dump_ssa_module(m.data())
    );
}

#[test]
fn test_v2_3a3_18_local_register_asm_bindings() {
    let src = r#"
long sys6(long n, long a1, long a2, long a3, long a4, long a5, long a6) {
    unsigned long ret;
    register long r10 __asm__("r10") = a4;
    register long r8 __asm__("%r8") = a5;
    register long r9 __asm__("r9") = a6;
    __asm__ __volatile__("syscall"
        : "=a"(ret)
        : "a"(n), "D"(a1), "S"(a2), "d"(a3), "r"(r10), "r"(r8), "r"(r9)
        : "rcx", "r11", "memory");
    return (long)ret;
}

long out_rw_and_preserved(long v) {
    register long r10 __asm__("r10") = 0;
    register long r8 __asm__("r8") = v;
    long mem = 3;
    __asm__ __volatile__("nop"
        : "=r"(r10), "+r"(r8)
        : "m"(r10), "i"(42), "0"(mem));
    return r10 + r8;
}
"#;
    let m = lower_src("test-3a3-18", "reg_asm.c", src, CStandard::Gnu11);
    let dump = dump_ssa_module(m.data());
    assert!(
        dump.contains("={ax},{ax},{di},{si},{dx},{r10},{r8},{r9},~{rcx},~{r11},~{memory}"),
        "sys6 constraints must bind r10/r8/r9:\n{dump}"
    );
    assert!(
        dump.contains("={r10},={r8},*m,i,0,1"),
        "out/rw constraints must bind r10/r8 while leaving *m, i, and tied 0 intact:\n{dump}"
    );
}

#[test]
fn test_v2_3a3_19_sysv_va_list_pointer_decay() {
    let src = r#"
typedef __builtin_va_list va_list;
extern int vsnprintf(char *buf, unsigned long n, const char *fmt, va_list ap);
int vsum(int n, va_list ap) {
    return __builtin_va_arg(ap, int);
}
int vfwd(char *buf, unsigned long n, const char *fmt, va_list ap) {
    va_list ap2;
    __builtin_va_copy(ap2, ap);
    int r = vsnprintf(buf, n, fmt, ap);
    __builtin_va_end(ap2);
    return r;
}
int take_ptr(va_list *ap) {
    return __builtin_va_arg(*ap, int);
}
"#;
    let m_x64 = lower_src("test-3a3-19-x64", "va.c", src, CStandard::Gnu11);
    let vsum_x64 = find_func(&m_x64, "vsum");
    assert_eq!(
        m_x64.types().get(vsum_x64.params[1].ty),
        Some(&SsaType::Ptr),
        "SysV x86_64 va_list param must decay to ptr:\n{}",
        dump_ssa_module(m_x64.data())
    );
    let vsnp_x64 = find_func(&m_x64, "vsnprintf");
    assert_eq!(
        m_x64.types().get(vsnp_x64.params[3].ty),
        Some(&SsaType::Ptr),
        "SysV x86_64 vsnprintf va_list param must decay to ptr"
    );

    let aarch64 = TargetSpec::from_triple("aarch64-unknown-linux-gnu").unwrap();
    let m_arm = lower_src_for_target("test-3a3-19-arm", "va.c", src, CStandard::Gnu11, aarch64);
    let vsum_arm = find_func(&m_arm, "vsum");
    assert_ne!(
        m_arm.types().get(vsum_arm.params[1].ty),
        Some(&SsaType::Ptr),
        "non-SysV-x86_64 aarch64 va_list param must keep non-decayed ABI:\n{}",
        dump_ssa_module(m_arm.data())
    );
}

#[test]
fn test_v2_3a3_21_f80_literals_globals_casts_and_variadics() {
    use utiny_ir::ssa::FloatKind;

    let src = r#"
const long double c_zero = 0.0L;
const long double c_nzero = -0.0L;
const long double c_one = 1.0L;
const long double c_pi = 3.14159265358979323846L;
const long double c_maxp = 0x1p16383L;
const long double c_minn = 0x1p-16382L;
const long double c_sub = 0x1p-16400L;
const long double c_submin = 0x1p-16445L;
const long double c_max = 0x1.fffffffffffffffep+16383L;
const long double c_n120 = -0x1p120L;
const long double c_p0 = 1.2617719307481059087798E-4L;
const long double c_dmax = 1.18973149535723176502e+4932L;
const long double c_dmin = 3.36210314311209350626e-4932L;
const long double c_cos_c1 = 0.0416666666666666666136L;
const long double c_sin_s1 = -0.166666666666666666671L;

union ldshape {
    long double f;
    struct { unsigned long m; unsigned short se; } i;
};
const union ldshape g_u_pi = { 3.14159265358979323846L };

void sink(int n, ...);
void pass_ld(long double x, double d, float f) {
    sink(3, x, (long double)d, (long double)f);
}
long double cast_roundtrip(long x, unsigned long u, double d) {
    return (long double)x + (long double)u + (long double)d;
}
"#;
    let m = lower_src("test-3a3-21-f80", "f80.c", src, CStandard::Gnu11);
    let expected: &[(&str, u128)] = &[
        ("c_zero", 0x0000_0000_0000_0000_0000),
        ("c_nzero", 0x8000_0000_0000_0000_0000),
        ("c_one", 0x3FFF_8000_0000_0000_0000),
        ("c_pi", 0x4000_C90F_DAA2_2168_C235),
        ("c_maxp", 0x7FFE_8000_0000_0000_0000),
        ("c_minn", 0x0001_8000_0000_0000_0000),
        ("c_sub", 0x0000_0000_2000_0000_0000),
        ("c_submin", 0x0000_0000_0000_0000_0001),
        ("c_max", 0x7FFE_FFFF_FFFF_FFFF_FFFF),
        ("c_n120", 0xC077_8000_0000_0000_0000),
        ("c_p0", 0x3FF2_844E_6EAF_225F_424E),
        ("c_dmax", 0x7FFE_FFFF_FFFF_FFFF_FFFF),
        ("c_dmin", 0x0001_8000_0000_0000_0000),
        ("c_cos_c1", 0x3FFA_AAAA_AAAA_AAAA_AA9B),
        ("c_sin_s1", 0xBFFC_AAAA_AAAA_AAAA_AAAB),
    ];
    for &(name, want) in expected {
        let g = m
            .globals()
            .iter()
            .find(|(_, g)| g.name == name)
            .unwrap_or_else(|| panic!("missing global {name}"))
            .1;
        assert_eq!(
            m.types().get(g.ty),
            Some(&SsaType::Float(FloatKind::F80)),
            "{name} must lower to FloatKind::F80"
        );
        assert_eq!(
            g.init,
            GlobalInit::Float {
                ty: g.ty,
                bits: want
            },
            "global {name} bits mismatch"
        );
    }

    // Union byte buffer initializer: 10 LE bytes + 6 zero pad bytes.
    let gu = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_u_pi")
        .expect("missing g_u_pi")
        .1;
    let want_bytes: [u8; 16] = (0x4000_C90F_DAA2_2168_C235u128).to_le_bytes();
    assert_eq!(
        gu.init,
        GlobalInit::Bytes(want_bytes.to_vec()),
        "union ldshape bytes must be 10 LE bytes + 6 zero pad bytes"
    );

    // Variadic call must preserve F80 without truncating to F64.
    let pass_ld = find_func(&m, "pass_ld");
    let mut saw_f80_call = false;
    for (_, blk) in pass_ld.blocks.iter() {
        for node in &blk.insts {
            if let Inst::Call { args, .. } = &node.inst {
                let arg1_ty = pass_ld.values.get(args[1].0).map(|v| v.ty);
                assert_eq!(
                    arg1_ty.and_then(|t| m.types().get(t)),
                    Some(&SsaType::Float(FloatKind::F80)),
                    "variadic long double argument must remain f80"
                );
                saw_f80_call = true;
            }
        }
    }
    assert!(saw_f80_call);

    // Non-Apple x86_64 uses F80, Apple aarch64 keeps F64.
    let darwin = TargetSpec::from_triple("aarch64-apple-darwin").unwrap();
    let m_mac = lower_src_for_target("test-3a3-21-mac", "f80.c", src, CStandard::Gnu11, darwin);
    let g_mac = m_mac
        .globals()
        .iter()
        .find(|(_, g)| g.name == "c_one")
        .unwrap()
        .1;
    assert_eq!(
        m_mac.types().get(g_mac.ty),
        Some(&SsaType::Float(FloatKind::F64))
    );
}

#[test]
fn test_v2_3a3_22_f80_x87_inline_asm_and_frexpl_lowering() {
    use utiny_ir::ssa::FloatKind;

    let src = r#"
long double my_fabsl(long double x) { __asm__ ("fabs" : "+t"(x)); return x; }
long double my_sqrtl(long double x) { __asm__ ("fsqrt" : "+t"(x)); return x; }
long double my_rintl(long double x) { __asm__ ("frndint" : "+t"(x)); return x; }
long my_lrintl(long double x) { long r; __asm__ ("fistpll %0" : "=m"(r) : "t"(x) : "st"); return r; }
long long my_llrintl(long double x) { long long r; __asm__ ("fistpll %0" : "=m"(r) : "t"(x) : "st"); return r; }
union ldshape { long double f; struct { unsigned long m; unsigned short se; } i; };
long double my_frexpl(long double x, int *e) {
    union ldshape u = {x};
    int ee = u.i.se & 0x7fff;
    if (!ee) {
        if (x) {
            x = my_frexpl(x * 0x1p120L, e);
            *e -= 120;
        } else {
            *e = 0;
        }
        return x;
    } else if (ee == 0x7fff) {
        return x;
    }
    *e = ee - 0x3ffe;
    u.i.se &= 0x8000;
    u.i.se |= 0x3ffe;
    return u.f;
}
"#;
    let m = lower_src("test-3a3-22-x87", "x87.c", src, CStandard::Gnu11);
    let fabsl = find_func(&m, "my_fabsl");
    assert_eq!(
        m.types().get(fabsl.ret_ty),
        Some(&SsaType::Float(FloatKind::F80))
    );
    let mut saw_st_asm = false;
    for (_, blk) in fabsl.blocks.iter() {
        for node in &blk.insts {
            if let Inst::InlineAsm(asm) = &node.inst {
                assert!(
                    asm.constraints.contains("={st}") && asm.constraints.contains(",0"),
                    "unexpected fabsl constraints: {}",
                    asm.constraints
                );
                saw_st_asm = true;
            }
        }
    }
    assert!(saw_st_asm, "expected InlineAsm in my_fabsl");
    let frexpl = find_func(&m, "my_frexpl");
    assert_eq!(
        m.types().get(frexpl.params[0].ty),
        Some(&SsaType::Float(FloatKind::F80))
    );
}

#[test]
fn test_v2_3a3_24_parse_dec_f80_zero_huge_exponent() {
    let src = r#"
long double z1 = 0e99999999999999999999L;
long double z2 = 0.0e99999999999999999999L;
long double z3 = 0.000e-99999999999999999999L;
long double nz = -0.0e99999999999999999999L;
"#;
    let m = lower_src("test-3a3-24-f80-zero", "f80z.c", src, CStandard::Gnu11);
    for (name, expected) in [
        ("z1", 0u128),
        ("z2", 0u128),
        ("z3", 0u128),
        ("nz", 0x8000_0000_0000_0000_0000u128),
    ] {
        let g = find_global(&m, name);
        match g.init {
            GlobalInit::Float { bits, .. } => {
                assert_eq!(bits, expected, "global `{name}` bits mismatch");
            }
            GlobalInit::ZeroInit if expected == 0 => {}
            ref other => panic!("unexpected init for `{name}`: {other:?}"),
        }
    }
}

#[test]
fn test_v2_3a3_25_f80_const_fold_and_static_init_precision() {
    let src = r#"
extern void bad(void);
extern void good(void);

static long double a = 1.0L + 1.0e-18L;
static long double b = (long double)(double)0.1L;
static long double c = -1u;
static struct { int tag; long double x; } g_s = { 7, 1.0L + 1.0e-18L };
union U { long double x; unsigned char raw[16]; };
static union U g_u = { .raw = { 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16 }, .x = 1.0L + 1.0e-18L };

void check(void) {
    if (1.0L + 1.0e-18L == 1.0L) { bad(); } else { good(); }
    if (1e-400L) { good(); }
    if (1e400L == 1e500L) { bad(); } else { good(); }
}
"#;
    let m = lower_src("test-3a3-25-f80-prec", "f80p.c", src, CStandard::Gnu11);
    let one_bits = 0x3FFF_8000_0000_0000_0000u128;
    let a = find_global(&m, "a");
    match a.init {
        GlobalInit::Float { bits, .. } => {
            assert_ne!(bits, one_bits, "a must preserve >53-bit significand");
        }
        ref other => panic!("unexpected init for a: {other:?}"),
    }
    let b = find_global(&m, "b");
    let expected_b = utiny_frontend_c::c_v2::f64_to_f80_bits(0.1_f64);
    match b.init {
        GlobalInit::Float { bits, .. } => {
            assert_eq!(bits, expected_b, "b must round through f64 first");
        }
        ref other => panic!("unexpected init for b: {other:?}"),
    }
    let c = find_global(&m, "c");
    let expected_c = utiny_frontend_c::c_v2::u128_to_f80_bits(4294967295u128);
    match c.init {
        GlobalInit::Float { bits, .. } => {
            assert_eq!(bits, expected_c, "c (-1u) must be 4294967295.0L, not -1.0L");
        }
        ref other => panic!("unexpected init for c: {other:?}"),
    }
    let gu = find_global(&m, "g_u");
    if let GlobalInit::Bytes(bytes) = &gu.init {
        assert_eq!(bytes.len(), 16);
        assert_eq!(
            &bytes[10..16],
            &[0, 0, 0, 0, 0, 0],
            "g_u padding bytes 10..16 must be zero"
        );
        let mut arr = [0u8; 16];
        arr[..10].copy_from_slice(&bytes[..10]);
        assert_ne!(
            u128::from_le_bytes(arr),
            one_bits,
            "g_u must preserve 80-bit precision"
        );
    } else {
        panic!("expected Bytes init for g_u, got {:?}", gu.init);
    }
    let gs = find_global(&m, "g_s");
    assert_eq!(m.types().size_of(&target(), gs.ty), Some(32));

    // Verify DCE did NOT eliminate good() calls or emit unconditional bad().
    let ir = dump_ssa_module(m.data());
    let check_fn = find_func(&m, "check");
    let good_fn_id = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "good")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("good decl");
    let mut good_calls = 0usize;
    for (_, blk) in check_fn.blocks.iter() {
        for node in &blk.insts {
            if let Inst::Call { callee, .. } = &node.inst
                && *callee == good_fn_id
            {
                good_calls += 1;
            }
        }
    }
    assert_eq!(
        good_calls, 3,
        "all 3 good() calls must remain (got {good_calls}):\n{ir}"
    );
}

#[test]
fn test_v2_3a3_28_single_char_x86_asm_constraints() {
    let src = r#"
long f_ea(long x) { long r; __asm__("" : "=r"(r) : "ea"(x)); return r; }
long f_ed(long x) { long r; __asm__("" : "=r"(r) : "ed"(x)); return r; }
long f_ka(long x) { long r; __asm__("" : "=r"(r) : "ka"(x)); return r; }
long f_Ca(long x) { long r; __asm__("" : "=r"(r) : "Ca"(x)); return r; }
double f_two_char(double x) {
    double r;
    __asm__("" : "=x"(r) : "Yz"(x));
    __asm__("" : "=x"(r) : "Yi"(x));
    __asm__("" : "=x"(r) : "Yk"(x));
    __asm__("" : "=x"(r) : "Ym"(x));
    __asm__("" : "=x"(r) : "Ws"(x));
    __asm__("" : "=x"(r) : "Wa"(x));
    return r;
}
"#;
    let m = lower_src("test-3a3-28-asm-c", "asmc.c", src, CStandard::Gnu11);
    let get_constraints = |fname: &str| -> Vec<String> {
        let f = find_func(&m, fname);
        let mut out = Vec::new();
        for (_, blk) in f.blocks.iter() {
            for node in &blk.insts {
                if let Inst::InlineAsm(asm) = &node.inst {
                    out.push(asm.constraints.clone());
                }
            }
        }
        out
    };
    assert!(
        get_constraints("f_ea").iter().any(|c| c.contains("e{ax}")),
        "ea -> e{{ax}}: {:?}",
        get_constraints("f_ea")
    );
    assert!(
        get_constraints("f_ed").iter().any(|c| c.contains("e{dx}")),
        "ed -> e{{dx}}: {:?}",
        get_constraints("f_ed")
    );
    assert!(
        get_constraints("f_ka").iter().any(|c| c.contains("k{ax}")),
        "ka -> k{{ax}}: {:?}",
        get_constraints("f_ka")
    );
    assert!(
        get_constraints("f_Ca").iter().any(|c| c.contains("C{ax}")),
        "Ca -> C{{ax}}: {:?}",
        get_constraints("f_Ca")
    );
    let two = get_constraints("f_two_char").join(" | ");
    for pat in ["Yz", "Yi", "Yk", "Ym", "Ws", "Wa"] {
        assert!(
            two.contains(pat),
            "2-char constraint `{pat}` must stay untouched: {two}"
        );
    }
}

#[test]
fn test_v2_3a3_29_global_bitfield_union_nested_desig_and_array_pad() {
    let src = r#"
int g = 123;
union U { void *p; struct { unsigned a : 8; } b; } u = { .p = &g, .b = { .a = 0x55 } };
union N {
    struct { int x; int y; } a;
    int arr[4];
};
union N n1 = { .a.y = 42 };
union N n2 = { .arr[2] = 99 };
struct H { int a; short b; };
struct H harr[2] = { { 1, 2 }, { 3, 4 } };
// Heterogeneous array where element 0 is a compound struct with smaller lowered type than elem_sz (e.g. char[2] inside struct/union)
union SmallBig { char c[2]; long long big; };
union SmallBig sb[2] = { { .c = { 1, 2 } }, { .big = 0x0102030405060708LL } };
struct PadMix { unsigned char x; unsigned int y : 4; int z; };
struct PadMix pm = { 0x11, 0x5, 0x22334455 };
"#;
    let m = lower_src("test-3a3-29-glob", "glob.c", src, CStandard::Gnu11);
    let gu = find_global(&m, "u");
    match &gu.init {
        GlobalInit::Bytes(b) => {
            assert_eq!(b[0], 0x55, "u.b.a must be 0x55, got {b:?}");
        }
        other => panic!("u must have Bytes init with reloc cleared, got {other:?}"),
    }
    let gn1 = find_global(&m, "n1");
    match &gn1.init {
        GlobalInit::Bytes(b) => {
            assert_eq!(
                i32::from_le_bytes(b[4..8].try_into().unwrap()),
                42,
                "n1.a.y at offset 4 must be 42, got {b:?}"
            );
        }
        other => panic!("n1 expected Bytes init, got {other:?}"),
    }
    let gn2 = find_global(&m, "n2");
    match &gn2.init {
        GlobalInit::Bytes(b) => {
            assert_eq!(
                i32::from_le_bytes(b[8..12].try_into().unwrap()),
                99,
                "n2.arr[2] at offset 8 must be 99, got {b:?}"
            );
        }
        other => panic!("n2 expected Bytes init, got {other:?}"),
    }
    let gsb = find_global(&m, "sb");
    assert_eq!(
        m.types().size_of(&target(), gsb.ty),
        Some(16),
        "sb[2] must be 16 bytes (elem 0 padded to 8 bytes)"
    );
    let gpm = find_global(&m, "pm");
    assert_eq!(
        m.types().size_of(&target(), gpm.ty),
        Some(8),
        "pm size must be 8 bytes"
    );
}

#[test]
fn test_v2_3a3_31_f80_add_raw_diff_boundary() {
    let src = r#"
static long double t_far_hex = 1.0L - 0x1.0000000000000002p-100L;
static long double t_far_dec = 1.0L - 1e-40L;
static long double t_just_below = 1.0L - 0x1.0000000000000002p-65L;
static long double t_exact_tie = 1.0L - 0x1p-65L;
"#;
    let m = lower_src("test-3a3-31-f80-diff", "f80d.c", src, CStandard::Gnu11);
    let get_bits = |name: &str| match find_global(&m, name).init {
        GlobalInit::Float { bits, .. } => bits,
        ref other => panic!("expected Float init for `{name}`, got {other:?}"),
    };
    let one = 0x3FFF_8000_0000_0000_0000u128;
    let one_minus_ulp = 0x3FFE_FFFF_FFFF_FFFF_FFFFu128;
    assert_eq!(
        get_bits("t_far_hex"),
        one,
        "1.0L - 0x1.0000000000000002p-100L must round to exact 1.0L"
    );
    assert_eq!(
        get_bits("t_far_dec"),
        one,
        "1.0L - 1e-40L must round to exact 1.0L"
    );
    assert_eq!(
        get_bits("t_just_below"),
        one_minus_ulp,
        "1.0L - 0x1.0000000000000002p-65L (raw_diff==65, sig_sm>2^63) must round down to 1.0L - 2^-64"
    );
    assert_eq!(
        get_bits("t_exact_tie"),
        one,
        "1.0L - 0x1p-65L (exact halfway tie) must round to even 1.0L"
    );
}

#[test]
fn test_v2_3a3_32_non_f80_globals_and_casts_from_long_double() {
    let src = r#"
extern void bad(void);
extern void good(void);

static double d = 1.5L;
static float f = 2.5L;
static double d2 = (double)1.5L;
static double d3 = (double)1.5L + 0.5;
static _Bool b = 1.5L;
static _Bool bs = 1e-400L;
static _Bool bz = 0.0L;
static int n = (int)3.0L;
static int n2 = -3.9L;
static unsigned long long u = (unsigned long long)18446744073709551615.0L;
struct S { double d; float f; int i; _Bool b; };
static struct S s = { 1.5L, (float)2.5L, (int)3.0L, 1e-400L };
struct SP { double d; float f; int i; _Bool b; unsigned bf : 3; };
static struct SP sp = { 1.5L, 2.5L, -3.9L, 1e-400L, 5.9L };

void check_no_prune(void) {
    if (1.0L + 1.0e-18L == 1.0L) { bad(); } else { good(); }
    if (1e400L == 1e500L) { bad(); } else { good(); }
}
"#;
    let m = lower_src("test-3a3-32-f80-casts", "f80c.c", src, CStandard::Gnu11);
    let get_f64 = |name: &str| match find_global(&m, name).init {
        GlobalInit::Float { bits, .. } => f64::from_bits(bits as u64),
        ref other => panic!("expected Float(f64) for `{name}`, got {other:?}"),
    };
    let get_f32 = |name: &str| match find_global(&m, name).init {
        GlobalInit::Float { bits, .. } => f32::from_bits(bits as u32),
        ref other => panic!("expected Float(f32) for `{name}`, got {other:?}"),
    };
    let get_int = |name: &str| match find_global(&m, name).init {
        GlobalInit::Int { value, .. } => value,
        GlobalInit::ZeroInit => 0,
        ref other => panic!("expected Int for `{name}`, got {other:?}"),
    };
    assert_eq!(get_f64("d"), 1.5_f64);
    assert_eq!(get_f32("f"), 2.5_f32);
    assert_eq!(get_f64("d2"), 1.5_f64);
    assert_eq!(get_f64("d3"), 2.0_f64);
    assert_eq!(get_int("b"), 1);
    assert_eq!(
        get_int("bs"),
        1,
        "1e-400L must not underflow via f64 for _Bool"
    );
    assert_eq!(get_int("bz"), 0);
    assert_eq!(get_int("n") as i32, 3);
    assert_eq!(get_int("n2") as i32, -3);
    assert_eq!(get_int("u") as u64, u64::MAX);

    match &find_global(&m, "s").init {
        GlobalInit::Aggregate(items) => {
            assert_eq!(items.len(), 4);
            assert!(
                matches!(items[0], GlobalInit::Float { bits, .. } if f64::from_bits(bits as u64) == 1.5)
            );
            assert!(
                matches!(items[1], GlobalInit::Float { bits, .. } if f32::from_bits(bits as u32) == 2.5)
            );
            assert!(matches!(items[2], GlobalInit::Int { value: 3, .. }));
            assert!(matches!(items[3], GlobalInit::Int { value: 1, .. }));
        }
        other => panic!("expected Aggregate for `s`, got {other:?}"),
    }
    match &find_global(&m, "sp").init {
        GlobalInit::Bytes(bytes) => {
            assert_eq!(f64::from_le_bytes(bytes[0..8].try_into().unwrap()), 1.5);
            assert_eq!(f32::from_le_bytes(bytes[8..12].try_into().unwrap()), 2.5);
            assert_eq!(i32::from_le_bytes(bytes[12..16].try_into().unwrap()), -3);
            assert_eq!(bytes[16], 1, "sp.b must be 1 for 1e-400L");
            assert_eq!(bytes[17] & 0x7, 5, "sp.bf must be 5 for 5.9L");
        }
        other => panic!("expected Bytes for `sp`, got {other:?}"),
    }

    let check_fn = find_func(&m, "check_no_prune");
    let good_fn_id = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "good")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("good decl");
    let mut good_calls = 0usize;
    for (_, blk) in check_fn.blocks.iter() {
        for node in &blk.insts {
            if let Inst::Call { callee, .. } = &node.inst
                && *callee == good_fn_id
            {
                good_calls += 1;
            }
        }
    }
    assert_eq!(good_calls, 2, "both good() calls must remain unpruned");
}

#[test]
fn test_v2_3a4_01_is_constexpr_lower() {
    let src = r#"
#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
int f(int x) { return __builtin_choose_expr(__is_constexpr(x), 111, 222); }
int g(void) { return __builtin_choose_expr(__is_constexpr(7), 111, 222); }
int sz_void(void) { return (int)sizeof(void); }
int sz_fn(void) { return (int)sizeof(void(void)); }
"#;
    let m = lower_src("test-3a4-01", "constexpr.c", src, CStandard::Gnu11);
    let ret_const = |name: &str| -> Option<u128> {
        let f = find_func(&m, name);
        f.blocks.iter().find_map(|(_, b)| match b.term {
            Term::Ret(Some(mut v)) => {
                for _ in 0..4 {
                    let n = b.insts.iter().find(|n| n.result == v)?;
                    match n.inst {
                        Inst::ConstInt { value, .. } => return Some(value),
                        Inst::Trunc { val, .. }
                        | Inst::ZExt { val, .. }
                        | Inst::SExt { val, .. } => v = val,
                        _ => return None,
                    }
                }
                None
            }
            _ => None,
        })
    };
    assert_eq!(ret_const("f"), Some(222));
    assert_eq!(ret_const("g"), Some(111));
    assert_eq!(ret_const("sz_void"), Some(1));
    assert_eq!(ret_const("sz_fn"), Some(1));
}

#[test]
fn test_v2_3a4_02_gnu_local_label_lower_distinct_blocks() {
    let src = r#"
#define PICK(x) ({ __label__ __out; int __r = 1; if (x) { __r = 2; goto __out; } __r = 3; __out: __r; })
int both(int a, int b) {
    return PICK(a) + PICK(b);
}
"#;
    let m = lower_src("test-3a4-02", "llbl.c", src, CStandard::Gnu11);
    let f = find_func(&m, "both");
    let local_blocks: Vec<_> = f
        .blocks
        .iter()
        .filter(|(_, b)| b.name.starts_with("llbl.__out."))
        .map(|(id, b)| (id, b.name.clone()))
        .collect();
    assert!(
        local_blocks.len() >= 2,
        "expected >= 2 distinct llbl.__out.* blocks, got: {local_blocks:?}\n{m}"
    );
    assert_ne!(local_blocks[0].0, local_blocks[1].0);
    assert_ne!(local_blocks[0].1, local_blocks[1].1);
}

#[test]
fn test_v2_3a4_03_inline_asm_cc_flag_output_constraints() {
    let src = r#"
void cc_all(int a, int b) {
    unsigned char s, e, ne, z, nz, c, nc, o, ab, bl, gt, lt;
    __asm__ __volatile__("sub %2, %1" : "=@ccs"(s) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@cce"(e) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccne"(ne) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccz"(z) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccnz"(nz) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccc"(c) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccnc"(nc) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@cco"(o) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@cca"(ab) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccb"(bl) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccg"(gt) : "r"(a), "r"(b) : "cc");
    __asm__ __volatile__("sub %2, %1" : "=@ccl"(lt) : "r"(a), "r"(b) : "cc");
    (void)(s + e + ne + z + nz + c + nc + o + ab + bl + gt + lt);
}
"#;
    let m = lower_src("test-3a4-03", "cc.c", src, CStandard::Gnu11);
    let f = find_func(&m, "cc_all");
    let cs: Vec<String> = f
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p.constraints.clone()),
            _ => None,
        })
        .collect();
    for suffix in [
        "s", "e", "ne", "z", "nz", "c", "nc", "o", "a", "b", "g", "l",
    ] {
        let want = format!("={{@cc{suffix}}},");
        assert!(
            cs.iter().any(|c| c.starts_with(&want)),
            "expected constraint starting with {want:?}, got {cs:?}"
        );
    }
}

#[test]
fn test_v2_3a4_04_inline_asm_imm_operands_lower() {
    let src = r#"
struct S { int a; long b; };
extern int sym_a(void);
int arr[4] = { 1, 2, 3, 4 };
void *imm_ops(void) {
    void *p;
    long v;
    __asm__("leaq %c1(%%rip), %0" : "=r"(p) : "i"(sym_a));
    __asm__("leaq %c1(%%rip), %0" : "=r"(p) : "i"(__FILE__));
    __asm__("leaq %c1(%%rip), %0" : "=r"(p) : "i"(&arr[2]));
    __asm__("movq %1, %0" : "=r"(v) : "i"(42));
    __asm__("movq %1, %0" : "=r"(v) : "i"(sizeof(struct S)));
    (void)v;
    return p;
}
"#;
    let m = lower_src("test-3a4-04", "imm.c", src, CStandard::Gnu11);
    let f = find_func(&m, "imm_ops");
    let asms: Vec<_> = f
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        asms.len(),
        5,
        "expected 5 InlineAsm ops, got {}",
        asms.len()
    );
    // Ensure the sizeof(struct S) and 42 operands are direct ConstInt (not Load from alloca).
    for idx in [3, 4] {
        let arg = asms[idx].args[0];
        let is_const = f.blocks.iter().any(|(_, b)| {
            b.insts
                .iter()
                .any(|n| n.result == arg && matches!(n.inst, Inst::ConstInt { .. }))
        });
        assert!(is_const, "asm[{idx}] operand must be direct ConstInt\n{m}");
    }
}

#[test]
fn test_v2_3a4_07_asm_goto_label_constraints_lower() {
    let src = r#"
int g1(int x) {
    __asm__ __volatile__ goto("test %0, %0; jnz %l[t_yes]" : : "r"(x) : "cc" : t_yes);
    return 0;
t_yes:
    return 1;
}

int g2(int x) {
    __asm__ __volatile__ goto(
        "test %0, %0; jnz %l[t_yes]; jmp %l[efault]"
        :
        : "r"(x)
        : "cc"
        : t_yes, efault
    );
    return 0;
t_yes:
    return 1;
efault:
    return -1;
}
"#;
    let m = lower_src("test-3a4-07", "asmgoto.c", src, CStandard::Gnu11);
    for (fname, expected_constraints) in [("g1", "r,!i,~{cc}"), ("g2", "r,!i,!i,~{cc}")] {
        let f = find_func(&m, fname);
        let callbr = f
            .blocks
            .iter()
            .find_map(|(_, b)| match &b.term {
                Term::CallBr { asm, indirect, .. } => Some((asm, indirect)),
                _ => None,
            })
            .expect("expected Term::CallBr");
        assert_eq!(
            callbr.0.constraints, expected_constraints,
            "function `{fname}` asm goto constraints mismatch"
        );
        let bang_i = callbr
            .0
            .constraints
            .split(',')
            .filter(|c| *c == "!i")
            .count();
        assert_eq!(bang_i, callbr.1.len());
    }
}

#[test]
fn test_v2_3a4_08_asm_g_constraint_lower() {
    let src = r#"
int cmp_g(int a, int b) {
    int r;
    __asm__ __volatile__("cmp %1,%2; sbb %0,%0;" : "=r"(r) : "g"(a), "r"(b) : "cc");
    return r;
}

int multi_g(int a, int b, int c) {
    int r = a;
    __asm__("/* %1 %2 %3 */" : "+r"(r) : "g"(a), "g"(b), "g"(c));
    return r;
}

int out_g(int a) {
    int r;
    __asm__("mov %1, %0" : "=g"(r) : "g"(a));
    return r;
}
"#;
    let m = lower_src("test-3a4-08", "asmg.c", src, CStandard::Gnu11);
    let get_constraints = |fname: &str| -> String {
        let f = find_func(&m, fname);
        f.blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .find_map(|n| match &n.inst {
                Inst::InlineAsm(p) => Some(p.constraints.clone()),
                _ => None,
            })
            .expect("expected InlineAsm")
    };
    let c1 = get_constraints("cmp_g");
    assert_eq!(c1, "=r,imr,r,~{cc}", "cmp_g constraints: {c1}");
    let c2 = get_constraints("multi_g");
    assert_eq!(c2, "=r,imr,imr,imr,0", "multi_g constraints: {c2}");
    let c3 = get_constraints("out_g");
    assert_eq!(c3, "=*imr,imr", "out_g constraints: {c3}");
}

#[test]
fn test_v2_3a4_13_local_static_self_ref_init_lower() {
    let src = r#"
struct node { struct node **next; struct node **prev; };
void *live_self_ref(void) {
    static struct node na = { .next = &na.next, .prev = &na.next };
    return na.next;
}
void *dead_self_ref(int k) {
    switch (k) {
        static struct node nb = { .next = &nb.next, .prev = &nb.next };
    case 0:
        return nb.next;
    default:
        return 0;
    }
}
"#;
    let m = lower_src("test-3a4-13", "selfref.c", src, CStandard::Gnu11);
    for prefix in ["live_self_ref.na.", "dead_self_ref.nb."] {
        let (gid, g) = m
            .globals()
            .iter()
            .find(|(_, g)| g.name.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing static local global `{prefix}*`\n{m}"));
        let gid = utiny_ir::ssa::GlobalId(gid);
        match &g.init {
            GlobalInit::Aggregate(items) => {
                assert_eq!(items.len(), 2, "expected 2 fields in {prefix}: {items:?}");
                for item in items {
                    let is_self = matches!(
                        item,
                        GlobalInit::SymbolAddr(utiny_ir::ssa::SymbolRef::Global(target))
                        | GlobalInit::SymbolOffset {
                            sym: utiny_ir::ssa::SymbolRef::Global(target),
                            ..
                        } if *target == gid
                    );
                    assert!(
                        is_self,
                        "expected self-referential GlobalId({gid:?}) in {prefix}, got {item:?}"
                    );
                }
            }
            other => panic!("expected Aggregate init for {prefix}, got {other:?}"),
        }
    }
}

#[test]
fn test_v2_3a4_14_nonzero_int_to_ptr_global_init_lower() {
    let src = r#"
struct ptrs {
    void *a;
    void *b;
    int *c;
};
struct ptrs g_struct = {
    .a = ((void *)0x300 + 0xdead000000000000ULL),
    .b = (void *)0xdead000000000100ULL,
    .c = ((int *)0x100 + 2),
};
void *g_top_a = ((void *)0x300 + 0xdead000000000000ULL);
void *g_top_b = (void *)0xdead000000000100ULL;
int *g_top_c = ((int *)0x100 + 2);
"#;
    let m = lower_src("test-3a4-14", "inttoptr.c", src, CStandard::Gnu11);
    let check_ptr = |name: &str, expected: u128| {
        let (_, g) = m
            .globals()
            .iter()
            .find(|(_, g)| g.name == name)
            .unwrap_or_else(|| panic!("missing global `{name}`\n{m}"));
        assert_eq!(
            g.init,
            GlobalInit::Int {
                ty: utiny_ir::ssa::SsaTypeTable::PTR,
                value: expected,
            },
            "global `{name}` mismatch"
        );
    };
    check_ptr("g_top_a", 0xdead000000000300);
    check_ptr("g_top_b", 0xdead000000000100);
    check_ptr("g_top_c", 0x108);

    let (_, gs) = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "g_struct")
        .expect("missing g_struct");
    match &gs.init {
        GlobalInit::Aggregate(items) => {
            assert_eq!(
                items,
                &vec![
                    GlobalInit::Int {
                        ty: utiny_ir::ssa::SsaTypeTable::PTR,
                        value: 0xdead000000000300,
                    },
                    GlobalInit::Int {
                        ty: utiny_ir::ssa::SsaTypeTable::PTR,
                        value: 0xdead000000000100,
                    },
                    GlobalInit::Int {
                        ty: utiny_ir::ssa::SsaTypeTable::PTR,
                        value: 0x108,
                    },
                ]
            );
        }
        other => panic!("expected Aggregate for g_struct, got {other:?}"),
    }
}

#[test]
fn test_v2_3a4_15_mixed_mem_and_multi_alt_asm_outputs_lower() {
    let src = r#"
long save_fl(void) {
    long v;
    __asm__ __volatile__("pushfq; popq %0" : "=rm"(v));
    return v;
}
long rw_rm(long a) {
    long v = a;
    __asm__ __volatile__("addq $7, %0" : "+rm"(v));
    return v;
}
unsigned char out_qm(void) {
    unsigned char v;
    __asm__ __volatile__("movb $0x5a, %0" : "=qm"(v));
    return v;
}
long ec_rm(void) {
    long v;
    __asm__ __volatile__("movq $42, %0" : "=&rm"(v));
    return v;
}
long rw_ec_rm(long a) {
    long v = a;
    __asm__ __volatile__("addq $5, %0" : "+&rm"(v));
    return v;
}
long out_g(long a) {
    long v;
    __asm__ __volatile__("movq %1, %0" : "=g"(v) : "g"(a));
    return v;
}
long tie_rm(long a) {
    long v;
    __asm__ __volatile__("addq $11, %0" : "=rm"(v) : "0"(a));
    return v;
}
long multi_alt(long a) {
    long v;
    __asm__ __volatile__("movq %1, %0" : "=r,m"(v) : "r,r"(a));
    return v;
}
int ccg_flag(int a, int b) {
    int c;
    __asm__("cmp %2, %1" : "=@ccg"(c) : "r"(a), "r"(b));
    return c;
}
"#;
    let m = lower_src("test-3a4-15", "asm_rm.c", src, CStandard::Gnu11);
    let get_asm = |fname: &str| {
        let f = find_func(&m, fname);
        f.blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .find_map(|n| match &n.inst {
                Inst::InlineAsm(p) => Some(p.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected InlineAsm in {fname}"))
    };

    let p_save = get_asm("save_fl");
    assert_eq!(p_save.constraints, "=*rm", "save_fl: {p_save:?}");
    assert_eq!(p_save.arg_types, vec![utiny_ir::ssa::SsaTypeTable::PTR]);
    assert_eq!(
        p_save.arg_elem_types,
        vec![Some(utiny_ir::ssa::SsaTypeTable::I64)]
    );

    let p_rw = get_asm("rw_rm");
    assert_eq!(p_rw.constraints, "=*rm,0", "rw_rm: {p_rw:?}");
    assert_eq!(
        p_rw.arg_types,
        vec![
            utiny_ir::ssa::SsaTypeTable::PTR,
            utiny_ir::ssa::SsaTypeTable::I64
        ]
    );
    assert_eq!(
        p_rw.arg_elem_types,
        vec![Some(utiny_ir::ssa::SsaTypeTable::I64), None]
    );

    let p_qm = get_asm("out_qm");
    assert_eq!(p_qm.constraints, "=*qm", "out_qm: {p_qm:?}");
    assert_eq!(
        p_qm.arg_elem_types,
        vec![Some(utiny_ir::ssa::SsaTypeTable::I8)]
    );

    let p_ec = get_asm("ec_rm");
    assert_eq!(p_ec.constraints, "=*&rm", "ec_rm: {p_ec:?}");
    assert_eq!(p_ec.arg_types, vec![utiny_ir::ssa::SsaTypeTable::PTR]);

    let p_rwec = get_asm("rw_ec_rm");
    assert_eq!(p_rwec.constraints, "=*&rm,0", "rw_ec_rm: {p_rwec:?}");
    assert_eq!(
        p_rwec.arg_types,
        vec![
            utiny_ir::ssa::SsaTypeTable::PTR,
            utiny_ir::ssa::SsaTypeTable::I64
        ]
    );

    let p_g = get_asm("out_g");
    assert_eq!(p_g.constraints, "=*imr,imr", "out_g: {p_g:?}");
    assert_eq!(
        p_g.arg_types,
        vec![
            utiny_ir::ssa::SsaTypeTable::PTR,
            utiny_ir::ssa::SsaTypeTable::I64
        ]
    );
    assert_eq!(
        p_g.arg_elem_types,
        vec![Some(utiny_ir::ssa::SsaTypeTable::I64), None]
    );

    let p_tie = get_asm("tie_rm");
    assert_eq!(p_tie.constraints, "=*rm,0", "tie_rm: {p_tie:?}");
    assert_eq!(
        p_tie.arg_types,
        vec![
            utiny_ir::ssa::SsaTypeTable::PTR,
            utiny_ir::ssa::SsaTypeTable::I64
        ]
    );

    let p_alt = get_asm("multi_alt");
    assert_eq!(p_alt.constraints, "=*r|m,r|r", "multi_alt: {p_alt:?}");
    assert_eq!(
        p_alt.arg_types,
        vec![
            utiny_ir::ssa::SsaTypeTable::PTR,
            utiny_ir::ssa::SsaTypeTable::I64
        ]
    );

    let p_ccg = get_asm("ccg_flag");
    assert_eq!(p_ccg.constraints, "={@ccg},r,r", "ccg_flag: {p_ccg:?}");
}

#[test]
fn test_v2_3a4_16_chained_global_designator_nested_union_lower() {
    let src = r#"
struct ctl_table {
    const char *procname;
    int mode;
};
struct rcu_head {
    void *next;
    void (*func)(struct rcu_head *head);
};
struct ctl_table_root;
struct ctl_table_set;
struct ctl_table_header {
    union {
        struct {
            struct ctl_table *ctl_table;
            int ctl_table_size;
            int used;
            int count;
            int nreg;
        };
        struct rcu_head rcu;
    };
    void *unregistering;
    struct ctl_table *ctl_table_arg;
    struct ctl_table_root *root;
    struct ctl_table_set *set;
};
struct ctl_dir {
    struct ctl_table_header header;
};
struct ctl_table_set {
    struct ctl_dir dir;
};
struct ctl_table_root {
    struct ctl_table_set default_set;
};
static struct ctl_table root_table[] = {
    { .procname = "", .mode = 0555 },
    { },
};
static struct ctl_table_root sysctl_table_root = {
    .default_set.dir.header = {
        {{
            .count = 1,
            .nreg = 1,
            .ctl_table = root_table,
        }},
        .ctl_table_arg = root_table,
        .root = &sysctl_table_root,
        .set = &sysctl_table_root.default_set,
    },
};
struct ctl_table_header direct_anon = {
    .count = 3,
    .nreg = 4,
    .ctl_table = root_table,
    .root = &sysctl_table_root,
};
struct inner_u {
    union {
        int x;
        long y;
    } u;
    void *p;
};
struct outer_u {
    struct inner_u a;
};
int g_target = 99;
struct outer_u g_chained = {
    .a.u.x = 1,
    .a.p = &g_target,
};
struct ctl_table_root *get_root(void) { return &sysctl_table_root; }
"#;
    // lower_src invokes verify_ssa and panics on any E-SSA-GLOBAL mismatch.
    let m = lower_src("test-3a4-16", "sysctl_desig.c", src, CStandard::Gnu11);
    assert!(
        m.globals()
            .iter()
            .any(|(_, g)| g.name == "sysctl_table_root"),
        "missing sysctl_table_root"
    );
    assert!(
        m.globals().iter().any(|(_, g)| g.name == "direct_anon"),
        "missing direct_anon"
    );
    assert!(
        m.globals().iter().any(|(_, g)| g.name == "g_chained"),
        "missing g_chained"
    );
}

#[test]
fn test_v2_3a4_19_global_register_var_lowering() {
    let src = r#"
register unsigned long current_stack_pointer asm("rsp");
unsigned long read_sp(void) {
    return current_stack_pointer;
}
void write_sp(unsigned long v) {
    current_stack_pointer = v;
}
void touch_sp(void) {
    asm volatile("nop" : "+r"(current_stack_pointer));
}
void touch_sp_g(void) {
    asm volatile("nop" : "+g"(current_stack_pointer));
}
"#;
    let m = lower_src("test-3a4-19", "global_reg.c", src, CStandard::Gnu11);
    assert!(
        m.globals()
            .iter()
            .all(|(_, g)| g.name != "rsp" && g.name != "current_stack_pointer"),
        "file-scope global register var must not emit GlobalData: {}",
        dump_ssa_module(m.data())
    );

    let read_fn = m
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name == "read_sp")
        .expect("read_sp");
    let read_asms: Vec<_> = read_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(
        read_asms
            .iter()
            .any(|p| p.constraints == "={rsp}" && !p.side_effects && p.args.is_empty()),
        "read_sp must lower to InlineAsm(constraints=\"={{rsp}}\", side_effects=false), got {read_asms:#?}"
    );

    let write_fn = m
        .functions()
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.name == "write_sp")
        .expect("write_sp");
    let write_asms: Vec<_> = write_fn
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(
        write_asms
            .iter()
            .any(|p| p.constraints == "{rsp}" && p.side_effects && p.args.len() == 1),
        "write_sp must lower to InlineAsm(constraints=\"{{rsp}}\", side_effects=true), got {write_asms:#?}"
    );

    for fname in ["touch_sp", "touch_sp_g"] {
        let f = m
            .functions()
            .iter()
            .map(|(_, f)| f)
            .find(|f| f.name == fname)
            .expect(fname);
        let asms: Vec<_> = f
            .blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .filter_map(|n| match &n.inst {
                Inst::InlineAsm(p) => Some(p),
                _ => None,
            })
            .collect();
        assert!(
            asms.iter()
                .any(|p| p.constraints == "={rsp}" && p.args.is_empty() && !p.side_effects),
            "{fname} must read %rsp via InlineAsm before tied asm, got {asms:#?}"
        );
        assert!(
            asms.iter().any(|p| {
                p.template.contains("nop")
                    && (p.constraints == "={rsp},0" || p.constraints == "={rsp},{rsp}")
                    && p.args.len() == 1
                    && !p.constraints.contains("=*")
            }),
            "{fname} must lower +r/+g global reg asm to tied register output/input (not indirect memory), got {asms:#?}"
        );
    }
}

#[test]
fn test_v2_3a4_21_demand_driven_inline_lowering() {
    let src = r#"
extern int never_defined_sym;
static inline void unused_inline(void) {
    static void * __attribute__((__used__)) ref = (void *)&never_defined_sym;
    (void)ref;
}
extern __inline__ __attribute__((__gnu_inline__)) void unused_gnu_inline(void) {
    static void * __attribute__((__used__)) ref = (void *)&never_defined_sym;
    (void)ref;
}
extern int defined_sym;
static inline void helper_b(void) {
    static void * __attribute__((__used__)) ref = (void *)&defined_sym;
    (void)ref;
}
static inline void helper_a(void) {
    helper_b();
}
static inline void init_inline(void) {}
void (*fp)(void) = &init_inline;
static inline void alias_inline(void) {}
void alias_pub(void) __attribute__((alias("alias_inline")));
static inline void asm_inline(void) {}
asm(".quad asm_inline\n");
int entry(void) {
    helper_a();
    return defined_sym;
}
"#;
    let m = lower_src("test-3a4-21", "demand_inline.c", src, CStandard::Gnu11);
    let func_names: Vec<&str> = m.functions().iter().map(|(_, f)| f.name.as_str()).collect();
    assert!(
        !func_names.contains(&"unused_inline"),
        "unused static inline must not be lowered, got {func_names:?}"
    );
    assert!(
        !func_names.contains(&"unused_gnu_inline"),
        "unused extern gnu_inline must not be lowered, got {func_names:?}"
    );
    for required in [
        "helper_a",
        "helper_b",
        "init_inline",
        "alias_inline",
        "asm_inline",
        "entry",
    ] {
        let f = m
            .functions()
            .iter()
            .map(|(_, f)| f)
            .find(|f| f.name == required)
            .unwrap_or_else(|| panic!("expected {required} in {func_names:?}"));
        assert!(!f.is_declaration, "{required} must be lowered with a body");
    }
    if let Some((never_raw, _)) = m
        .globals()
        .iter()
        .find(|(_, g)| g.name == "never_defined_sym")
    {
        let never_ref = utiny_ir::ssa::SymbolRef::Global(utiny_ir::ssa::GlobalId(never_raw));
        assert!(
            !m.used_symbols().contains(&never_ref),
            "never_defined_sym must not be in used_symbols"
        );
        for (_, g) in m.globals().iter() {
            assert_ne!(
                g.init,
                GlobalInit::SymbolAddr(never_ref),
                "global `{}` must not reference never_defined_sym",
                g.name
            );
        }
        for (_, f) in m.functions().iter() {
            for (_, b) in f.blocks.iter() {
                for n in &b.insts {
                    if let Inst::ConstAddr { sym } = n.inst {
                        assert_ne!(
                            sym, never_ref,
                            "func `{}` must not reference never_defined_sym",
                            f.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn test_v2_3a4_23_return_and_frame_address_builtins_lower() {
    let src = r#"
void *get_ret(void) {
    return __builtin_return_address(0);
}
void *get_frame(void) {
    return __builtin_frame_address(0);
}
void *get_extracted(void) {
    return __builtin_extract_return_addr(__builtin_return_address(0));
}
unsigned long dyn_obj_max(const void *p) {
    return __builtin_dynamic_object_size(p, 0);
}
unsigned long dyn_obj_zero(const void *p) {
    return __builtin_dynamic_object_size(p, 2);
}
void *call_memchr(const void *p, int c, unsigned long n) {
    return __builtin_memchr(p, c, n);
}
char *call_str_ops(char *dst, const char *src, unsigned long n) {
    __builtin_strcpy(dst, src);
    __builtin_strncpy(dst, src, n);
    __builtin_strcat(dst, src);
    return __builtin_strncat(dst, src, n);
}
void *call_alloca_uninit(unsigned long n) {
    return __builtin_alloca_uninitialized(n);
}
"#;
    let m = lower_src("test-3a4-23", "builtins_b23.c", src, CStandard::Gnu11);
    let funcs = m.functions();
    let find_fn = |name: &str| {
        funcs
            .iter()
            .map(|(_, f)| f)
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("missing function {name}"))
    };
    let callee_name = |callee: utiny_ir::ssa::FuncId| -> &str {
        funcs.get(callee.0).expect("callee exists").name.as_str()
    };

    for (fn_name, expected_intr) in [
        ("get_ret", "llvm.returnaddress"),
        ("get_frame", "llvm.frameaddress.p0"),
        ("get_extracted", "llvm.returnaddress"),
    ] {
        let f = find_fn(fn_name);
        let mut saw_call = false;
        for (_, b) in f.blocks.iter() {
            for n in &b.insts {
                assert!(
                    !matches!(n.inst, Inst::CallIndirect { .. }),
                    "{fn_name} must not emit CallIndirect: {:?}",
                    n.inst
                );
                assert!(
                    !matches!(n.inst, Inst::IntToPtr { .. }),
                    "{fn_name} must not emit IntToPtr: {:?}",
                    n.inst
                );
                if let Inst::Call { callee, args } = &n.inst {
                    if callee_name(*callee) == expected_intr {
                        assert_eq!(args.len(), 1, "{expected_intr} expects 1 arg");
                        let arg_is_zero = b.insts.iter().any(|an| {
                            an.result == args[0]
                                && matches!(
                                    an.inst,
                                    Inst::ConstInt {
                                        ty: utiny_ir::ssa::SsaTypeTable::I32,
                                        value: 0
                                    }
                                )
                        });
                        assert!(
                            arg_is_zero,
                            "{expected_intr} in {fn_name} must pass i32 0, got {:?}",
                            b.insts
                        );
                        saw_call = true;
                    }
                }
            }
        }
        assert!(
            saw_call,
            "expected Inst::Call to {expected_intr} in {fn_name}"
        );
    }

    let check_const_ret = |fn_name: &str, expected: u128| {
        let f = find_fn(fn_name);
        let saw_const = f.blocks.iter().any(|(_, b)| {
            b.insts
                .iter()
                .any(|n| matches!(n.inst, Inst::ConstInt { value, .. } if value == expected))
        });
        assert!(
            saw_const,
            "expected ConstInt {expected} in {fn_name}: {:?}",
            dump_ssa_module(m.data())
        );
    };
    check_const_ret("dyn_obj_max", u128::from(u64::MAX));
    check_const_ret("dyn_obj_zero", 0);

    let memchr_fn = find_fn("call_memchr");
    assert!(
        memchr_fn.blocks.iter().any(|(_, b)| b.insts.iter().any(|n| {
            matches!(&n.inst, Inst::Call { callee, args } if callee_name(*callee) == "memchr" && args.len() == 3)
        })),
        "expected Call to memchr"
    );

    let str_fn = find_fn("call_str_ops");
    for sym in ["strcpy", "strncpy", "strcat", "strncat"] {
        assert!(
            str_fn.blocks.iter().any(|(_, b)| b.insts.iter().any(|n| {
                matches!(&n.inst, Inst::Call { callee, .. } if callee_name(*callee) == sym)
            })),
            "expected Call to {sym} in call_str_ops"
        );
    }

    let alloca_fn = find_fn("call_alloca_uninit");
    assert!(
        alloca_fn.blocks.iter().any(|(_, b)| b
            .insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Alloca { .. }))),
        "expected Inst::Alloca in call_alloca_uninit"
    );
}

#[test]
fn test_v2_3a4_24_pragma_and_attr_visibility_lowering() {
    let src = r#"
#pragma GCC visibility push(hidden)
extern int ext_var;
int def_var = 42;
static int stat_var = 7;
extern int ext_fn(int);
int def_fn(int x) {
    return ext_fn(x) + ext_var + def_var + stat_var;
}
int aliased_fn(int) __attribute__((alias("def_fn")));
__attribute__((visibility("protected"))) int prot_var = 3;
__attribute__((visibility("default"))) extern int exp_ext_var;
int read_exp(void) {
    return exp_ext_var;
}
#pragma GCC visibility pop
"#;
    let m = lower_src("test-3a4-24", "vis_b24.c", src, CStandard::Gnu11);
    let global_vis = |name: &str| {
        let (id, _) = m
            .globals()
            .iter()
            .find(|(_, g)| g.name == name)
            .unwrap_or_else(|| panic!("missing global {name}"));
        m.symbol_visibility(SymbolRef::Global(utiny_ir::ssa::GlobalId(id)))
    };
    let func_vis = |name: &str| {
        let (id, _) = m
            .functions()
            .iter()
            .find(|(_, f)| f.name == name)
            .unwrap_or_else(|| panic!("missing func {name}"));
        m.symbol_visibility(SymbolRef::Func(utiny_ir::ssa::FuncId(id)))
    };
    assert_eq!(global_vis("ext_var"), SymbolVisibility::Hidden);
    assert_eq!(global_vis("def_var"), SymbolVisibility::Hidden);
    assert_eq!(global_vis("stat_var"), SymbolVisibility::Default);
    assert_eq!(global_vis("prot_var"), SymbolVisibility::Protected);
    assert_eq!(global_vis("exp_ext_var"), SymbolVisibility::Default);
    assert_eq!(func_vis("ext_fn"), SymbolVisibility::Hidden);
    assert_eq!(func_vis("def_fn"), SymbolVisibility::Hidden);
    assert_eq!(m.alias_visibility("aliased_fn"), SymbolVisibility::Hidden);
}

#[test]
fn test_v2_3a4_25_ptr_to_int_global_init_and_fam_struct_init() {
    // TEST-V2-3A4-25: ptr-to-int constant global initializers (plain, struct, byte-buffer fallback,
    // pointer-from-int-arith) and GNU flexible array member static global initializers.
    let src = r#"
extern char __brk_base[];
extern char __end_init_task[];
extern unsigned long init_stack[2048];

unsigned long brk = (unsigned long)__brk_base;

struct task_plain {
    unsigned long sp;
    unsigned long top;
};
struct task_plain plain_t = {
    .sp = (unsigned long)&__end_init_task - 168,
    .top = (unsigned long)&init_stack + sizeof(init_stack),
};

struct task_bf {
    unsigned int flag : 1;
    unsigned long sp;
    unsigned long top;
};
struct task_bf bf_t = {
    .flag = 1,
    .sp = (unsigned long)&__end_init_task - 168,
    .top = (unsigned long)&init_stack + sizeof(init_stack),
};

void *p = (void *)((unsigned long)&__end_init_task - 16);

struct upid {
    int nr;
    void *ns;
};
struct pid {
    int cnt;
    struct upid numbers[];
};
struct pid pid_inst = {
    .cnt = 1,
    .numbers = {
        { .nr = 0, .ns = &brk },
    },
};

struct mm_bf {
    unsigned int locked : 1;
    unsigned long cpu_bitmap[];
};
struct mm_bf mm_inst = {
    .locked = 1,
    .cpu_bitmap = { [0 ... 0] = 0UL },
};
"#;
    let t = target();
    let m = lower_src_for_target("test-3a4-25", "b25.c", src, CStandard::Gnu11, t);
    let global_id = |name: &str| {
        m.globals()
            .iter()
            .find(|(_, g)| g.name == name)
            .map(|(id, _)| utiny_ir::ssa::GlobalId(id))
            .unwrap_or_else(|| panic!("missing global {name}"))
    };
    let brk_id = global_id("brk");
    let brk_base_id = global_id("__brk_base");
    let end_task_id = global_id("__end_init_task");
    let init_stack_id = global_id("init_stack");

    assert_eq!(
        find_global(&m, "brk").init,
        GlobalInit::SymbolAddr(SymbolRef::Global(brk_base_id)),
        "brk = (unsigned long)__brk_base must lower to SymbolAddr"
    );

    let plain_t = find_global(&m, "plain_t");
    let GlobalInit::Aggregate(plain_items) = &plain_t.init else {
        panic!("expected Aggregate for plain_t, got {:?}", plain_t.init);
    };
    assert_eq!(
        plain_items.first(),
        Some(&GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(end_task_id),
            offset: -168,
        }),
        "plain_t.sp must preserve SymbolOffset -168"
    );
    assert_eq!(
        plain_items.get(1),
        Some(&GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(init_stack_id),
            offset: 16384,
        }),
        "plain_t.top must preserve SymbolOffset 16384"
    );

    let bf_t = find_global(&m, "bf_t");
    let GlobalInit::Aggregate(bf_items) = &bf_t.init else {
        panic!("expected Aggregate for bf_t, got {:?}", bf_t.init);
    };
    assert!(
        bf_items.contains(&GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(end_task_id),
            offset: -168,
        }),
        "bf_t (byte-buffer fallback) must preserve SymbolOffset -168, got {bf_items:?}"
    );
    assert!(
        bf_items.contains(&GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(init_stack_id),
            offset: 16384,
        }),
        "bf_t (byte-buffer fallback) must preserve SymbolOffset 16384, got {bf_items:?}"
    );

    assert_eq!(
        find_global(&m, "p").init,
        GlobalInit::SymbolOffset {
            sym: SymbolRef::Global(end_task_id),
            offset: -16,
        },
        "p = (void *)((unsigned long)&__end_init_task - 16) must lower to SymbolOffset -16"
    );

    let pid_inst = find_global(&m, "pid_inst");
    assert_eq!(
        m.types().size_of(&t, pid_inst.ty),
        Some(24),
        "pid_inst must have SSA size 24 (8 + 16), got {:?} (ty={:?})",
        m.types().size_of(&t, pid_inst.ty),
        m.types().get(pid_inst.ty)
    );
    fn contains_sym_addr(init: &GlobalInit, target: SymbolRef) -> bool {
        match init {
            GlobalInit::SymbolAddr(s) => *s == target,
            GlobalInit::Aggregate(items) => items.iter().any(|it| contains_sym_addr(it, target)),
            _ => false,
        }
    }
    assert!(
        contains_sym_addr(&pid_inst.init, SymbolRef::Global(brk_id)),
        "pid_inst must preserve &brk SymbolAddr, got {:?}",
        pid_inst.init
    );

    let mm_inst = find_global(&m, "mm_inst");
    assert_eq!(
        m.types().size_of(&t, mm_inst.ty),
        Some(16),
        "mm_inst (bitfield + 1-element FAM) must have SSA size 16 (8 + 8), got {:?}",
        m.types().size_of(&t, mm_inst.ty)
    );
}

#[test]
fn test_v2_3a4_26_runtime_offsetof_and_compound_literal_global_init() {
    // TEST-V2-3A4-26:
    // - B26a: runtime __builtin_offsetof(T, member[idx]...) must emit Mul + Add, never 0,
    //   while constant __builtin_offsetof still folds to a constant.
    // - B26b: aggregate globals initialized by compound literals preserve field values and
    //   function/pointer relocations (both structured and byte-buffer fallback paths),
    //   while pointer-to-compound-literal stays SymbolAddr to the interned global.
    let src = r#"
struct hlist_node { void *next, *pprev; };
struct task { long pad[4]; struct hlist_node pid_links[4]; };
struct inner { short x; int arr[3]; };
struct outer { int a; struct inner items[4]; };

unsigned long off_fn(int type) {
    return __builtin_offsetof(struct task, pid_links[(type)]);
}

unsigned long nested_off(int i, int j) {
    return __builtin_offsetof(struct outer, items[i].arr[j]);
}

unsigned long const_off(void) {
    return __builtin_offsetof(struct task, pid_links[2]);
}

static void cb(void *p) { (void)p; }
struct work { int flags; void (*func)(void *); };
struct work g_work = (struct work){ .flags = 7, .func = cb };

struct bwork { unsigned a:3; void (*func)(void *); };
struct bwork g_bwork = (struct bwork){ .a = 5, .func = cb };

struct outer_bw { unsigned tag:2; struct work w; };
struct outer_bw g_outer_bw = { .tag = 3, .w = (struct work){ .flags = 11, .func = cb } };

int *p_cl = (int[]){ 1, 2 };
"#;
    let m = lower_src("test-3a4-26", "b26.c", src, CStandard::Gnu11);

    let is_const_val = |f: &utiny_ir::ssa::SsaFunction, vid: utiny_ir::ssa::ValueId, k: u128| {
        f.blocks
            .iter()
            .flat_map(|(_, bb)| bb.insts.iter())
            .any(|c| {
                c.result == vid && matches!(c.inst, Inst::ConstInt { value, .. } if value == k)
            })
    };
    let has_binop_with_const = |f: &utiny_ir::ssa::SsaFunction, op: BinOp, k: u128| {
        f.blocks.iter().any(|(_, bb)| {
            bb.insts.iter().any(|node| {
                if let Inst::BinOp { op: iop, lhs, rhs } = node.inst {
                    iop == op && (is_const_val(f, lhs, k) || is_const_val(f, rhs, k))
                } else {
                    false
                }
            })
        })
    };

    let off_fn = find_func(&m, "off_fn");
    assert!(
        has_binop_with_const(off_fn, BinOp::Mul, 16)
            && has_binop_with_const(off_fn, BinOp::Add, 32),
        "off_fn must emit runtime Mul by 16 and Add by 32, got:\n{off_fn:?}"
    );

    let nested_fn = find_func(&m, "nested_off");
    assert!(
        has_binop_with_const(nested_fn, BinOp::Mul, 16)
            && has_binop_with_const(nested_fn, BinOp::Mul, 4)
            && has_binop_with_const(nested_fn, BinOp::Add, 8),
        "nested_off must emit Mul 16, Mul 4, and Add 8, got:\n{nested_fn:?}"
    );

    let const_fn = find_func(&m, "const_off");
    let const_has_64 = const_fn.blocks.iter().any(|(_, bb)| {
        matches!(
            bb.term,
            Term::Ret(Some(vid)) if is_const_val(const_fn, vid, 64)
        )
    });
    assert!(
        const_has_64 && !has_binop_with_const(const_fn, BinOp::Mul, 16),
        "const_off must fold to constant 64, got:\n{const_fn:?}"
    );

    let cb_id = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "cb")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("missing static func cb");

    let g_work = find_global(&m, "g_work");
    let GlobalInit::Aggregate(w_items) = &g_work.init else {
        panic!("expected Aggregate for g_work, got {:?}", g_work.init);
    };
    assert!(
        matches!(w_items.first(), Some(GlobalInit::Int { value: 7, .. })),
        "g_work.flags must be 7, got {w_items:?}"
    );
    assert_eq!(
        w_items.get(1),
        Some(&GlobalInit::SymbolAddr(SymbolRef::Func(cb_id))),
        "g_work.func must be SymbolAddr(Func(cb)), got {w_items:?}"
    );

    let g_bwork = find_global(&m, "g_bwork");
    let GlobalInit::Aggregate(bw_items) = &g_bwork.init else {
        panic!("expected Aggregate for g_bwork, got {:?}", g_bwork.init);
    };
    assert!(
        matches!(bw_items.first(), Some(GlobalInit::Bytes(b)) if b.first() == Some(&5)),
        "g_bwork.a must encode 5 in leading byte, got {bw_items:?}"
    );
    assert!(
        bw_items.contains(&GlobalInit::SymbolAddr(SymbolRef::Func(cb_id))),
        "g_bwork.func must be SymbolAddr(Func(cb)), got {bw_items:?}"
    );

    let g_outer_bw = find_global(&m, "g_outer_bw");
    let GlobalInit::Aggregate(obw_items) = &g_outer_bw.init else {
        panic!(
            "expected Aggregate for g_outer_bw, got {:?}",
            g_outer_bw.init
        );
    };
    assert!(
        obw_items.contains(&GlobalInit::SymbolAddr(SymbolRef::Func(cb_id))),
        "g_outer_bw.w.func must be SymbolAddr(Func(cb)), got {obw_items:?}"
    );
    assert!(
        matches!(obw_items.first(), Some(GlobalInit::Bytes(b)) if b.first() == Some(&3) && b.get(8) == Some(&11)),
        "g_outer_bw must encode tag=3 at offset 0 and w.flags=11 at offset 8, got {obw_items:?}"
    );

    let p_cl = find_global(&m, "p_cl");
    assert!(
        matches!(p_cl.init, GlobalInit::SymbolAddr(SymbolRef::Global(_))),
        "p_cl must remain SymbolAddr to interned compound-literal array, got {:?}",
        p_cl.init
    );
}

#[test]
fn test_v2_3a4_27_wider_tied_asm_input_preserves_full_width() {
    use utiny_ir::ssa::SsaTypeTable;

    let src = r#"
int tied_ptr_to_int(void *ptr, unsigned long val) {
    int ret;
    asm volatile("mov %1, %0" : "=c"(ret) : "0"(ptr), "a"(val));
    return ret;
}
int tied_u64_to_i32(unsigned long x) {
    int ret;
    asm volatile("nop" : "=a"(ret) : "0"(x));
    return ret;
}
"#;
    let m = lower_src("test-3a4-27", "tied_asm.c", src, CStandard::Gnu11);

    let f_ptr = find_func(&m, "tied_ptr_to_int");
    let (asm_ptr_res, asm_ptr_payload) = f_ptr
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some((n.result, p)),
            _ => None,
        })
        .expect("expected InlineAsm in tied_ptr_to_int");
    assert_eq!(
        asm_ptr_payload.arg_types[0],
        SsaTypeTable::PTR,
        "tied_ptr_to_int must pass full PTR operand, got {:?}\n{m}",
        asm_ptr_payload.arg_types
    );
    assert_eq!(
        f_ptr.values.get(asm_ptr_res.0).map(|d| d.ty),
        Some(SsaTypeTable::PTR),
        "tied_ptr_to_int InlineAsm result slot must widen to PTR\n{m}"
    );
    let ptr_to_int_res = f_ptr
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match n.inst {
            Inst::PtrToInt { val, to } if val == asm_ptr_res && to == SsaTypeTable::I64 => {
                Some(n.result)
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("tied_ptr_to_int must emit PtrToInt(asm_res -> i64) before storing to ret\n{m}")
        });
    let ptr_trunc_res = f_ptr
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match n.inst {
            Inst::Trunc { val, to } if val == ptr_to_int_res && to == SsaTypeTable::I32 => {
                Some(n.result)
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("tied_ptr_to_int must emit Trunc(i64 -> i32) before storing to ret\n{m}")
        });
    assert!(
        any_inst(
            f_ptr,
            |i| matches!(i, Inst::Store { val, .. } if *val == ptr_trunc_res)
        ),
        "tied_ptr_to_int must store truncated i32 into ret\n{m}"
    );

    let f_u64 = find_func(&m, "tied_u64_to_i32");
    let (asm_u64_res, asm_u64_payload) = f_u64
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some((n.result, p)),
            _ => None,
        })
        .expect("expected InlineAsm in tied_u64_to_i32");
    assert_eq!(
        asm_u64_payload.arg_types[0],
        SsaTypeTable::I64,
        "tied_u64_to_i32 must pass full I64 operand, got {:?}\n{m}",
        asm_u64_payload.arg_types
    );
    assert_eq!(
        f_u64.values.get(asm_u64_res.0).map(|d| d.ty),
        Some(SsaTypeTable::I64),
        "tied_u64_to_i32 InlineAsm result slot must widen to I64\n{m}"
    );
    let u64_trunc_res = f_u64
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match n.inst {
            Inst::Trunc { val, to } if val == asm_u64_res && to == SsaTypeTable::I32 => {
                Some(n.result)
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("tied_u64_to_i32 must emit Trunc(asm_res -> i32) before storing to ret\n{m}")
        });
    assert!(
        any_inst(
            f_u64,
            |i| matches!(i, Inst::Store { val, .. } if *val == u64_trunc_res)
        ),
        "tied_u64_to_i32 must store truncated i32 into ret\n{m}"
    );
}

#[test]
fn test_v2_3a4_28_nested_compound_literal_global_init() {
    let src = r#"
struct Inner { int a, b; };
struct Outer { struct Inner in_s; int tail; };
struct Outer o = { (struct Inner){ 1, 2 }, 3 };
struct Inner xs[] = { (struct Inner){ 1, 2 }, (struct Inner){ 3, 4 } };
"#;
    let m = lower_src("test-3a4-28-cl", "nested_cl.c", src, CStandard::C11);

    let g_o = find_global(&m, "o");
    let GlobalInit::Aggregate(o_items) = &g_o.init else {
        panic!("expected Aggregate for o, got {:?}", g_o.init);
    };
    assert_eq!(
        o_items.len(),
        2,
        "o must have 2 fields (in_s, tail), got {o_items:?}"
    );
    let GlobalInit::Aggregate(in_items) = &o_items[0] else {
        panic!("expected Aggregate for o.in_s, got {:?}", o_items[0]);
    };
    assert!(
        matches!(in_items.first(), Some(GlobalInit::Int { value: 1, .. }))
            && matches!(in_items.get(1), Some(GlobalInit::Int { value: 2, .. })),
        "o.in_s must be {{1, 2}}, got {in_items:?}"
    );
    assert!(
        matches!(o_items.get(1), Some(GlobalInit::Int { value: 3, .. })),
        "o.tail must be 3, got {o_items:?}"
    );

    let g_xs = find_global(&m, "xs");
    let GlobalInit::Aggregate(xs_items) = &g_xs.init else {
        panic!("expected Aggregate for xs, got {:?}", g_xs.init);
    };
    assert_eq!(xs_items.len(), 2, "xs must have length 2, got {xs_items:?}");
    let (GlobalInit::Aggregate(x0), GlobalInit::Aggregate(x1)) = (&xs_items[0], &xs_items[1])
    else {
        panic!("expected Aggregate elements in xs, got {xs_items:?}");
    };
    assert!(
        matches!(x0.first(), Some(GlobalInit::Int { value: 1, .. }))
            && matches!(x0.get(1), Some(GlobalInit::Int { value: 2, .. })),
        "xs[0] must be {{1, 2}}, got {x0:?}"
    );
    assert!(
        matches!(x1.first(), Some(GlobalInit::Int { value: 3, .. }))
            && matches!(x1.get(1), Some(GlobalInit::Int { value: 4, .. })),
        "xs[1] must be {{3, 4}}, got {x1:?}"
    );
}

#[test]
fn test_v2_3a4_28_tied_asm_prescan_rw_and_float_guard() {
    use utiny_ir::ssa::SsaTypeTable;

    let src = r#"
int tied_asc(int s32, long s64) {
    short d;
    asm volatile("" : "=r"(d) : "0"(s32), "0"(s64));
    return d;
}
int tied_float(double f) {
    int d;
    asm volatile("" : "=r"(d) : "0"(f));
    return d;
}
register long r __asm__("rsp");
long shadow_r(long r) {
    return r;
}
long read_global_r(void) {
    return r;
}
"#;
    let m = lower_src("test-3a4-28-asm", "tied_asm_28.c", src, CStandard::Gnu11);

    let f_asc = find_func(&m, "tied_asc");
    let (asc_res, asc_payload) = f_asc
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some((n.result, p)),
            _ => None,
        })
        .expect("expected InlineAsm in tied_asc");
    assert_eq!(
        f_asc.values.get(asc_res.0).map(|d| d.ty),
        Some(SsaTypeTable::I64),
        "tied_asc return slot must widen to I64\n{m}"
    );
    assert_eq!(
        asc_payload.arg_types,
        vec![SsaTypeTable::I64, SsaTypeTable::I64],
        "tied_asc tied args must ALL widen to I64, got {:?}\n{m}",
        asc_payload.arg_types
    );

    let f_flt = find_func(&m, "tied_float");
    let (flt_res, flt_payload) = f_flt
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .find_map(|n| match &n.inst {
            Inst::InlineAsm(p) => Some((n.result, p)),
            _ => None,
        })
        .expect("expected InlineAsm in tied_float");
    assert_eq!(
        f_flt.values.get(flt_res.0).map(|d| d.ty),
        Some(SsaTypeTable::I32),
        "tied_float must NOT widen I32 -> F64\n{m}"
    );
    assert_eq!(
        flt_payload.arg_types,
        vec![SsaTypeTable::I32],
        "tied_float tied arg must cast to I32 instead of widening return to F64, got {:?}\n{m}",
        flt_payload.arg_types
    );

    // Narrowing pointer-to-int cast `(unsigned long)(unsigned int)&g_sym` is rejected
    // by clang/gcc as non-constant and must emit E-C-INIT rather than silent ZeroInit.
    let narrow_src =
        "int g_sym;\nunsigned long narrow_cast = (unsigned long)(unsigned int)&g_sym;\n";
    let t = target();
    let pp_cfg = PreprocConfig::new(t, CStandard::Gnu11);
    let pp = preprocess(
        "narrow_cast.c",
        narrow_src,
        &pp_cfg,
        &MemoryHeaderProvider::default(),
    );
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        t,
        CStandard::Gnu11,
    );
    let checked = check_parsed(&parsed, &CSemaConfig::new(t, CStandard::Gnu11));
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let lowered = lower_checked_unit(
        &parsed.tu,
        &checked,
        &CLowerConfig {
            module_id: "test-3a4-28-narrow".to_owned(),
            source_file: Some("narrow_cast.c".to_owned()),
            target: t,
            standard: CStandard::Gnu11,
            freestanding: false,
            ubsan: false,
        },
        &mut diags,
    );
    assert!(
        lowered.is_none() && diags.items().iter().any(|d| d.code == "E-C-INIT"),
        "narrow_cast (unsigned long)(unsigned int)&g_sym must emit E-C-INIT, got lowered={} diags={:#?}",
        lowered.is_some(),
        diags.items()
    );

    let f_shadow = find_func(&m, "shadow_r");
    assert!(
        !any_inst(f_shadow, |i| matches!(i, Inst::InlineAsm(_))),
        "shadow_r parameter shadowing global register var must NOT read rsp via InlineAsm\n{m}"
    );
    let f_read_r = find_func(&m, "read_global_r");
    assert!(
        any_inst(
            f_read_r,
            |i| matches!(i, Inst::InlineAsm(p) if p.constraints == "={rsp}")
        ),
        "read_global_r must still read global register var rsp\n{m}"
    );
}

#[test]
fn test_v2_3a4_28_fn_ptr_noreturn_does_not_leak() {
    let src = r#"
void (* __attribute__((noreturn)) get_panic(void))(void) {
    return 0;
}
void (* __attribute__((noreturn)) proto_panic(void))(void);
void * __attribute__((noreturn)) real_panic(void) {
    for (;;) {}
}
"#;
    let m = lower_src("test-3a4-28-nr", "fn_ptr_nr.c", src, CStandard::Gnu11);
    let f_get = find_func(&m, "get_panic");
    assert!(
        !f_get.is_noreturn,
        "get_panic returns a noreturn fn ptr; get_panic itself must NOT be noreturn"
    );
    let f_proto = find_func(&m, "proto_panic");
    assert!(
        !f_proto.is_noreturn,
        "proto_panic returns a noreturn fn ptr; proto_panic itself must NOT be noreturn"
    );
    let f_real = find_func(&m, "real_panic");
    assert!(
        f_real.is_noreturn,
        "real_panic itself is noreturn and must stay is_noreturn == true"
    );
}

#[test]
fn test_v2_w4_vla_2d_01_multidim_indexing_sizeof_params_and_loop_reclaim() {
    let src = r#"
void my_cleanup(int *p);
int sum_mat(int m, int n, int a[m][n]);

int sum_mat(int m, int n, int a[m][n]) {
    int total = 0;
    for (int i = 0; i < m; i++) {
        for (int j = 0; j < n; j++) {
            total += a[i][j];
        }
    }
    return total;
}

int test_all(int m, int n, int x, int y, int z) {
    int a[m][n];
    int b[4][n];
    int c[n][4];
    int d[x][y][z];
    a[1][2] = 7;
    b[3][0] = 8;
    c[0][3] = 9;
    d[0][1][2] = 10;
    int (*p)[n] = a;
    int (*p2)[n] = p + 1;
    int diff = (int)(p2 - p);
    int sz = (int)(sizeof(d) + sizeof(d[0]) + sizeof(d[0][0]) + sizeof(a[0]));
    int acc = sum_mat(m, n, a) + p[0][0] + (p + 1)[0][1] + diff + sz;
    for (int iter = 0; iter < 100; iter++) {
        int guard __attribute__((cleanup(my_cleanup))) = iter;
        int buf[n];
        buf[0] = guard;
        if (iter == 5) {
            continue;
        }
        if (iter == 10) {
            break;
        }
        if (iter == 12) {
            goto out;
        }
        acc += buf[0];
    }
out:
    return acc + b[3][0] + c[0][3] + d[0][1][2];
}
"#;
    let m = lower_src("test-w4b1-vla-2d", "vla_2d.c", src, CStandard::Gnu11);
    let dumped = dump_ssa_module(m.data());
    assert!(
        dumped.contains("llvm.stacksave.p0"),
        "expected llvm.stacksave.p0 in lowered SSA:\n{dumped}"
    );
    assert!(
        dumped.contains("llvm.stackrestore.p0"),
        "expected llvm.stackrestore.p0 in lowered SSA:\n{dumped}"
    );
    // Ensure `b[4][n]` emitted a dynamic `Alloca { count: Some(...) }`.
    let f = find_func(&m, "test_all");
    let dynamic_allocas = f
        .blocks
        .iter()
        .flat_map(|(_, b)| b.insts.iter())
        .filter(|n| matches!(n.inst, Inst::Alloca { count: Some(_), .. }))
        .count();
    assert!(
        dynamic_allocas >= 5,
        "expected >= 5 dynamic VLA allocas (a, b, c, d, buf), got {dynamic_allocas}:\n{dumped}"
    );
    // Verify `my_cleanup` is called before `llvm.stackrestore.p0` on at least one exit block.
    let cleanup_fid = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "my_cleanup")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("my_cleanup decl");
    let restore_fid = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "llvm.stackrestore.p0")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("stackrestore decl");
    let mut saw_cleanup_before_restore = false;
    for (_, b) in f.blocks.iter() {
        let mut last_cleanup = None;
        for (idx, node) in b.insts.iter().enumerate() {
            if let Inst::Call { callee, .. } = &node.inst {
                if *callee == cleanup_fid {
                    last_cleanup = Some(idx);
                }
                if *callee == restore_fid && last_cleanup.is_some() {
                    saw_cleanup_before_restore = true;
                }
            }
        }
        if last_cleanup.is_some() {
            if let Term::CondBr { then_bb, .. } = b.term {
                if let Some(tb) = f.blocks.get(then_bb.0) {
                    if tb.insts.iter().any(
                        |n| matches!(n.inst, Inst::Call { callee, .. } if callee == restore_fid),
                    ) {
                        saw_cleanup_before_restore = true;
                    }
                }
            }
        }
    }
    assert!(
        saw_cleanup_before_restore,
        "expected my_cleanup to execute before llvm.stackrestore.p0:\n{dumped}"
    );
}

#[test]
fn test_v2_w4_vla_2d_02_goto_per_vla_save_slot_and_cleanup_order() {
    let src = r#"
void my_cleanup(int *p);

int test_goto_and_dims(int m, int n, void *raw, int cond) {
    typedef int Row[n];
    int sz_row = (int)sizeof(Row);
    int acc = sz_row;
    int (*p)[n] = (int (*)[n])raw;
    int (**pp)[n] = &p;
    acc += ((int (*)[n])raw)[1][2] + (cond ? p : p + 1)[0][1] + (*pp)[1][2];

    if (cond) {
        goto enter_block;
    }
    {
        int skip_me = 1;
        acc += skip_me;
    enter_block:
        int a[n];
        a[0] = 77;
        int iter = 0;
    lbl:
        {
            int guard __attribute__((cleanup(my_cleanup))) = iter;
            int b[m];
            b[0] = guard;
            acc += b[0];
            if (++iter < 3) {
                goto lbl;
            }
        }
        acc += a[0];
    }
    {
        int s1[n];
        s1[0] = 5;
        int k = 0;
    sib_lbl:
        int s2[m];
        s2[0] = k;
        acc += s2[0];
        if (++k < 3) {
            goto sib_lbl;
        }
        acc += s1[0];
    }
    return acc;
}
"#;
    let m = lower_src("test-w4b1-vla-goto", "vla_goto.c", src, CStandard::Gnu11);
    let dumped = dump_ssa_module(m.data());
    let f = find_func(&m, "test_goto_and_dims");
    let save_fid = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "llvm.stacksave.p0")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("stacksave decl");
    let restore_fid = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "llvm.stackrestore.p0")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("stackrestore decl");
    let cleanup_fid = m
        .functions()
        .iter()
        .find(|(_, f)| f.name == "my_cleanup")
        .map(|(id, _)| utiny_ir::ssa::FuncId(id))
        .expect("my_cleanup decl");

    // Each runtime VLA (`a`, `b`, `s1`, `s2`) must have its own save slot stored from stacksave.
    let mut save_slots = std::collections::BTreeSet::new();
    let mut dynamic_alloca_count = 0usize;
    let mut saves_count = 0usize;
    for (_, b) in f.blocks.iter() {
        for (idx, n) in b.insts.iter().enumerate() {
            if matches!(n.inst, Inst::Alloca { count: Some(_), .. }) {
                dynamic_alloca_count += 1;
            }
            if let Inst::Call { callee, .. } = &n.inst {
                if *callee == save_fid {
                    saves_count += 1;
                    if let Some(next) = b.insts.get(idx + 1) {
                        if let Inst::Store { ptr, val, .. } = next.inst {
                            if val == n.result {
                                save_slots.insert(ptr);
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(dynamic_alloca_count, 4, "expected 4 VLAs:\n{dumped}");
    assert!(
        save_slots.len() >= 4 && saves_count >= 4,
        "expected >= 4 distinct per-VLA stack save slots, got {} slots / {} saves:\n{dumped}",
        save_slots.len(),
        saves_count
    );

    // Every dynamic alloca block must be preceded by a stacksave (never hoisted past `enter_block:`).
    let mut saw_restore_before_save_for_s2 = false;
    for (_, b) in f.blocks.iter() {
        let mut saw_save = false;
        let mut saw_restore = false;
        for n in &b.insts {
            if let Inst::Call { callee, .. } = &n.inst {
                if *callee == restore_fid {
                    saw_restore = true;
                }
                if *callee == save_fid {
                    saw_save = true;
                    if saw_restore {
                        saw_restore_before_save_for_s2 = true;
                    }
                }
            }
            if matches!(n.inst, Inst::Alloca { count: Some(_), .. }) {
                assert!(
                    saw_save,
                    "expected llvm.stacksave.p0 right before VLA alloca in block:\n{dumped}"
                );
            }
        }
    }
    // Note: restore creates `vla.after` block before save, so check any predecessor block calling stackrestore.
    let mut restore_bbs = std::collections::BTreeSet::new();
    for (bid, b) in f.blocks.iter() {
        if b.insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == restore_fid))
        {
            restore_bbs.insert(utiny_ir::ssa::BlockId(bid));
        }
    }
    let mut pred_of: std::collections::BTreeMap<
        utiny_ir::ssa::BlockId,
        Vec<utiny_ir::ssa::BlockId>,
    > = std::collections::BTreeMap::new();
    for (bid, b) in f.blocks.iter() {
        let src_bb = utiny_ir::ssa::BlockId(bid);
        match &b.term {
            Term::Br(t) => pred_of.entry(*t).or_default().push(src_bb),
            Term::CondBr {
                then_bb, else_bb, ..
            } => {
                pred_of.entry(*then_bb).or_default().push(src_bb);
                pred_of.entry(*else_bb).or_default().push(src_bb);
            }
            _ => {}
        }
    }
    for (bid, b) in f.blocks.iter() {
        if b.insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == save_fid))
        {
            let cur = utiny_ir::ssa::BlockId(bid);
            let has_restore_pred = pred_of.get(&cur).is_some_and(|ps| {
                ps.iter()
                    .any(|p| restore_bbs.contains(p) || matches!(f.blocks.get(p.0), Some(pb) if matches!(pb.term, Term::CondBr { else_bb, .. } if else_bb == cur)))
            });
            if has_restore_pred {
                saw_restore_before_save_for_s2 = true;
            }
        }
    }
    assert!(
        saw_restore_before_save_for_s2,
        "expected guarded stackrestore before stacksave at VLA declaration site:\n{dumped}"
    );
    // Ensure cleanup still runs before restore.
    let mut saw_cleanup_before_restore = false;
    for (_, b) in f.blocks.iter() {
        if b.insts
            .iter()
            .any(|n| matches!(n.inst, Inst::Call { callee, .. } if callee == cleanup_fid))
        {
            if let Term::CondBr { then_bb, .. } = b.term {
                if restore_bbs.contains(&then_bb) {
                    saw_cleanup_before_restore = true;
                }
            }
        }
    }
    assert!(
        saw_cleanup_before_restore,
        "expected my_cleanup before stackrestore:\n{dumped}"
    );
}

fn lower_with_diags(
    module_id: &str,
    src: &str,
    standard: CStandard,
    t: TargetSpec,
) -> (Option<SsaModule<Verified>>, DiagnosticBag) {
    let pp_cfg = PreprocConfig::new(t, standard);
    let pp = preprocess("test.c", src, &pp_cfg, &MemoryHeaderProvider::default());
    let parsed =
        parse_translation_unit_with_pragmas(&pp.tokens, &pp.pragma_visibilities, t, standard);
    let mut sema_cfg = CSemaConfig::new(t, standard);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = extract_macro_origins(&pp.tokens);
    let checked = check_parsed(&parsed, &sema_cfg);
    let lower_cfg = CLowerConfig {
        module_id: module_id.to_owned(),
        source_file: Some("test.c".to_owned()),
        target: t,
        standard,
        freestanding: false,
        ubsan: false,
    };
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let lowered = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut diags);
    (lowered, diags)
}

// TEST-V2-W11-11D-COV-C-LOW-ABI-01
#[test]
fn test_v2_w11_11d_cov_c_low_abi_vla_and_bitcast() {
    let abi_src = r#"
struct S128 { __int128 a; };
struct SU128 { unsigned __int128 a; };
struct SBit { _BitInt(24) x; };
struct SCf { _Complex float z; };
struct SCd { _Complex double z; };
struct SCld { _Complex long double z; };
struct SMix { int k; _Complex float cf; __int128 b; };

extern struct S128 ext_s128(struct S128 a);
extern struct SU128 ext_su128(struct SU128 a);
extern struct SBit ext_sbit(struct SBit a);
extern struct SCf ext_scf(struct SCf a);
extern struct SCd ext_scd(struct SCd a);
extern struct SCld ext_scld(struct SCld a);
extern struct SMix ext_smix(struct SMix a);

struct S128 wrap_s128(struct S128 a) { return ext_s128(a); }
struct SU128 wrap_su128(struct SU128 a) { return ext_su128(a); }
struct SBit wrap_sbit(struct SBit a) { return ext_sbit(a); }
struct SCf wrap_scf(struct SCf a) { return ext_scf(a); }
struct SCd wrap_scd(struct SCd a) { return ext_scd(a); }
struct SCld wrap_scld(struct SCld a) { return ext_scld(a); }
struct SMix wrap_smix(struct SMix a) { return ext_smix(a); }

int vla_sizeof_and_bitcast(int n, void *raw, int flag, long double ld) {
    typedef int (*RowPtr)[n];
    int (*p)[n] = (int (*)[n])raw;
    RowPtr q = (RowPtr)raw;
    int (*pp[2])[n] = { p, q };
    int s1 = (int)sizeof(*((int (*)[n])raw));
    int s2 = (int)sizeof(*((RowPtr)raw));
    int s3 = (int)sizeof(*(p + 1));
    int s4 = (int)sizeof(*(1 + p));
    int s5 = (int)sizeof(*(pp[0]));
    int s6 = (int)sizeof(**(&p));
    int s7 = (int)sizeof(*(flag ? p : q));
    int s8 = (int)sizeof(*(1 ? p : q));
    int s9 = (int)sizeof(*(0 ? q : p));
    int s10 = (int)sizeof(*(0, p));

    struct Wide { unsigned char b[16]; };
    struct Wide w = __builtin_bit_cast(struct Wide, ld);
    long double ld2 = __builtin_bit_cast(long double, w);
    struct Pair { unsigned a; unsigned b; };
    struct Pair pr = { 1, 2 };
    unsigned long long u = __builtin_bit_cast(unsigned long long, pr);
    struct Pair pr2 = __builtin_bit_cast(struct Pair, u);
    1 ? (void)0 : (void)0;
    0 ? (void)0 : (void)0;
    return s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8 + s9 + s10 + (int)pr2.a + (int)(ld2 > 0.0L);
}
"#;
    let m_x86 = lower_src("abi_x86", "test.c", abi_src, CStandard::C23);
    assert!(m_x86.functions().len() >= 8);
    let arm64 =
        TargetSpec::from_triple("aarch64-unknown-linux-gnu").expect("aarch64 target triple");
    let m_arm = lower_src_for_target("abi_arm64", "test.c", abi_src, CStandard::C23, arm64);
    assert!(m_arm.functions().len() >= 8);
}

// TEST-V2-W11-11D-COV-C-LOW-LABELS-ASM-01
#[test]
fn test_v2_w11_11d_cov_c_low_labels_and_inline_asm() {
    let lbl_src = r#"
#include <stdarg.h>
void *helper(void *p) { return p; }
int fn_lbl(int sel, ...) {
    va_list ap;
    va_start(ap, sel);
    int k = 0;
    static void *x = ({
        void *tmp = &&L0;
        if (0) { tmp = &&L1; } else { tmp = &&L2; }
        switch (0) { case 0: tmp = &&L3; break; default: tmp = &&L4; break; }
        while (0) { tmp = &&L5; }
        do { tmp = &&L6; } while (0);
        for (int i = 0; i < 0; i++) { tmp = &&L7; }
        for (k = 0; k < 0; k++) { tmp = (0, &&L8); }
        tmp = helper(0 ? &&L9 : &&L10);
        tmp = _Generic(0, int: &&L11, default: &&L12);
        tmp = __builtin_choose_expr(1, &&L13, &&L14);
        tmp++;
        tmp--;
        (void)va_arg(ap, void *);
        tmp;
    });
    va_end(ap);
    goto *x;
L0: return 0;
L1: return 1;
L2: return 2;
L3: return 3;
L4: return 4;
L5: return 5;
L6: return 6;
L7: return 7;
L8: return 8;
L9: return 9;
L10: return 10;
L11: return 11;
L12: return 12;
L13: return 13;
L14: return 14;
}
"#;
    let (_m_lbl, d_lbl) = lower_with_diags("lbl_cov", lbl_src, CStandard::Gnu11, target());
    assert!(
        d_lbl.has_errors()
            && d_lbl
                .items()
                .iter()
                .any(|d| d.code == "E-C-INIT" || d.code == "E-C-TYPE"),
        "expected non-constant static initializer diagnostic for lbl_src, got {:?}",
        d_lbl.items()
    );

    // Global register variable single & multi-output inline asm + int->ptr output conversion
    let asm_src = r#"
register long g_r12 __asm__("r12");
register long g_r13 __asm__("r13");
void *fn_asm(long x) {
    void *p = 0;
    __asm__ volatile("mov %1, %0" : "=r"(p) : "0"(x));
    __asm__ volatile("" : "=r"(g_r12) : "r"(x));
    __asm__ volatile("" : "+r"(g_r12) : "r"(x));
    __asm__ volatile("" : "=r"(g_r12), "=r"(g_r13) : "r"(x));
    __asm__ volatile("" : "=m"(x + 1));
    return p;
}
"#;
    let (m_asm, d_asm) = lower_with_diags("asm_cov", asm_src, CStandard::Gnu11, target());
    if let Some(m) = m_asm {
        let f = find_func(&m, "fn_asm");
        let asm_count = f
            .blocks
            .iter()
            .flat_map(|(_, b)| b.insts.iter())
            .filter(|n| matches!(n.inst, Inst::InlineAsm { .. }))
            .count();
        assert!(
            asm_count >= 3,
            "expected >=3 InlineAsm insts, got {asm_count}"
        );
    } else {
        assert!(d_asm.has_errors());
    }
}

// TEST-V2-W11-11D-COV-C-LOW-GLOBAL-01
#[test]
fn test_v2_w11_11d_cov_c_low_global_init_slots_and_errors() {
    let slot_src = r#"
union U { char c; long long ll; };
struct PadRec { char a; union U u; int z; char tail; };
struct WithFam { int len; char data[]; };
union U g_uarr[3] = { { .c = 1 }, { .ll = 2LL }, { 0 } };
struct PadRec g_p1 = { 'a', { .c = 2 }, 3, 'b' };
struct PadRec g_p2 = { 'x', { 0 }, 0, 'y' };
struct PadRec g_parr[2] = { 1, 2, 3, 4, 5, 6, 7, 8 };
struct WithFam g_fam = { 4, { 1, 2, 3, 4 } };
struct Outer { int a; union U u; } g_o[2] = { 10, 20, 30, 40 };
"#;
    let (m_ok, d_ok) = lower_with_diags("gslot_ok", slot_src, CStandard::Gnu11, target());
    let m_ok = m_ok
        .unwrap_or_else(|| panic!("slot_src must lower cleanly, got diags: {:?}", d_ok.items()));
    assert!(
        !d_ok.has_errors(),
        "slot_src must not emit errors: {:?}",
        d_ok.items()
    );
    for gname in ["g_uarr", "g_p1", "g_p2", "g_parr", "g_fam", "g_o"] {
        assert!(
            m_ok.globals().iter().any(|(_, g)| g.name == gname),
            "missing lowered global {gname}"
        );
    }

    // Invoke lower_checked_unit directly on malformed global initializers so
    // global_init.rs defensive E-C-INIT error paths run even when sema reports errors.
    let bad_cases = [
        "int k = 1; double g = (double)k;\n",
        "int k = 1; int g = k;\n",
        "int x = 1; void *p = &(((int)x).foo);\n",
        "struct S { int a; } s; void *p = &s.missing;\n",
        "struct S { int a; } s; void *p = &s->a;\n",
        "int x = 1; void *p = &((x)[0]);\n",
        "int a[4]; int i = 1; int *p = &a[i];\n",
        "int *q = 0; int *p = q;\n",
        "struct S { int x; } s; int *p = s.x;\n",
        "int a[4]; int n = 1; int *p = a + n;\n",
        "int x = 1; int *p = (int *)(x + 2);\n",
        "int k = 1; int *p = (int *){ &k, &k };\n",
        "int fn(void){ return 1; } void *p = &((void *)0);\n",
        "int x = 3; int *p = x;\n",
        "int *q = 0; int *p = &(*q);\n",
        "int f(void); struct S { int a; }; struct S *p = &(struct S){ f() };\n",
        "double f(void); double g = f();\n",
        "struct BF { int a : 4; } g_bf = { { 1, 2 } };\n",
    ];
    let mut saw_init_err = 0usize;
    for (i, src) in bad_cases.iter().enumerate() {
        let (_m, diags) = lower_with_diags(&format!("gbad_{i}"), src, CStandard::Gnu11, target());
        if diags.has_errors() {
            saw_init_err += 1;
        }
    }
    assert!(
        saw_init_err >= 3,
        "expected >=3 lowering errors from malformed globals, got {saw_init_err}"
    );
}

// TEST-V2-W11-11D-COV-C-LOW-SEMA-01
#[test]
fn test_v2_w11_11d_cov_c_low_sema_decls_edge_paths() {
    let cases = [
        ("int foo; extern foo x;\n", false),
        ("extern NoSuchType x;\n", false),
        (
            "enum __attribute__((packed)) E_U32 { A = 0, B = 70000 }; int x = sizeof(enum E_U32);\n",
            true,
        ),
        (
            "typedef int __attribute__((mode(HI))) hi_t; int s = sizeof(int __attribute__((mode(QI))));\n",
            true,
        ),
        (
            "struct S { int x; }; typedef union __attribute__((transparent_union)) { struct S *p; char *c; } tu_t; void f(tu_t a, struct S *b) { a = b; }\n",
            true,
        ),
        (
            "struct A { int x; }; struct B { int x; }; void f(struct A a, struct B b) { a = b; }\n",
            false,
        ),
    ];
    for (i, (src, expect_ok)) in cases.iter().enumerate() {
        let (m, d) = lower_with_diags(&format!("sema_cov_{i}"), src, CStandard::Gnu11, target());
        if *expect_ok {
            assert!(m.is_some(), "case {i} expected ok, diags={:?}", d.items());
        }
    }
}

// TEST-V2-W11-11D-COV-C-LOW-ABI-FLAT-F80-01
#[test]
fn test_v2_w11_11d_cov_c_low_abi_flatten_and_f80_hex() {
    // Unions / _Alignas(16) / bitfield structs force lower_record_type -> flatten_record_layout
    // -> flatten_c_type_layout for Int128, UInt128, BitInt, ComplexFloat, ComplexDouble, ComplexLongDouble.
    let src = r#"
union U128 { __int128 a; unsigned __int128 b; };
union UBit { _BitInt(24) x; unsigned _BitInt(40) y; };
union UCf { _Complex float z; };
union UCd { _Complex double z; };
struct __attribute__((aligned(16))) ACld { _Complex long double z; };
struct __attribute__((aligned(16))) A128 { __int128 a; };
struct __attribute__((aligned(16))) ACf { _Complex float z; };
struct __attribute__((aligned(16))) ACd { _Complex double z; };
struct BFC { unsigned flag : 1; _Complex float cf; _Complex double cd; _BitInt(24) bi; };
struct SCld2 { unsigned char tag : 2; _Complex long double z; };

extern union U128 ex_u128(union U128 a);
extern union UBit ex_ubit(union UBit a);
extern union UCf ex_ucf(union UCf a);
extern union UCd ex_ucd(union UCd a);
extern struct ACld ex_acld(struct ACld a);
extern struct A128 ex_a128(struct A128 a);
extern struct ACf ex_acf(struct ACf a);
extern struct ACd ex_acd(struct ACd a);
extern struct BFC ex_bfc(struct BFC a);
extern struct SCld2 ex_scld2(struct SCld2 a);

union U128 f1(union U128 a) { return ex_u128(a); }
union UBit f2(union UBit a) { return ex_ubit(a); }
union UCf f3(union UCf a) { return ex_ucf(a); }
union UCd f4(union UCd a) { return ex_ucd(a); }
struct ACld f5(struct ACld a) { return ex_acld(a); }
struct A128 f6(struct A128 a) { return ex_a128(a); }
struct ACf f7(struct ACf a) { return ex_acf(a); }
struct ACd f8(struct ACd a) { return ex_acd(a); }
struct BFC f9(struct BFC a) { return ex_bfc(a); }
struct SCld2 f10(struct SCld2 a) { return ex_scld2(a); }

// Hex f80 edge cases: zero, fraction-only, mantissa carry overflow -> inf, huge +/- exponent
const long double g_h0 = 0x0p0L;
const long double g_hfrac = 0x0.001p0L;
const long double g_hsub = 0x0.1p-16380L;
const long double g_hover = 0x1.ffffffffffffffffp16383L;
const long double g_hhuge = 0x1p99999999999999999999999L;
const long double g_htiny = 0x1p-99999999999999999999999L;
"#;
    let m_x86 = lower_src("flat_x86", "test.c", src, CStandard::C23);
    assert!(m_x86.functions().len() >= 10);
    assert!(!m_x86.data().abi_layouts.is_empty());
    let arm64 =
        TargetSpec::from_triple("aarch64-unknown-linux-gnu").expect("aarch64 target triple");
    let m_arm = lower_src_for_target("flat_arm64", "test.c", src, CStandard::C23, arm64);
    assert!(m_arm.functions().len() >= 10);
}

// TEST-V2-W11-11D-COV-C-CONST-BUILTIN-01
#[test]
fn test_v2_w11_11d_cov_c_const_eval_builtins_and_parser_origins() {
    let src = r#"
_Static_assert(__builtin_ctzl(8UL) == 3, "ctzl");
_Static_assert(__builtin_ctzll(16ULL) == 4, "ctzll");
_Static_assert(__builtin_ffs(0) == 0 && __builtin_ffs(8) == 4, "ffs");
_Static_assert(__builtin_ffsl(0UL) == 0 && __builtin_ffsl(4UL) == 3, "ffsl");
_Static_assert(__builtin_ffsll(0ULL) == 0 && __builtin_ffsll(32ULL) == 6, "ffsll");
_Static_assert(__builtin_popcount(0x55u) == 4, "popcount");
_Static_assert(__builtin_popcountl(0x0f0fUL) == 8, "popcountl");
_Static_assert(__builtin_popcountll(0xffULL) == 8, "popcountll");
_Static_assert(__builtin_parity(7u) == 1, "parity");
_Static_assert(__builtin_parityl(6UL) == 0, "parityl");
_Static_assert(__builtin_parityll(15ULL) == 0, "parityll");
_Static_assert(__builtin_bswap16(0x1234u) == 0x3412u, "bswap16");
_Static_assert(__builtin_bswap32(0x12345678u) == 0x78563412u, "bswap32");
_Static_assert(__builtin_bswap64(0x0102030405060708ULL) == 0x0807060504030201ULL, "bswap64");
int g_ok = 1;
"#;
    let m64 = lower_src("ce_x64", "test.c", src, CStandard::Gnu11);
    assert_eq!(m64.globals().len(), 1);
    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm32 target triple");
    let m32 = lower_src_for_target("ce_w32", "test.c", src, CStandard::Gnu11, wasm);
    assert_eq!(m32.globals().len(), 1);

    let parsed =
        utiny_frontend_c::c_v2::parse_c_tokens_with_origins(&[], &[], target(), CStandard::C11);
    assert!(!parsed.diagnostics.has_errors());
    assert!(parsed.tu.decls.is_empty());
}

// TEST-V2-W11-11D-COV-C-FINAL-01
#[test]
fn test_v2_w11_11d_cov_c_cast_nan_local_range_bf_and_span() {
    // 1. cast.rs:389-405 (float->ptr cast)
    //    float_meta.rs:135-157 (__builtin_nan with runtime tag & no args)
    //    float_meta.rs:506-521 (signbit/isnan/isinf on long double on aarch64 f128)
    //    local_init.rs:406-442 (local array range designator + bitfield designator)
    //    dataflow.rs:595-608 (nested shadowing, extern, typedef)
    //    lvalue.rs:483-518 (file-scope global & function lvalue)
    let src = r#"
int g_lv = 10;
int h_fn(void) { return 7; }

int cov_misc(double d, const char *tag, long double ld) {
    void *fp_ptr = (void *)d;
    double n1 = __builtin_nan(tag);
    double n2 = __builtin_nan("");
    double n3 = __builtin_nanf(tag);
    int sb = __builtin_signbit(ld);
    int inf = __builtin_isinf(ld);
    int fin = __builtin_isfinite(ld);
    struct BF { unsigned a : 4; unsigned b : 4; } arr[4] = { [1 ... 2].a = 5, [0 ... 1].b = 3 };
    int x = 1;
    { int x = 2; (void)x; }
    { extern int x; (void)x; }
    { typedef int x; x y = 3; (void)y; }
    int (*fn_p)(void) = &h_fn;
    g_lv += 1;
    __asm__ volatile("" : "+m"(g_lv));
    return (int)(long)fp_ptr + (int)(n1 == n2) + (int)(n3 == n3) + sb + inf + fin
        + (int)arr[1].a + (int)arr[0].b + fn_p() + g_lv;
}
"#;
    let m64 = lower_src("final_x64", "test.c", src, CStandard::Gnu11);
    assert!(!find_func(&m64, "cov_misc").blocks.is_empty());
    let arm64 =
        TargetSpec::from_triple("aarch64-unknown-linux-gnu").expect("aarch64 target triple");
    let m_arm = lower_src_for_target("final_arm64", "test.c", src, CStandard::Gnu11, arm64);
    assert!(!find_func(&m_arm, "cov_misc").blocks.is_empty());

    // 2. span.rs:130-141 (FileTable::intern_str empty, fresh, cached last, cached index)
    let mut ft = utiny_frontend_c::c_v2::span::FileTable::new();
    let e = ft.intern_str("");
    let a1 = ft.intern_str("a.c");
    let a2 = ft.intern_str("a.c");
    let b1 = ft.intern_str("b.c");
    let a3 = ft.intern_str("a.c");
    assert_eq!(e.0, 0);
    assert_eq!(a1, a2);
    assert_eq!(a1, a3);
    assert_ne!(a1, b1);
    assert_eq!(ft.path(b1), "b.c");
}

// TEST-V2-W11-11D-COV-C-FINAL-02
#[test]
fn test_v2_w11_11d_cov_c_preproc_errors_alignof_constexpr_nested_range() {
    let pp_c11 = PreprocConfig::new(target(), CStandard::C11);
    let mem = MemoryHeaderProvider::default();

    // 1. preproc/lexer.rs:630-638 (bare CR line ending)
    let cr_res = preprocess("cr.c", "int a = 1;\rint b = 2;\n", &pp_c11, &mem);
    assert!(!cr_res.diagnostics.has_errors());
    assert!(cr_res.tokens.len() >= 8);

    // 2. preproc/lexer.rs:800-809 (missing terminating `>` in #include)
    let inc_res = preprocess(
        "inc_err.c",
        "#include <missing_angle\nint x;\n",
        &pp_c11,
        &mem,
    );
    assert!(inc_res.diagnostics.has_errors());
    assert!(
        inc_res
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-PREPROC" && d.message.contains("missing terminating `>`"))
    );

    // 3. preproc/directives.rs:189-197 (invalid non-ident preprocessing directive)
    let dir_res = preprocess("dir_err.c", "#@\nint x;\n", &pp_c11, &mem);
    assert!(dir_res.diagnostics.has_errors());
    assert!(
        dir_res
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-PREPROC"
                && d.message.contains("invalid preprocessing directive"))
    );

    // 4. sema/decls.rs:1340-1348 (C23 constexpr with braced list initializer)
    let pp_c23 = PreprocConfig::new(target(), CStandard::C23);
    let ce_pp = preprocess(
        "ce.c",
        "constexpr int ce_arr[2] = { 1, 2 };\n",
        &pp_c23,
        &mem,
    );
    assert!(!ce_pp.diagnostics.has_errors());
    let ce_parsed = parse_translation_unit_with_pragmas(
        &ce_pp.tokens,
        &ce_pp.pragma_visibilities,
        target(),
        CStandard::C23,
    );
    let ce_sema = CSemaConfig::new(target(), CStandard::C23);
    let ce_checked = check_parsed(&ce_parsed, &ce_sema);
    assert!(
        ce_checked
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C23-CONSTEXPR")
    );

    // 5. parser/expr.rs:408-416 (_Alignof compound literal)
    //    local_init.rs:406-420 (nested IndexRange inside struct field)
    //    global_init.rs:585-596 (heterogeneous union array slots with padding)
    //    expr/mod.rs:1015-1031 (cast to VLA pointer used in subscript)
    //    inline_asm.rs:555-564, 592-603, 631-651 (int->ptr tied asm, 1-out and 2-out global reg asm)
    let src = r#"
union HU {
    double d;
    int i;
};
union HU g_hu[3] = { { .d = 1.5 }, { .i = 42 }, { 0 } };
register long g_r10 __asm__("r10");
register long g_r8 __asm__("r8");

int cov_final2(int n, void *p, long v) {
    struct S { int a[4]; };
    int al = (int)_Alignof((struct S){ 1, 2 });
    struct S s = { .a[1 ... 2] = 5 };
    int elem = ((int (*)[n])p)[0][1];
    __asm__ volatile("mov %1, %0" : "=r"(g_r10) : "r"(v));
    __asm__ volatile("nop" : "=r"(g_r10), "=r"(g_r8) : "r"(v));
    void *rp;
    __asm__ volatile("nop" : "=r"(rp) : "0"(v));
    return al + s.a[1] + s.a[2] + elem + (int)(g_r10 + g_r8) + (int)(long)rp + g_hu[1].i;
}
"#;
    let m = lower_src("final2_x64", "final2.c", src, CStandard::Gnu11);
    assert!(!find_func(&m, "cov_final2").blocks.is_empty());
    assert!(m.globals().iter().any(|(_, g)| g.name == "g_hu"));
}

// TEST-V2-W12-12A-ABI-01
#[test]
fn test_v2_w12_12a_abi_word_chunked_layouts() {
    use utiny_ir::ssa::SsaTypeTable;

    let src = r#"
typedef union { long long i64; double d; } U8;
typedef struct { U8 u; long long tag; } S16;
typedef union { int i; float f; } U4;
typedef struct { U4 u; int a; int b; } S12;
typedef struct { long long a; U4 u; int b; int c; } S24;
typedef struct { unsigned char b[3]; } __attribute__((packed)) P3;

S16 g_s16;
S12 g_s12;
S24 g_s24;
U8 g_u8;
P3 g_p3;
"#;
    let m = lower_src("abi_chunks", "abi.c", src, CStandard::Gnu11);
    let find_fields = |gname: &str| {
        let g = m
            .globals()
            .iter()
            .find_map(|(_, g)| (g.name == gname).then_some(g))
            .expect(gname);
        match m.types().get(g.ty) {
            Some(SsaType::Struct { fields, packed, .. }) => {
                assert!(packed, "{gname} must stay packed");
                fields.clone()
            }
            other => panic!("{gname}: expected ABI struct, got {other:?}"),
        }
    };
    let arr_desc = |tid| match m.types().get(tid) {
        Some(SsaType::Array { elem, len }) => (*elem, *len),
        other => panic!("expected Array field, got {other:?}"),
    };

    let f16 = find_fields("g_s16");
    assert_eq!(f16.len(), 1);
    assert_eq!(arr_desc(f16[0]), (SsaTypeTable::I64, 2));

    let f12 = find_fields("g_s12");
    assert_eq!(f12.len(), 1);
    assert_eq!(arr_desc(f12[0]), (SsaTypeTable::I32, 3));

    let f24 = find_fields("g_s24");
    assert_eq!(f24.len(), 1);
    assert_eq!(arr_desc(f24[0]), (SsaTypeTable::I64, 3));

    let f8 = find_fields("g_u8");
    assert_eq!(f8.len(), 1);
    assert_eq!(arr_desc(f8[0]), (SsaTypeTable::I64, 1));

    let f3 = find_fields("g_p3");
    assert_eq!(f3.len(), 1);
    assert_eq!(arr_desc(f3[0]), (SsaTypeTable::I8, 3));
}

// TEST-V2-W12-12A-INIT-01
#[test]
fn test_v2_w12_12a_unbraced_array_struct_compound_lit_union() {
    let ok_src = r#"
typedef union { int i; double d; } UVal;
typedef struct { UVal v; int tag; } Box;
Box g_arr[2] = { (UVal){ .i = 7 }, 1, (UVal){ .d = 2.5 }, 2 };
int check_local(void) {
    Box l_arr[2] = { (UVal){ .i = 9 }, 3, (UVal){ .d = 4.5 }, 4 };
    return g_arr[0].v.i + g_arr[0].tag + g_arr[1].tag + l_arr[0].v.i + l_arr[1].tag;
}
"#;
    let pp_cfg = PreprocConfig::new(target(), CStandard::Gnu11);
    let pp_ok = preprocess("ok.c", ok_src, &pp_cfg, &MemoryHeaderProvider::default());
    let parsed_ok = parse_translation_unit_with_pragmas(
        &pp_ok.tokens,
        &pp_ok.pragma_visibilities,
        target(),
        CStandard::Gnu11,
    );
    let checked_ok = check_parsed(&parsed_ok, &CSemaConfig::new(target(), CStandard::Gnu11));
    assert!(
        !checked_ok.diagnostics.has_errors(),
        "valid unbraced compound-literal union init must pass sema, got {:?}",
        checked_ok.diagnostics.items()
    );
    let (m_ok, d_ok) = lower_with_diags("init_clit_ok", ok_src, CStandard::Gnu11, target());
    assert!(
        m_ok.is_some() && !d_ok.has_errors(),
        "valid unbraced compound-literal union init must lower cleanly, got {:?}",
        d_ok.items()
    );

    let bad_src = r#"
typedef struct { int x; } Other;
typedef union { int i; double d; } UVal;
typedef struct { UVal v; int tag; } Box;
Box g_bad[1] = { (Other){ 7 } };
"#;
    let pp_bad = preprocess("bad.c", bad_src, &pp_cfg, &MemoryHeaderProvider::default());
    let parsed_bad = parse_translation_unit_with_pragmas(
        &pp_bad.tokens,
        &pp_bad.pragma_visibilities,
        target(),
        CStandard::Gnu11,
    );
    let checked_bad = check_parsed(&parsed_bad, &CSemaConfig::new(target(), CStandard::Gnu11));
    assert!(
        checked_bad
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-TYPE"),
        "genuinely mismatched record type must emit E-C-TYPE in sema, got {:?}",
        checked_bad.diagnostics.items()
    );
}

// TEST-V2-W12-12A-GLOBAL-PTR-01
#[test]
fn test_v2_w12_12a_global_ptr_float_single_diag() {
    let bad_src = r#"
void *p = 1.5;
"#;
    let pp_cfg = PreprocConfig::new(target(), CStandard::Gnu11);
    let pp = preprocess(
        "ptr_bad.c",
        bad_src,
        &pp_cfg,
        &MemoryHeaderProvider::default(),
    );
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        target(),
        CStandard::Gnu11,
    );
    let checked = check_parsed(&parsed, &CSemaConfig::new(target(), CStandard::Gnu11));
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let _ = lower_checked_unit(
        &parsed.tu,
        &checked,
        &CLowerConfig {
            module_id: "ptr_bad".to_owned(),
            source_file: Some("ptr_bad.c".to_owned()),
            target: target(),
            standard: CStandard::Gnu11,
            freestanding: false,
            ubsan: false,
        },
        &mut diags,
    );
    let init_errs = diags
        .items()
        .iter()
        .filter(|d| d.code == "E-C-INIT")
        .count();
    assert_eq!(
        init_errs,
        1,
        "void *p = 1.5 must emit exactly ONE E-C-INIT, got {:?}",
        diags.items()
    );

    let ok_src = r#"
void *z = 0;
void *q = (void *)0x1000;
"#;
    let m_ok = lower_src("ptr_ok", "ptr_ok.c", ok_src, CStandard::Gnu11);
    let z = m_ok
        .globals()
        .iter()
        .find_map(|(_, g)| (g.name == "z").then_some(g))
        .expect("z");
    assert!(matches!(
        z.init,
        GlobalInit::Int { value: 0, .. } | GlobalInit::ZeroInit
    ));
    let q = m_ok
        .globals()
        .iter()
        .find_map(|(_, g)| (g.name == "q").then_some(g))
        .expect("q");
    assert!(matches!(q.init, GlobalInit::Int { value: 0x1000, .. }));

    // Also test byte-buffer aggregate path (fill_global_value_bytes) with union/struct ptr = 1.5.
    let agg_bad_src = r#"
union UPtr { void *p; int i; };
struct Wrap { union UPtr u; };
struct Wrap gw = { { .p = 1.5 } };
"#;
    let pp2 = preprocess(
        "ptr_agg_bad.c",
        agg_bad_src,
        &pp_cfg,
        &MemoryHeaderProvider::default(),
    );
    let parsed2 = parse_translation_unit_with_pragmas(
        &pp2.tokens,
        &pp2.pragma_visibilities,
        target(),
        CStandard::Gnu11,
    );
    let checked2 = check_parsed(&parsed2, &CSemaConfig::new(target(), CStandard::Gnu11));
    let mut diags2 = DiagnosticBag::new(DiagnosticLimits::default());
    let _ = lower_checked_unit(
        &parsed2.tu,
        &checked2,
        &CLowerConfig {
            module_id: "ptr_agg_bad".to_owned(),
            source_file: Some("ptr_agg_bad.c".to_owned()),
            target: target(),
            standard: CStandard::Gnu11,
            freestanding: false,
            ubsan: false,
        },
        &mut diags2,
    );
    let agg_init_errs = diags2
        .items()
        .iter()
        .filter(|d| d.code == "E-C-INIT")
        .count();
    assert_eq!(
        agg_init_errs,
        1,
        "aggregate union ptr = 1.5 must emit exactly ONE E-C-INIT, got {:?}",
        diags2.items()
    );
}

// TEST-V2-W12-12A-FIX-01
#[test]
fn test_v2_w12_12a_fix_zero_len_array_init_terminates() {
    let cases = [
        ("z_only", "struct ZOnly { int a[0]; } arr[1] = { 42 };\n"),
        ("z_mat", "int m[2][0] = { 42 };\n"),
        (
            "z_wrap",
            "struct ZOnly { int a[0]; }; struct ZWrap { struct ZOnly z; } arr[1] = { 42 };\n",
        ),
        ("z_huge", "int hm[100000000][0] = { 42 };\n"),
        (
            "z_local",
            "struct P { int a; int b; };\nint f(void) { struct P s1 = { 10, 20 }; struct P s2 = ((s1)); struct P arr[2] = { ((s1)), 30, 40 }; return s2.a + arr[0].b + arr[1].a + arr[1].b; }\n",
        ),
        (
            "z_lead",
            "struct ZLead { int a[0]; int b; };\nstruct ZLead zl[2] = { 1, 2 };\n",
        ),
    ];
    for (name, src) in cases {
        let (m, d) = lower_with_diags(name, src, CStandard::Gnu11, target());
        if name == "z_local" || name == "z_lead" {
            assert!(
                m.is_some() && !d.has_errors(),
                "{name} must lower cleanly without errors, got {:?}",
                d.items()
            );
        }
    }

    for (name, src) in [
        ("z_mat_undef", "int m[2][0] = { undef_var };\n"),
        ("z_huge_undef", "int hm[100000000][0] = { undef_var };\n"),
        ("z_3d_undef", "int a[2][2][0] = { undef_var };\n"),
    ] {
        let pp_cfg = PreprocConfig::new(target(), CStandard::Gnu11);
        let pp = preprocess(name, src, &pp_cfg, &MemoryHeaderProvider::default());
        let parsed = parse_translation_unit_with_pragmas(
            &pp.tokens,
            &pp.pragma_visibilities,
            target(),
            CStandard::Gnu11,
        );
        let checked = check_parsed(&parsed, &CSemaConfig::new(target(), CStandard::Gnu11));
        let undef_cnt = checked
            .diagnostics
            .items()
            .iter()
            .filter(|x| x.code == "E-C-UNDEF")
            .count();
        assert_eq!(
            undef_cnt,
            1,
            "{name} must emit exactly one E-C-UNDEF, got {:?}",
            checked.diagnostics.items()
        );
        let mut lower_diags = DiagnosticBag::new(DiagnosticLimits::default());
        let _ = lower_checked_unit(
            &parsed.tu,
            &checked,
            &CLowerConfig {
                module_id: name.to_owned(),
                source_file: Some(format!("{name}.c")),
                target: target(),
                standard: CStandard::Gnu11,
                freestanding: false,
                ubsan: false,
            },
            &mut lower_diags,
        );
    }

    // Verify sema depth guard catches extreme nested unbraced aggregate slicing cleanly.
    let mut deep_src = String::from("struct D0 { int x; };\n");
    for k in 1..=140 {
        deep_src.push_str(&format!("struct D{k} {{ struct D{} f; }};\n", k - 1));
    }
    deep_src.push_str("struct D140 g_deep[1] = { 1 };\n");
    let pp_cfg = PreprocConfig::new(target(), CStandard::Gnu11);
    let pp_deep = preprocess(
        "z_depth.c",
        &deep_src,
        &pp_cfg,
        &MemoryHeaderProvider::default(),
    );
    let parsed_deep = parse_translation_unit_with_pragmas(
        &pp_deep.tokens,
        &pp_deep.pragma_visibilities,
        target(),
        CStandard::Gnu11,
    );
    let checked_deep = check_parsed(&parsed_deep, &CSemaConfig::new(target(), CStandard::Gnu11));
    assert!(
        checked_deep
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-C-DEPTH-01"),
        "deeply nested unbraced aggregate init must emit E-C-DEPTH-01, got {:?}",
        checked_deep.diagnostics.items()
    );
}

// TEST-V2-W12-12C-OFFSETOF-GLOBAL-01
#[test]
fn test_v2_w12_12c_offsetof_null_member_global_init() {
    let src = r#"
typedef unsigned long size_t;
typedef unsigned short uint16_t;
struct FlagState {
    int a;
    char pad;
    int warn_unsupported;
    int nosse;
};
struct FlagDef {
    uint16_t offset;
    uint16_t flags;
    const char *name;
};
#define MY_OFFSETOF(type, field) ((size_t) &((type *)0)->field)
static const uint16_t g_scalar = MY_OFFSETOF(struct FlagState, warn_unsupported);
static const struct FlagDef g_defs[] = {
    { MY_OFFSETOF(struct FlagState, warn_unsupported), 1, "unsupported" },
    { MY_OFFSETOF(struct FlagState, nosse), 2, "sse" },
    { 0, 0, 0 }
};
int read_offsets(void) {
    return (int)g_scalar + (int)g_defs[0].offset + (int)g_defs[1].offset;
}
"#;
    let (m, d) = lower_with_diags("offsetof_null_glob", src, CStandard::Gnu11, target());
    assert!(
        m.is_some() && !d.has_errors(),
        "null-pointer member offsetof idiom must lower in global initializers without errors: {:?}",
        d.items()
    );
}
