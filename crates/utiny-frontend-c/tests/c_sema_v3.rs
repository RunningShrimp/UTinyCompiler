//! Milestone 2B-1 tests for `utiny_frontend_c::c_v2::sema`:
//! - Symbol resolution, scoping, shadowing, redeclaration merging
//! - Type checking, poisoned locals cascade suppression, unused warnings
//! - Packed enums, tentative definitions, empty structs
//! - Constant expression evaluator & `_Static_assert`
//! - `_Generic`, `typeof`/`typeof_unqual`, `__auto_type`
//! - GNU attributes, `#pragma pack`, `#pragma GCC visibility`
//! - Real host system headers (`<stdint.h>`, `<stdio.h>`, `<stdlib.h>`)
//!
//! Test IDs: `TEST-V2-C-SEMA-*`.

use utiny_frontend_c::c_v2::types::{CTypeArena, CTypeKind};
use utiny_frontend_c::c_v2::{
    CSemaConfig, CheckedUnit, ConstVal, ExprKind, ExternalDecl, SymbolKind, SymbolStorage,
    Visibility, check_parsed, extract_macro_origins, parse_c_source, parse_preprocessed_owned,
    parse_translation_unit_with_pragmas,
};
use utiny_frontend_c::preproc::{
    CStandard, FsHeaderProvider, MemoryHeaderProvider, PreprocConfig, default_sysroot_include_dirs,
    preprocess,
};
use utiny_frontend_kit::TargetSpec;

fn target() -> TargetSpec {
    TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("supported target triple")
}

fn check_src(src: &str, standard: CStandard) -> CheckedUnit {
    let t = target();
    let pp_cfg = PreprocConfig::new(t, standard);
    let pp = preprocess("test.c", src, &pp_cfg, &MemoryHeaderProvider::default());
    let parsed =
        parse_translation_unit_with_pragmas(&pp.tokens, &pp.pragma_visibilities, t, standard);
    let mut cfg = CSemaConfig::new(t, standard);
    cfg.pragma_packs = pp.pragma_packs;
    cfg.macro_origins = extract_macro_origins(&pp.tokens);
    let mut checked = check_parsed(&parsed, &cfg);
    let mut merged = pp.diagnostics;
    merged.merge(checked.diagnostics);
    checked.diagnostics = merged;
    checked
}

fn check_ok(src: &str, standard: CStandard) -> CheckedUnit {
    let unit = check_src(src, standard);
    assert!(
        !unit.diagnostics.has_errors(),
        "unexpected errors for:\n{src}\ndiags: {:#?}",
        unit.diagnostics.items()
    );
    unit
}

fn error_codes(unit: &CheckedUnit) -> Vec<&str> {
    unit.diagnostics
        .items()
        .iter()
        .filter(|d| d.severity == "error")
        .map(|d| d.code.as_str())
        .collect()
}

fn warning_codes(unit: &CheckedUnit) -> Vec<&str> {
    unit.diagnostics
        .items()
        .iter()
        .filter(|d| d.severity == "warning")
        .map(|d| d.code.as_str())
        .collect()
}

fn first_error_span(unit: &CheckedUnit) -> (usize, usize) {
    let err = unit
        .diagnostics
        .items()
        .iter()
        .find(|d| d.severity == "error")
        .expect("expected at least one error");
    let primary = err.primary.as_deref().expect("expected primary span");
    (primary.start, primary.end)
}

#[test]
fn test_v2_c_sema_01_scoping_shadowing_and_redecl_merging() {
    let src = r#"
typedef int my_t;
enum { E_VAL = 10 };
int g = 1;
extern int arr[];
extern int arr[4];
extern int helper(int x);
extern int helper(int);
static _Thread_local int tls_var = 3;
extern inline __attribute__((gnu_inline)) int inl_fn(int a) { return a + 1; }

int shadow_test(void) {
    int my_t = 5;
    int g = 2;
    {
        int g = 3;
        return g + my_t + E_VAL;
    }
}
"#;
    let unit = check_ok(src, CStandard::Gnu11);

    let g_sym = unit.lookup_symbol("g").expect("global g");
    assert_eq!(g_sym.kind, SymbolKind::Var);
    assert!(g_sym.is_file_scope);

    let t_sym = unit.lookup_symbol("my_t").expect("typedef my_t");
    assert_eq!(t_sym.kind, SymbolKind::Typedef);

    let e_sym = unit.lookup_symbol("E_VAL").expect("enum E_VAL");
    assert_eq!(e_sym.kind, SymbolKind::EnumConst);
    assert_eq!(e_sym.const_val, Some(10));

    let arr_sym = unit.lookup_symbol("arr").expect("merged arr");
    assert_eq!(
        unit.types.get(arr_sym.ty).kind,
        CTypeKind::Array {
            elem: CTypeArena::INT,
            len: Some(4)
        }
    );

    let helper_sym = unit.lookup_symbol("helper").expect("helper");
    assert_eq!(helper_sym.kind, SymbolKind::Func);
    assert_eq!(helper_sym.storage, SymbolStorage::Extern);

    let tls_sym = unit.lookup_symbol("tls_var").expect("tls_var");
    assert_eq!(tls_sym.storage, SymbolStorage::Static);
    assert!(tls_sym.is_thread_local);

    let inl_sym = unit.lookup_symbol("inl_fn").expect("inl_fn");
    assert!(inl_sym.is_inline);
    assert!(inl_sym.is_gnu_inline);
}

#[test]
fn test_v2_c_sema_02_assign_mismatch_and_poisoned_locals() {
    let src = r#"
struct A { int x; };
struct B { int y; };

int f(void) {
    struct A a = { 1 };
    struct B b = a;
    int r = b.y + b.y + 1;
    struct A c;
    c = 42;
    return r;
}
"#;
    let unit = check_src(src, CStandard::C11);
    let errs: Vec<_> = unit
        .diagnostics
        .items()
        .iter()
        .filter(|d| d.severity == "error")
        .collect();
    assert!(
        errs.iter().all(|d| d.code == "E-C-TYPE"),
        "expected only E-C-TYPE, got: {errs:#?}"
    );
    // Exactly 2 errors: `struct B b = a;` and `c = 42;`.
    // Subsequent uses of poisoned local `b` (`b.y + b.y + 1`) must NOT emit extra errors.
    assert_eq!(
        errs.len(),
        2,
        "poisoned_locals must suppress cascade errors on `b`, got: {errs:#?}"
    );
}

#[test]
fn test_v2_c_sema_03_return_diagnostics() {
    let src = r#"
int nonvoid_bare(void) {
    return;
}

void void_with_val(void) {
    return 1;
}

struct S { int a; };
int wrong_ret_type(void) {
    struct S s = { 0 };
    return s;
}
"#;
    let unit = check_src(src, CStandard::C11);
    let codes = error_codes(&unit);
    assert_eq!(codes, vec!["E-C-TYPE", "E-C-TYPE", "E-C-TYPE"]);
}

#[test]
fn test_v2_c_sema_04_unused_warnings_and_exemptions() {
    let src = r#"
static void dtor(int *p) { (void)p; }

int main(int argc, char **argv) {
    int _ignored = 0;
    int attr_unused __attribute__((unused)) = 1;
    [[maybe_unused]] int c23_unused = 2;
    int cleaned __attribute__((cleanup(dtor))) = 3;
    return 0;
}

int clean_with_unused(int used_p, int dead_p, int _ok_p, int attr_p __attribute__((unused))) {
    int dead_local = 10;
    int _ok_local = 20;
    return used_p;
}

int buggy_func(int unused_in_err_fn) {
    int dead_in_err_fn = 1;
    return missing_ident;
}
"#;
    let unit = check_src(src, CStandard::Gnu23);
    assert_eq!(error_codes(&unit), vec!["E-C-UNDEF"]);
    let warns: Vec<_> = unit
        .diagnostics
        .items()
        .iter()
        .filter(|d| d.severity == "warning")
        .collect();
    let w_codes: Vec<&str> = warns.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        w_codes,
        vec!["W-UNUSED-PARAM", "W-UNUSED-LOCAL"],
        "unexpected warnings: {warns:#?}"
    );
    assert!(warns[0].message.contains("dead_p"), "{:#?}", warns[0]);
    assert!(warns[1].message.contains("dead_local"), "{:#?}", warns[1]);
}

#[test]
fn test_v2_c_sema_05_qualifier_checks() {
    let src = r#"
int f(void) {
    const int x = 5;
    x = 6;
    _Atomic(int[4]) bad_arr;
    _Atomic int ok_arr[4];
    int restrict r = 0;
    (void)bad_arr;
    (void)ok_arr;
    (void)r;
    return x;
}
"#;
    let unit = check_src(src, CStandard::C11);
    let codes = error_codes(&unit);
    assert_eq!(codes.len(), 3, "got: {:#?}", unit.diagnostics.items());
    assert!(codes.iter().all(|&c| c == "E-C-TYPE"));
}

#[test]
fn test_v2_c_sema_06_undeclared_did_you_mean() {
    let src = r#"
int f(int counter) {
    return countr;
}
"#;
    let unit = check_src(src, CStandard::C11);
    assert_eq!(error_codes(&unit), vec!["E-C-UNDEF"]);
    let msg = &unit.diagnostics.items()[0].message;
    let help = &unit.diagnostics.items()[0].help;
    assert!(
        msg.contains("counter") || help.iter().any(|h| h.contains("counter")),
        "expected suggestion for `counter`, got msg={msg:?}, help={help:?}"
    );
}

#[test]
fn test_v2_c_sema_07_packed_enums() {
    let src = r#"
enum _tlb { A = 9, B } __attribute__((__packed__));
enum S { N = -1, P = 1 } __attribute__((packed));
enum Wide { W0 = 0, W1 = 300 } __attribute__((packed));
enum Big { BIG = 5000000000LL };

_Static_assert(sizeof(enum _tlb) == 1, "packed unsigned enum must be 1 byte");
_Static_assert(sizeof(enum S) == 1, "packed signed enum must be 1 byte");
_Static_assert(sizeof(enum Wide) == 2, "packed 300 enum must be 2 bytes");
_Static_assert(sizeof(A) == sizeof(int), "enumerator fitting in int keeps int type");
_Static_assert(sizeof(N) == sizeof(int), "negative enumerator fitting in int keeps int type");
_Static_assert(_Generic(A, int: 1, default: 0) == 1, "A must have type int");
_Static_assert(_Generic(N, int: 1, default: 0) == 1, "N must have type int");
_Static_assert(sizeof(enum Big) == 8, "64-bit enum");
"#;
    let unit = check_ok(src, CStandard::Gnu11);

    let tlb = unit.enum_id(0).expect("enum _tlb");
    assert_eq!(unit.types.enum_info(tlb).underlying, CTypeArena::UCHAR);
    assert_eq!(
        unit.types.sizeof(unit.types.enum_info(tlb).underlying),
        Some(1)
    );

    let s = unit.enum_id(1).expect("enum S");
    assert_eq!(unit.types.enum_info(s).underlying, CTypeArena::SCHAR);
    assert_eq!(
        unit.types.sizeof(unit.types.enum_info(s).underlying),
        Some(1)
    );

    let a_sym = unit.lookup_symbol("A").expect("A");
    assert_eq!(a_sym.ty, CTypeArena::INT);
    let n_sym = unit.lookup_symbol("N").expect("N");
    assert_eq!(n_sym.ty, CTypeArena::INT);
}

#[test]
fn test_v2_c_sema_08_tentative_definitions() {
    // Valid: completed later (external and static)
    let _ = check_ok(
        "struct Foo; struct Foo x; struct Foo { int a; };",
        CStandard::C11,
    );
    let _ = check_ok(
        "struct Foo; static struct Foo x; struct Foo { int a; };",
        CStandard::C11,
    );
    // Valid: extern incomplete never defined
    let _ = check_ok("struct Foo; extern struct Foo x;", CStandard::C11);

    // Invalid: tentative never completed, span anchored at `x`
    let s1 = "struct Foo; struct Foo x;";
    let u1 = check_src(s1, CStandard::C11);
    assert_eq!(error_codes(&u1), vec!["E-C-TYPE"]);
    let (st, en) = first_error_span(&u1);
    assert_eq!(
        &s1[st..en],
        "x",
        "expected span at `x`, got {:?}",
        &s1[st..en]
    );

    // Invalid: tentative then extern — anchored at tentative `x`, NOT `extern`!
    let s2 = "struct Foo; struct Foo x; extern struct Foo x;";
    let u2 = check_src(s2, CStandard::C11);
    assert_eq!(error_codes(&u2), vec!["E-C-TYPE"]);
    let (st2, en2) = first_error_span(&u2);
    let expected2 = s2.find("x;").unwrap();
    assert_eq!(
        (st2, en2),
        (expected2, expected2 + 1),
        "expected span at tentative x ({expected2}), got ({st2}, {en2}) => {:?}",
        &s2[st2..en2]
    );

    // Invalid: extern then tentative — anchored at tentative `x`, NOT `extern`!
    let s3 = "struct Foo; extern struct Foo x; struct Foo x;";
    let u3 = check_src(s3, CStandard::C11);
    assert_eq!(error_codes(&u3), vec!["E-C-TYPE"]);
    let (st3, en3) = first_error_span(&u3);
    let expected3 = s3.rfind('x').unwrap();
    assert_eq!(
        (st3, en3),
        (expected3, expected3 + 1),
        "expected span at tentative x ({expected3}), got ({st3}, {en3}) => {:?}",
        &s3[st3..en3]
    );

    // Invalid: initialized incomplete record rejected immediately
    let s4 = "struct Foo; struct Foo x = { 0 }; struct Foo { int a; };";
    let u4 = check_src(s4, CStandard::C11);
    assert_eq!(error_codes(&u4), vec!["E-C-TYPE"]);
    let (st4, en4) = first_error_span(&u4);
    assert_eq!(&s4[st4..en4], "x");

    // Incomplete array tentative definitions
    let u_arr_ok = check_ok("int a[]; int a[4];", CStandard::C11);
    let a_sym = u_arr_ok.lookup_symbol("a").expect("a");
    assert_eq!(
        u_arr_ok.types.get(a_sym.ty).kind,
        CTypeKind::Array {
            elem: CTypeArena::INT,
            len: Some(4)
        }
    );

    let u_arr_def = check_ok("int b[];", CStandard::C11);
    let b_sym = u_arr_def.lookup_symbol("b").expect("b");
    assert_eq!(
        u_arr_def.types.get(b_sym.ty).kind,
        CTypeKind::Array {
            elem: CTypeArena::INT,
            len: Some(1)
        }
    );

    let u_arr_static = check_src("static int c[];", CStandard::C11);
    assert_eq!(error_codes(&u_arr_static), vec!["E-C-TYPE"]);
}

#[test]
fn test_v2_c_sema_09_empty_structs_std_vs_gnu() {
    let src = "struct Empty {}; _Static_assert(sizeof(struct Empty) == 0, \"zero size\");";
    let strict_c11 = check_src("struct Empty {};", CStandard::C11);
    assert_eq!(error_codes(&strict_c11), vec!["E-C-TYPE"]);

    let strict_c23 = check_src("struct Empty {};", CStandard::C23);
    assert_eq!(error_codes(&strict_c23), vec!["E-C-TYPE"]);

    let gnu11 = check_ok(src, CStandard::Gnu11);
    let rid = gnu11.record_id(0).expect("Empty record");
    assert_eq!(gnu11.types.record(rid).size, 0);

    let gnu23 = check_ok(src, CStandard::Gnu23);
    let rid2 = gnu23.record_id(0).expect("Empty record");
    assert_eq!(gnu23.types.record(rid2).size, 0);
}

#[test]
fn test_v2_c_sema_10_const_eval_and_static_assert() {
    let src = r#"
struct Inner { char pad; short s; };
struct Outer {
    int a;
    struct Inner inner;
    _Static_assert(sizeof(short) == 2, "short is 2 bytes");
};
enum { FIVE = 5 };

_Static_assert(((2 + 3) * 4 - 2) / 3 == 6, "arith");
_Static_assert((1 << 4) == 16 && (32 >> 2) == 8, "shift");
_Static_assert((0xF0 & 0x3C) == 0x30 && (0x0A | 0x05) == 0x0F && (0xFF ^ 0x0F) == 0xF0, "bit");
_Static_assert((0 && (1 / 0)) == 0, "short-circuit &&");
_Static_assert((1 || (1 / 0)) == 1, "short-circuit ||");
_Static_assert((FIVE > 3 ? 10 : (1 / 0)) == 10, "ternary");
_Static_assert((unsigned char)257 == 1, "cast");
_Static_assert(sizeof(int) == 4, "sizeof type");
_Static_assert(sizeof((char)0) == 1, "sizeof expr");
_Static_assert(_Alignof(double) == 8, "alignof type");
_Static_assert(__alignof__((short)0) == 2, "alignof expr");
_Static_assert(__builtin_offsetof(struct Outer, inner.s) == 6, "offsetof nested");
_Static_assert(__builtin_types_compatible_p(int, const int) == 1, "compat qual");
_Static_assert(__builtin_types_compatible_p(int, long) == 0, "incompat");
_Static_assert(__builtin_choose_expr(1, 42, (1 / 0)) == 42, "choose true");
_Static_assert(__builtin_choose_expr(0, (1 / 0), 7) == 7, "choose false");
_Static_assert(__builtin_constant_p(123) == 1, "constant_p");
_Static_assert(__builtin_expect(FIVE, 5) == 5, "expect");
_Static_assert(__builtin_clz(1u) == 31, "clz");
_Static_assert(__builtin_ctz(8u) == 3, "ctz");
_Static_assert(__builtin_ffs(8) == 4, "ffs");
_Static_assert(__builtin_popcount(0x55u) == 4, "popcount");
_Static_assert(__builtin_parity(7u) == 1, "parity");
_Static_assert(__builtin_bswap16(0x1234) == 0x3412, "bswap16");
_Static_assert(__builtin_bswap32(0x12345678u) == 0x78563412u, "bswap32");
_Static_assert(__builtin_bswap64(0x0102030405060708ULL) == 0x0807060504030201ULL, "bswap64");
"#;
    let _ = check_ok(src, CStandard::Gnu11);

    let fail_sa = check_src("_Static_assert(0, \"boom\");", CStandard::C11);
    assert_eq!(error_codes(&fail_sa), vec!["E-C-STATIC-ASSERT"]);
    assert!(fail_sa.diagnostics.items()[0].message.contains("boom"));

    let non_const = check_src(
        "int x = 1; void f(void) { _Static_assert(x, \"nope\"); }",
        CStandard::C11,
    );
    assert_eq!(error_codes(&non_const), vec!["E-C-CONST"]);
}

#[test]
fn test_v2_c_sema_11_generic_typeof_and_auto_type() {
    let src = r#"
int sample_fn(int a, double b) { return a + (int)b; }

int f(void) {
    const int cx = 7;
    typeof(cx) a = 1;
    typeof_unqual(cx) b = 2;
    typeof(struct NewTag *) p = 0;
    typeof(&sample_fn) fp = sample_fn;
    __auto_type inferred = 3 + 4;
    int g = _Generic(b, int: 10, double: 20, default: 30);
    _Static_assert(_Generic((double)0, int: 1, double: 2, default: 3) == 2, "generic double");
    _Static_assert(_Generic(inferred, int: 1, default: 0) == 1, "auto_type int");
    _Static_assert(_Generic(b, int: 1, default: 0) == 1, "typeof_unqual");
    (void)a;
    (void)p;
    return fp(g, 1.0);
}
"#;
    let unit = check_ok(src, CStandard::Gnu23);
    assert!(
        !unit.generic_selected.is_empty(),
        "expected _Generic selection recorded in generic_selected"
    );
    let _ = unit.const_values.get(&0);
}

#[test]
fn test_v2_c_sema_12_gnu_attributes() {
    let src = r#"
typedef int i64_m __attribute__((mode(DI)));
_Static_assert(sizeof(i64_m) == 8, "mode(DI)");

union tu { int *p; long l; } __attribute__((transparent_union));
struct aligned_s { char c; } __attribute__((aligned(16)));
_Static_assert(_Alignof(struct aligned_s) == 16, "aligned(16)");

__attribute__((visibility("hidden"), section(".custom"), weak, used, noreturn))
void special_fn(void) {
    for (;;) {}
}

__attribute__((constructor)) void init_fn(void) {}
__attribute__((destructor)) void fini_fn(void) {}

void target_fn(void) {}
void alias_fn(void) __attribute__((alias("target_fn")));

static void cleanup_cb(int *p) { (void)p; }
int use_cleanup(void) {
    int local __attribute__((cleanup(cleanup_cb))) = 0;
    return local;
}
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    let sp = unit.lookup_symbol("special_fn").expect("special_fn");
    assert_eq!(sp.visibility, Visibility::Hidden);
    assert_eq!(sp.section.as_deref(), Some(".custom"));
    assert!(sp.is_weak);
    assert!(sp.is_used);
    assert!(sp.is_noreturn);

    let ctor = unit.lookup_symbol("init_fn").expect("init_fn");
    assert!(ctor.is_constructor);
    let dtor = unit.lookup_symbol("fini_fn").expect("fini_fn");
    assert!(dtor.is_destructor);
    let al = unit.lookup_symbol("alias_fn").expect("alias_fn");
    assert_eq!(al.alias_target.as_deref(), Some("target_fn"));

    // Reject non-automatic cleanup var
    let bad_static = check_src(
        "static void cb(int *p){(void)p;} static int g __attribute__((cleanup(cb)));",
        CStandard::Gnu11,
    );
    assert_eq!(error_codes(&bad_static), vec!["E-C-SEMA"]);

    // Reject undeclared cleanup target
    let bad_undef = check_src(
        "void f(void) { int x __attribute__((cleanup(no_such_cb))) = 0; (void)x; }",
        CStandard::Gnu11,
    );
    assert_eq!(error_codes(&bad_undef), vec!["E-C-SEMA"]);

    // Reject non-function cleanup target
    let bad_nonfn = check_src(
        "int not_a_fn = 1; void f(void) { int x __attribute__((cleanup(not_a_fn))) = 0; (void)x; }",
        CStandard::Gnu11,
    );
    assert_eq!(error_codes(&bad_nonfn), vec!["E-C-SEMA"]);
}

#[test]
fn test_v2_c_sema_13_pragma_pack_and_visibility() {
    let src = r#"
#pragma pack(push, 1)
struct P1 { char a; int b; };
#pragma pack(push, 2)
struct P2 { char a; int b; };
#pragma pack(pop)
struct P1Again { char a; int b; };
#pragma pack(pop)
struct Natural { char a; int b; };

_Static_assert(sizeof(struct P1) == 5, "pack(1)");
_Static_assert(sizeof(struct P2) == 6, "pack(2)");
_Static_assert(sizeof(struct P1Again) == 5, "restored pack(1)");
_Static_assert(sizeof(struct Natural) == 8, "natural align");

#pragma GCC visibility push(hidden)
int hidden_sym = 1;
__attribute__((visibility("default"))) int default_override = 2;
#pragma GCC visibility pop
int normal_sym = 3;
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    assert_eq!(
        unit.lookup_symbol("hidden_sym").unwrap().visibility,
        Visibility::Hidden
    );
    assert_eq!(
        unit.lookup_symbol("default_override").unwrap().visibility,
        Visibility::Default
    );
    assert_eq!(
        unit.lookup_symbol("normal_sym").unwrap().visibility,
        Visibility::Default
    );
}

#[test]
fn test_v2_c_sema_14_macro_origin_attachment() {
    let src = r#"
#define BAD_ASSIGN(a, b) ((a) = (b))
struct A { int x; };
void f(void) {
    struct A a = { 0 };
    BAD_ASSIGN(a, 123);
}
"#;
    let unit = check_src(src, CStandard::C11);
    assert_eq!(error_codes(&unit), vec!["E-C-TYPE"]);
    let err = &unit.diagnostics.items()[0];
    assert!(
        err.related
            .iter()
            .any(|r| r.kind.as_deref() == Some("macro_definition")),
        "expected macro_definition related span, got: {:#?}",
        err.related
    );
}

#[test]
fn test_v2_c_sema_15_system_headers_smoke() {
    let src = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    uint64_t x = 42;
    void *p = malloc(sizeof(uint64_t));
    if (p) free(p);
    return (int)(x - 42);
}
"#;
    let t = target();
    let mut pp_cfg = PreprocConfig::new(t, CStandard::Gnu11);
    pp_cfg.system_include_dirs = default_sysroot_include_dirs(&t, None);
    let pp = preprocess("smoke.c", src, &pp_cfg, &FsHeaderProvider);
    assert!(
        !pp.diagnostics.has_errors(),
        "preproc errors on system headers: {:#?}",
        pp.diagnostics.items()
    );
    let parsed = parse_preprocessed_owned(pp.tokens, t, CStandard::Gnu11);
    assert!(
        !parsed.diagnostics.has_errors(),
        "parse errors on system headers: {:#?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, CStandard::Gnu11);
    sema_cfg.pragma_packs = pp.pragma_packs;
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "sema errors on system headers: {:#?}",
        checked
            .diagnostics
            .items()
            .iter()
            .filter(|d| d.severity == "error")
            .take(20)
            .collect::<Vec<_>>()
    );
}

// Keep unused imports check quiet if needed by verifying helper functions work.
#[test]
fn test_v2_c_sema_16_helpers_and_const_val_api() {
    let parsed = parse_c_source("t.c", "int x = 1;", target(), CStandard::C11);
    let checked = check_parsed(&parsed, &CSemaConfig::new(target(), CStandard::C11));
    assert!(!checked.diagnostics.has_errors());
    let _ = (
        ConstVal::Int(1),
        ExternalDecl::Empty(utiny_base::diagnostic::SourceSpan {
            file: "t.c".to_owned(),
            start: 0,
            end: 0,
        }),
        ExprKind::Nullptr,
        warning_codes(&checked),
    );
}
