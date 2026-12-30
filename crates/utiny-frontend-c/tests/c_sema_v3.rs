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
    merged.merge(parsed.diagnostics);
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
    assert_eq!(
        codes,
        vec![
            "E-TYPE-CONST-WRITE",
            "E-TYPE-ATOMIC-INVALID",
            "E-TYPE-RESTRICT-NON-PTR",
        ]
    );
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
    assert_eq!(error_codes(&strict_c11), vec!["E-TYPE-EMPTY-STRUCT"]);

    let strict_c23 = check_src("struct Empty {};", CStandard::C23);
    assert_eq!(error_codes(&strict_c23), vec!["E-TYPE-EMPTY-STRUCT"]);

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
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        t,
        CStandard::Gnu11,
    );
    assert!(
        parsed.diagnostics.is_empty(),
        "parse diagnostics on system headers: {:#?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, CStandard::Gnu11);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = extract_macro_origins(&pp.tokens);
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
    // Also exercise the single-shot `parse_and_check` entry point (P2 #33).
    let single = utiny_frontend_c::c_v2::parse_and_check(
        "single.c",
        "int add(int a, int b) { return a + b; }",
        t,
        CStandard::Gnu11,
    );
    assert!(
        single.diagnostics.is_empty(),
        "parse_and_check diagnostics: {:#?}",
        single.diagnostics.items()
    );
}

// Keep unused imports check quiet if needed by verifying helper functions work.
#[test]
fn test_v2_c_sema_16_helpers_and_const_val_api() {
    let parsed = parse_c_source("t.c", "int x = 1;", target(), CStandard::C11);
    let checked = check_parsed(&parsed, &CSemaConfig::new(target(), CStandard::C11));
    assert!(!checked.diagnostics.has_errors());
    let _ = parse_preprocessed_owned;
    let _ = (
        ConstVal::Int(1),
        ExternalDecl::Empty(utiny_frontend_c::c_v2::span::CSpan::empty()),
        ExprKind::Nullptr,
        warning_codes(&checked),
    );
}

// ============================================================================
// Adversarial review regression tests (P0 #1-#7, P1 #8-#20, P2 #23/#28/#31/#32)
// ============================================================================

#[test]
fn test_v2_c_sema_17_p0_01_self_referencing_enum() {
    let src = r#"
enum E { A = 1, B = A + 1, C = B << 1 };
_Static_assert(C == 4, "C must be 4");
"#;
    let unit = check_ok(src, CStandard::C11);
    assert_eq!(unit.lookup_symbol("A").unwrap().const_val, Some(1));
    assert_eq!(unit.lookup_symbol("B").unwrap().const_val, Some(2));
    assert_eq!(unit.lookup_symbol("C").unwrap().const_val, Some(4));
}

#[test]
fn test_v2_c_sema_18_p0_02_nested_tagged_struct_no_anon_field() {
    let src = r#"
struct Outer { struct Inner { int a; }; int x; };
_Static_assert(sizeof(struct Outer) == 4, "tagged Inner must not become anon field");
struct Outer2 { struct Fwd; int x; };
_Static_assert(sizeof(struct Outer2) == 4, "forward tag must not become anon field");
"#;
    let unit = check_ok(src, CStandard::C11);
    let outer = unit.record_id(0).expect("Outer");
    assert_eq!(unit.types.record(outer).fields.len(), 1);
    assert_eq!(unit.types.record(outer).size, 4);
    let outer2 = unit.record_id(2).expect("Outer2");
    assert_eq!(unit.types.record(outer2).fields.len(), 1);
    assert_eq!(unit.types.record(outer2).size, 4);
}

#[test]
fn test_v2_c_sema_19_p0_03_width_aware_const_arith() {
    let src = r#"
_Static_assert((~0U) == 0xFFFFFFFFU, "~0U");
_Static_assert((~0ULL) == 0xFFFFFFFFFFFFFFFFULL, "~0ULL");
_Static_assert((0U - 1) == 0xFFFFFFFFU, "0U - 1");
_Static_assert(((-1) / 2U) == 0x7FFFFFFFU, "(-1) / 2U");
_Static_assert(((-1) % 100U) == 95U, "(-1) % 100U");
_Static_assert((1U << 32) == 0U, "1U << 32");
"#;
    let _ = check_ok(src, CStandard::Gnu11);
}

#[test]
fn test_v2_c_sema_20_p0_04_param_scope_pack_and_tag_no_leak() {
    let src = r#"
void f(
#pragma pack(push, 1)
    struct P1 { char a; int b; } p1,
#pragma pack(pop)
    struct P2 { char a; int b; } p2
) {
    _Static_assert(sizeof(p1) == 5 && sizeof(p2) == 8, "param pragma pack");
}

void g(struct Q { int a; } q) {
    struct Q q2 = q;
    (void)q2;
}
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    assert!(
        !unit.file_tags.contains_key("Q"),
        "param tag `struct Q` must not leak into file scope: {:?}",
        unit.file_tags
    );
    let q_count = unit
        .record_ids
        .iter()
        .flatten()
        .filter(|&&rid| unit.types.record(rid).tag.as_deref() == Some("Q"))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    assert_eq!(q_count, 1, "expected exactly 1 RecordId for `struct Q`");
}

#[test]
fn test_v2_c_sema_21_p0_05_designator_index_overflow_no_panic() {
    let src = "int a[] = { [18446744073709551615ULL] = 1 };";
    let unit = check_src(src, CStandard::C11);
    assert!(
        error_codes(&unit).contains(&"E-C-TYPE"),
        "expected E-C-TYPE for overflowing designator index, got: {:#?}",
        unit.diagnostics.items()
    );
}

#[test]
fn test_v2_c_sema_22_p0_06_no_double_eval_in_sizeof() {
    let u1 = check_src(
        "int f(void) { return (int)sizeof(missing_var); }",
        CStandard::C11,
    );
    assert_eq!(
        error_codes(&u1),
        vec!["E-C-UNDEF"],
        "sizeof(missing_var) must emit EXACTLY 1 E-C-UNDEF, got: {:#?}",
        u1.diagnostics.items()
    );

    let u2 = check_src(
        "int f(void) { return (int)sizeof(struct S { _Static_assert(0, \"x\"); int a; }); }",
        CStandard::C11,
    );
    assert_eq!(
        error_codes(&u2),
        vec!["E-C-STATIC-ASSERT"],
        "sizeof(struct with failing _Static_assert) must emit EXACTLY 1 error, got: {:#?}",
        u2.diagnostics.items()
    );

    let u3 = check_ok(
        "int f(void) { return (int)sizeof(enum { A = 1 }); }",
        CStandard::C11,
    );
    let a_syms: Vec<_> = u3.symbols.iter().filter(|s| s.name == "A").collect();
    assert_eq!(
        a_syms.len(),
        1,
        "enum variant A must be defined once, got: {a_syms:#?}"
    );
}

#[test]
fn test_v2_c_sema_23_p0_07_depth_guards_emit_depth_01() {
    let depth = 320usize;

    // 1. Deep initializer list
    let init_src = format!(
        "void f(void) {{ int x = {}0{}; (void)x; }}",
        "{".repeat(depth),
        "}".repeat(depth)
    );
    let u_init = check_src(&init_src, CStandard::C11);
    assert!(
        error_codes(&u_init).contains(&"E-C-DEPTH-01"),
        "deep init must emit E-C-DEPTH-01, got: {:?}",
        error_codes(&u_init)
    );

    // 2. Deep null-ptr check
    let null_src = format!(
        "void f(void) {{ void *p = {}0{}; (void)p; }}",
        "(".repeat(depth),
        ")".repeat(depth)
    );
    let u_null = check_src(&null_src, CStandard::C11);
    assert!(
        error_codes(&u_null).contains(&"E-C-DEPTH-01"),
        "deep null-ptr check must emit E-C-DEPTH-01, got: {:?}",
        error_codes(&u_null)
    );

    // 3. Deep if/if/if chain
    let if_src = format!("void f(int c) {{ {} (void)c; }}", "if (c) ".repeat(depth));
    let u_if = check_src(&if_src, CStandard::C11);
    assert!(
        error_codes(&u_if).contains(&"E-C-DEPTH-01"),
        "deep if chain must emit E-C-DEPTH-01, got: {:?}",
        error_codes(&u_if)
    );

    // 4. Deep pointer declarator
    let ptr_src = format!("int {}p;", "*".repeat(depth));
    let u_ptr = check_src(&ptr_src, CStandard::C11);
    assert!(
        error_codes(&u_ptr).contains(&"E-C-DEPTH-01"),
        "deep pointer declarator must emit E-C-DEPTH-01, got: {:?}",
        error_codes(&u_ptr)
    );
}

#[test]
fn test_v2_c_sema_24_p1_08_int_literal_and_enum_signedness() {
    let src = r#"
enum E { HIGH = 0x80000000U };
_Static_assert((HIGH > -1) == 0, "HIGH is unsigned int");
_Static_assert((0xFFFFFFFFFFFFFFFF > -1) == 0, "unsuffixed hex is unsigned long on LP64");
_Static_assert(_Generic(2147483648, long: 1, default: 0) == 1, "decimal 2147483648 is long on LP64");
"#;
    let _ = check_ok(src, CStandard::C11);
}

#[test]
fn test_v2_c_sema_25_p1_09_conflicting_redecls_and_block_extern() {
    let u1 = check_src("int foo(void) { return 1; } int foo;", CStandard::C11);
    assert!(!error_codes(&u1).is_empty(), "func/var conflict must error");

    let u2 = check_src("int x; double x;", CStandard::C11);
    assert!(
        !error_codes(&u2).is_empty(),
        "int/double conflict must error"
    );

    let u3 = check_src("int g; static int g;", CStandard::C11);
    assert!(
        !error_codes(&u3).is_empty(),
        "non-static then static must error"
    );

    let u4 = check_src("struct S { int x; }; struct S { int y; };", CStandard::C11);
    assert!(
        !error_codes(&u4).is_empty(),
        "duplicate struct def must error"
    );

    let u5 = check_src("enum E { A = 1 }; enum E { B = 2 };", CStandard::C11);
    assert!(
        !error_codes(&u5).is_empty(),
        "duplicate enum def must error"
    );

    // Block-scope extern links to file-scope SymbolId and checks type compatibility
    let u_link = check_ok(
        "int g; int f(void) { extern int g; return g; }",
        CStandard::C11,
    );
    let file_g = u_link.file_symbols["g"];
    let ret_expr_syms: Vec<_> = u_link.expr_symbols.iter().flatten().copied().collect();
    assert!(
        ret_expr_syms.contains(&file_g),
        "block-scope extern must link to file-scope g ({file_g:?}), got {ret_expr_syms:?}"
    );

    let u_bad_ext = check_src(
        "int g; int f(void) { extern double g; return 0; }",
        CStandard::C11,
    );
    assert!(
        !error_codes(&u_bad_ext).is_empty(),
        "incompatible block-scope extern must error"
    );
}

#[test]
fn test_v2_c_sema_26_p1_10_side_tables_complete_for_lower() {
    let src = r#"
int g = 10;
int foo(int a, int b) {
    int x = 1, y = 2, z = 3;
    {
        int x = 99;
        g = x + y + z + a + b;
    }
    _Static_assert(1 + 2 == 3, "const expr types");
    return x + g;
}
"#;
    let parsed = parse_c_source("st.c", src, target(), CStandard::C11);
    let checked = check_parsed(&parsed, &CSemaConfig::new(target(), CStandard::C11));
    assert!(
        !checked.diagnostics.has_errors(),
        "{:#?}",
        checked.diagnostics.items()
    );

    // Find `foo` FuncDef and verify param_symbols.
    let fdef = parsed
        .tu
        .decls
        .iter()
        .find_map(|d| match d {
            ExternalDecl::FuncDef(f) => Some(f),
            _ => None,
        })
        .expect("foo");
    let params = checked
        .param_symbols
        .get(&(fdef.decl_id as u32))
        .expect("param_symbols for foo");
    assert_eq!(params.len(), 2);
    assert_eq!(checked.symbols[params[0].0 as usize].name, "a");
    assert_eq!(checked.symbols[params[1].0 as usize].name, "b");

    // Verify `int x = 1, y = 2, z = 3;` exposes all 3 symbols in `init_decl_symbols`.
    let stmt_items = match &fdef.body {
        utiny_frontend_c::c_v2::Stmt::Compound(items, _) => items,
        _ => panic!("expected compound body"),
    };
    let xyz_decl = match &stmt_items[0] {
        utiny_frontend_c::c_v2::BlockItem::Decl(d) => d,
        _ => panic!("expected decl"),
    };
    let xyz_syms = checked
        .init_decl_symbols
        .get(&(xyz_decl.decl_id as u32))
        .expect("init_decl_symbols");
    assert_eq!(xyz_syms.len(), 3);
    assert_eq!(checked.symbols[xyz_syms[0].unwrap().0 as usize].name, "x");
    assert_eq!(checked.symbols[xyz_syms[1].unwrap().0 as usize].name, "y");
    assert_eq!(checked.symbols[xyz_syms[2].unwrap().0 as usize].name, "z");

    // Verify shadowed `x` resolves to distinct SymbolIds in `expr_symbols`.
    let x_ids: std::collections::BTreeSet<_> = checked
        .expr_symbols
        .iter()
        .flatten()
        .filter(|&&sid| checked.symbols[sid.0 as usize].name == "x")
        .copied()
        .collect();
    assert_eq!(x_ids.len(), 2, "expected outer and inner x SymbolIds");

    // Verify constant expression in `_Static_assert(1 + 2 == 3, ...)` has expr_types populated.
    let sa = match &stmt_items[2] {
        utiny_frontend_c::c_v2::BlockItem::StaticAssert(sa) => sa,
        _ => panic!("expected static assert"),
    };
    assert_eq!(checked.expr_type(sa.cond.expr_id), CTypeArena::INT);
}

#[test]
fn test_v2_c_sema_27_p1_11_kr_params() {
    let src = r#"
int kr(a, b)
int a;
int b[];
{
    _Static_assert(sizeof(b) == 8, "K&R array param decays to ptr");
    return a + (int)sizeof(b);
}
int kr_unused(x)
int x;
{
    return 0;
}
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    let kr = unit.lookup_symbol("kr").expect("kr");
    match &unit.types.get(kr.ty).kind {
        CTypeKind::Func { params, .. } => {
            assert_eq!(params.len(), 2);
            assert_eq!(params[0], CTypeArena::INT);
            assert_eq!(
                unit.types.get(params[1]).kind,
                CTypeKind::Ptr(CTypeArena::INT)
            );
        }
        other => panic!("expected Func, got {other:?}"),
    }
    assert_eq!(
        warning_codes(&unit),
        vec!["W-UNUSED-PARAM"],
        "unused K&R param must emit W-UNUSED-PARAM, not W-UNUSED-LOCAL"
    );
}

#[test]
fn test_v2_c_sema_28_p1_12_initializers_designators_and_wide_strings() {
    // Reject mismatched record inside struct initializer list
    let bad = check_src(
        "struct A { int x; }; struct B { int y; }; void f(void) { struct A a = { 1 }; struct B b = { a }; (void)b; }",
        CStandard::C11,
    );
    assert!(
        error_codes(&bad).contains(&"E-C-TYPE"),
        "struct B b = {{ a }} must be rejected, got: {:#?}",
        bad.diagnostics.items()
    );

    // Designator::Field, IndexRange, braced string, wide strings code units
    let src = r#"
struct S { int x; int y; };
struct S s = { .y = 2, .x = 1 };
int range_arr[] = { [1 ... 4] = 7 };
char braced_str[] = { "hello" };
_Static_assert(sizeof(range_arr) == 20, "range_arr has 5 ints");
_Static_assert(sizeof(braced_str) == 6, "braced string length 6");
_Static_assert(sizeof(L"hi") == 12, "L\"hi\" is 3 wchar_t (12 bytes on LP64)");
_Static_assert(sizeof(L"\u00e9") == 8, "L\"é\" is 2 wchar_t (8 bytes)");
_Static_assert(sizeof(u"hi") == 6, "u\"hi\" is 3 char16_t (6 bytes)");
_Static_assert(sizeof(u"\U0001F600") == 6, "surrogate pair is 3 char16_t (6 bytes)");
_Static_assert(sizeof(U"\U0001F600") == 8, "UTF-32 scalar is 2 char32_t (8 bytes)");
"#;
    let _ = check_ok(src, CStandard::Gnu11);
}

#[test]
fn test_v2_c_sema_29_p1_13_choose_expr_and_generic_lvalue_const() {
    let ok_src = r#"
void f(void) {
    int arr1[4];
    int arr2[8];
    _Static_assert(sizeof(__builtin_choose_expr(1, arr1, arr2)) == 16, "choose_expr keeps array type");
    _Static_assert(sizeof(_Generic(0, int: arr1, default: arr2)) == 16, "_Generic keeps array type");
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let bad_choose = check_src(
        "void f(void) { const int cx = 0; int cy = 1; __builtin_choose_expr(1, cx, cy) = 5; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&bad_choose).contains(&"E-TYPE-CONST-WRITE"),
        "assign to const via __builtin_choose_expr must error"
    );

    let bad_generic = check_src(
        "void f(void) { const int cx = 0; _Generic(0, int: cx) = 5; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&bad_generic).contains(&"E-TYPE-CONST-WRITE"),
        "assign to const via _Generic must error"
    );

    let non_const = check_src(
        "int f(int c) { return __builtin_choose_expr(c, 1, 2); }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&non_const).contains(&"E-C-CONST"),
        "non-const cond in __builtin_choose_expr must emit E-C-CONST, got: {:?}",
        error_codes(&non_const)
    );
}

#[test]
fn test_v2_c_sema_30_p1_14_gnu_void_extensions() {
    let src = r#"
void g(void);
void f1(void) { return (void)0; }
void f2(void) { return g(); }
_Static_assert(sizeof(void) == 1, "GNU sizeof(void) == 1");
"#;
    let _ = check_ok(src, CStandard::Gnu11);
    let _ = check_ok(src, CStandard::Gnu23);
}

#[test]
fn test_v2_c_sema_31_p1_15_clzl_target_width() {
    let src = "_Static_assert(__builtin_clzl(1UL) == EXPECTED, \"clzl\");";
    let t64 = TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
    let pp64 = preprocess(
        "t64.c",
        &src.replace("EXPECTED", "63"),
        &PreprocConfig::new(t64, CStandard::Gnu11),
        &MemoryHeaderProvider::default(),
    );
    let p64 = parse_preprocessed_owned(pp64.tokens, t64, CStandard::Gnu11);
    let c64 = check_parsed(&p64, &CSemaConfig::new(t64, CStandard::Gnu11));
    assert!(
        !c64.diagnostics.has_errors(),
        "{:#?}",
        c64.diagnostics.items()
    );

    let t32 = TargetSpec::from_triple("wasm32-unknown-unknown").unwrap();
    let pp32 = preprocess(
        "t32.c",
        &src.replace("EXPECTED", "31"),
        &PreprocConfig::new(t32, CStandard::Gnu11),
        &MemoryHeaderProvider::default(),
    );
    let p32 = parse_preprocessed_owned(pp32.tokens, t32, CStandard::Gnu11);
    let c32 = check_parsed(&p32, &CSemaConfig::new(t32, CStandard::Gnu11));
    assert!(
        !c32.diagnostics.has_errors(),
        "{:#?}",
        c32.diagnostics.items()
    );
}

#[test]
fn test_v2_c_sema_32_p1_16_used_and_block_extern_no_unused_warning() {
    let src = r#"
void f(void) {
    static int tbl[] __attribute__((used)) = { 1 };
    extern int ext;
}
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    assert!(
        warning_codes(&unit).is_empty(),
        "expected no unused warnings, got: {:#?}",
        unit.diagnostics.items()
    );
}

#[test]
fn test_v2_c_sema_33_p1_17_pragma_pack_bitfield_storage_unit_bounds() {
    let src = r#"
#pragma pack(push, 2)
struct BF { char a; int b : 4; };
#pragma pack(pop)
_Static_assert(sizeof(struct BF) == 2, "pack(2) bitfield struct size");
"#;
    let unit = check_ok(src, CStandard::Gnu11);
    let rid = unit.record_id(0).expect("BF");
    let rec = unit.types.record(rid);
    assert_eq!(rec.size, 2);
    let fb = rec
        .fields
        .iter()
        .find(|f| f.name.as_deref() == Some("b"))
        .unwrap();
    let su = fb.storage_unit_bytes.expect("bitfield storage_unit_bytes");
    assert!(
        fb.byte_offset + su <= rec.size && su <= 2,
        "bitfield storage_unit_bytes OOB: byte_offset={}, su={}, size={}",
        fb.byte_offset,
        su,
        rec.size
    );
}

#[test]
fn test_v2_c_sema_34_p1_18_to_20_elvis_compat_bitint() {
    let src = r#"
void f(void) {
    int arr[4];
    _Static_assert(_Generic(arr ?: 0, int *: 1, default: 0) == 1, "elvis decays array");
}
_Static_assert(__builtin_types_compatible_p(const int[4], int[4]) == 1, "const array compat");
_Static_assert((unsigned _BitInt(3))255 == 7, "unsigned _BitInt(3) mask");
"#;
    let _ = check_ok(src, CStandard::Gnu23);
}

#[test]
fn test_v2_c_sema_35_p2_quick_fixes() {
    // P2 #23: ({ label: 42; }) returns INT
    let u23 = check_ok(
        "int f(void) { int x = ({ label: 42; }); return x; } _Static_assert(_Generic(({ label: 42; }), int: 1, default: 0) == 1, \"\");",
        CStandard::Gnu11,
    );
    let _ = u23;

    // P2 #28: __builtin_offsetof rejects bitfield
    let u28 = check_src(
        "struct BF { int a : 3; }; _Static_assert(__builtin_offsetof(struct BF, a) == 0, \"\");",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&u28).contains(&"E-C-TYPE"),
        "__builtin_offsetof on bitfield must fail with E-C-TYPE, got: {:#?}",
        u28.diagnostics.items()
    );

    // P2 #31: arr++ rejected
    let u31 = check_src("void f(void) { int arr[4]; arr++; }", CStandard::C11);
    assert!(
        error_codes(&u31).contains(&"E-C-TYPE"),
        "arr++ must be rejected with E-C-TYPE, got: {:#?}",
        u31.diagnostics.items()
    );

    // P2 #32: '\\xff' == -1 on signed-char target
    let _ = check_ok(
        "_Static_assert('\\xff' == -1, \"signed char\");",
        CStandard::C11,
    );
}

#[test]
fn test_v2_m3d_flow_sensitive_null_deref_and_uint128() {
    // cJSON_Duplicate_rec pattern: next starts NULL, checked with `if (next != NULL)`
    // and updated inside the loop. Must NOT trigger E-CHECK-NULL-DEREF.
    let ok_src = r#"
struct Node { struct Node *next; struct Node *prev; struct Node *child; int v; };
struct Node *dup(struct Node *item, struct Node *alloc_fn(void)) {
    struct Node *newitem = alloc_fn();
    struct Node *child = item->child;
    struct Node *next = (void *)0;
    struct Node *newchild = (void *)0;
    if (!newitem) { goto fail; }
    while (child != (void *)0) {
        newchild = alloc_fn();
        if (!newchild) { goto fail; }
        if (next != (void *)0) {
            next->next = newchild;
            newchild->prev = next;
            next = newchild;
        } else {
            newitem->child = newchild;
            next = newchild;
        }
        child = child->next;
    }
    return newitem;
fail:
    return (void *)0;
}
int guarded_checks(struct Node *p, int cond, struct Node *fallback) {
    struct Node *q = (void *)0;
    int r = 0;
    if (q != (void *)0) { r += q->v; }
    if (q) { r += q->v; }
    if (q != (void *)0 && q->v) { r += 1; }
    if (q == (void *)0 || q->v) { r += 1; }
    if (cond) { q = fallback; }
    if (p) { r += p->v; }
    struct Node *s = (void *)0;
    if (!s) { return r; }
    r += s->v;
    return r;
}
unsigned long long mul_hi(unsigned long long lhs, unsigned long long rhs) {
    __uint128_t const product = (__uint128_t)lhs * (__uint128_t)rhs;
    return (unsigned long long)(product >> 64);
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    // True positive must still be rejected.
    let bad_src = r#"
struct Node { int v; };
void bad(void) {
    struct Node *q = (void *)0;
    q->v = 1;
}
"#;
    let bad = check_src(bad_src, CStandard::Gnu11);
    assert!(
        error_codes(&bad).contains(&"E-CHECK-NULL-DEREF"),
        "guaranteed null deref must still emit E-CHECK-NULL-DEREF, got: {:#?}",
        bad.diagnostics.items()
    );
}

#[test]
fn test_v2_3a2_03_do_while_definite_exit() {
    // TEST-V2-3A2-03: RC3 — Stmt::DoWhile in stmt_definitely_exits & stmt_exits_or_jumps.
    let ok_src = r#"
int always_returns(int c) {
    do {
        if (c) {
            return 0;
        } else {
            return 1;
        }
    } while (0);
}
int infinite_do(void) {
    do {
    } while (1);
}
int null_ptr_guard(void) {
    int *p = (void *)0;
    int r = 0;
    do {
        if (p) {
            break;
        }
        return 1;
    } while (0);
    return r;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let bad_src = r#"
int may_break(int c) {
    do {
        if (c) {
            break;
        }
        return 1;
    } while (0);
}
"#;
    let bad = check_src(bad_src, CStandard::Gnu11);
    assert!(
        error_codes(&bad).contains(&"E-CHECK-MISSING-RETURN"),
        "do-while with break must still emit E-CHECK-MISSING-RETURN, got: {:#?}",
        bad.diagnostics.items()
    );
}

#[test]
fn test_v2_3a2_04_uninit_dataflow_precision() {
    // TEST-V2-3A2-04: RC4 — unevaluated operands, paren LHS & for body-before-step,
    // switch break-path join, and goto->label join.
    let ok_src = r#"
struct Node {
    struct Node *next;
    int val;
};
extern int get_step(void);
extern int fail_code(void);
extern int use_int(int x);

int ok_unevaluated(int c) {
    int *uninit_p;
    unsigned long s1 = sizeof(*uninit_p);
    unsigned long s2 = _Alignof(*uninit_p);
    int g = _Generic(*uninit_p, int: 1, default: 2);
    __typeof__(*uninit_p) v = 3;
    (void)c;
    return (int)(s1 + s2) + g + v;
}

int ok_paren_and_for(struct Node *head, int n) {
    struct Node *q;
    struct Node *tmp;
    int acc = 0;
    for ((q) = head; q != (void *)0; q = tmp) {
        tmp = q->next;
        acc += q->val;
    }
    int step_v;
    for (int i = 0; i < n; i += step_v) {
        step_v = get_step();
        acc += step_v;
    }
    return acc;
}

int ok_switch_join(int kind) {
    int out;
    switch (kind) {
    case 0:
        return -1;
    case 1:
        out = 10;
        break;
    default:
        out = 20;
        break;
    }
    return out;
}

int ok_switch_case_last_returns(int kind) {
    int out;
    switch (kind) {
    case 1:
        out = 10;
        break;
    default:
        out = 20;
        break;
    case 0:
        return -1;
    }
    return out;
}

int ok_goto_label_join(void) {
    int err;
    if ((err = fail_code())) {
        goto fail;
    }
    return 0;
fail:
    return err;
}

int ok_uneval_null_deref(void) {
    struct Node *p = (void *)0;
    return (int)sizeof(*p) + (int)sizeof(p->val);
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    // Negative 1: side-effecting expression inside sizeof does NOT initialize x.
    let bad_sizeof = r#"
int bad_sizeof_assign(void) {
    int x;
    (void)sizeof(x = 1);
    return x;
}
"#;
    let r1 = check_src(bad_sizeof, CStandard::Gnu11);
    assert!(
        error_codes(&r1).contains(&"E-CHECK-UNINIT-READ"),
        "sizeof(x = 1); return x; must still emit E-CHECK-UNINIT-READ, got: {:#?}",
        r1.diagnostics.items()
    );

    // Negative 2: switch break arm missing initialization.
    let bad_switch = r#"
int bad_switch_arm(int k) {
    int out;
    switch (k) {
    case 1:
        out = 10;
        break;
    default:
        break;
    }
    return out;
}
"#;
    let r2_c11 = check_src(bad_switch, CStandard::C11);
    assert!(
        error_codes(&r2_c11).contains(&"E-CHECK-UNINIT-READ"),
        "switch break arm missing init under C11 must emit E-CHECK-UNINIT-READ, got: {:#?}",
        r2_c11.diagnostics.items()
    );
    let r2 = check_src(bad_switch, CStandard::Gnu11);
    assert!(
        !error_codes(&r2).contains(&"E-CHECK-UNINIT-READ")
            && warning_codes(&r2).contains(&"W-CHECK-MAYBE-UNINIT"),
        "switch break arm missing init under Gnu11 must emit W-CHECK-MAYBE-UNINIT warning, got: {:#?}",
        r2.diagnostics.items()
    );

    // Negative 3: goto fail path missing initialization (even though fallthrough inits err).
    let bad_goto = r#"
int bad_goto_path(int c) {
    int err;
    if (c) {
        goto fail;
    }
    err = 1;
fail:
    return err;
}
"#;
    let r3_c11 = check_src(bad_goto, CStandard::C11);
    assert!(
        error_codes(&r3_c11).contains(&"E-CHECK-UNINIT-READ"),
        "goto path missing init under C11 must emit E-CHECK-UNINIT-READ, got: {:#?}",
        r3_c11.diagnostics.items()
    );
    let r3 = check_src(bad_goto, CStandard::Gnu11);
    assert!(
        !error_codes(&r3).contains(&"E-CHECK-UNINIT-READ")
            && warning_codes(&r3).contains(&"W-CHECK-MAYBE-UNINIT"),
        "goto path missing init under Gnu11 must emit W-CHECK-MAYBE-UNINIT warning, got: {:#?}",
        r3.diagnostics.items()
    );
}

#[test]
fn test_v2_3a2_06_for_forever_and_correlated_goto_edges() {
    // TEST-V2-3A2-06: Stage-2 libuv core.c (for(;;) break-path join) and
    // linux.c (correlated sentinel goto->label refinement).
    let ok_src = r#"
extern void *my_alloc(unsigned long n);
extern void my_free(void *p);
extern int fill_entry(void *buf, void **out);
extern void unmap_buf(void *p, unsigned long len);

int core_style_loop(void) {
    void *result;
    void *buf;
    unsigned long bufsize;
    int r;
    for (bufsize = 2000;; bufsize *= 2) {
        buf = my_alloc(bufsize);
        if (buf == (void *)0) {
            return -1;
        }
        do {
            r = fill_entry(buf, &result);
        } while (r == 4);
        if (r != 0 || result == (void *)0) {
            my_free(buf);
        }
        if (r != 34) {
            break;
        }
    }
    if (r != 0) {
        return r;
    }
    if (result == (void *)0) {
        return -2;
    }
    my_free(buf);
    return 0;
}

void linux_style_goto_cleanup(int feat, int epoll_err) {
    unsigned long maxlen;
    unsigned long sqelen;
    char *sq;
    char *sqe;
    sq = (void *)-1;
    sqe = (void *)-1;
    if (!feat) {
        goto fail;
    }
    if (feat == 1) {
        goto fail;
    }
    maxlen = 64;
    sqelen = 128;
    sq = my_alloc(maxlen);
    sqe = my_alloc(sqelen);
    if (sq == (void *)-1 || sqe == (void *)-1) {
        goto fail;
    }
    if (epoll_err) {
        goto fail;
    }
    return;
fail:
    if (sq != (void *)-1) {
        unmap_buf(sq, maxlen);
    }
    if (sqe != (void *)-1) {
        unmap_buf(sqe, sqelen);
    }
}

struct ErrInfo {
    const unsigned char *json;
    unsigned long pos;
};
extern void consume_ptr(const char *p);

int cjson_style_post_label_local(const char *value, const char **out_end, int flag) {
    if (flag) {
        goto fail;
    }
    return 0;
fail:
    if (value != (void *)0) {
        struct ErrInfo local_error;
        local_error.json = (const unsigned char *)value;
        local_error.pos = 0;
        if (out_end != (void *)0) {
            *out_end = (const char *)local_error.json + local_error.pos;
        }
        consume_ptr((const char *)local_error.json);
    }
    return -1;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    // Negative 1: for(;;) where one break path fails to initialize x.
    let bad_forever = r#"
int bad_for_forever(int c) {
    int x;
    for (;;) {
        if (c) {
            break;
        }
        x = 1;
        break;
    }
    return x;
}
"#;
    let r1_c11 = check_src(bad_forever, CStandard::C11);
    assert!(
        error_codes(&r1_c11).contains(&"E-CHECK-UNINIT-READ"),
        "for(;;) with uninit break path under C11 must emit E-CHECK-UNINIT-READ, got: {:#?}",
        r1_c11.diagnostics.items()
    );
    let r1 = check_src(bad_forever, CStandard::Gnu11);
    assert!(
        !error_codes(&r1).contains(&"E-CHECK-UNINIT-READ")
            && warning_codes(&r1).contains(&"W-CHECK-MAYBE-UNINIT"),
        "for(;;) with uninit break path under Gnu11 must emit W-CHECK-MAYBE-UNINIT warning, got: {:#?}",
        r1.diagnostics.items()
    );

    // Negative 2: unguarded read at fail: when an incoming goto lacks init.
    let bad_unguarded = r#"
extern void *my_alloc(unsigned long n);
extern void unmap_buf(void *p, unsigned long len);
void bad_goto_unguarded(int feat) {
    unsigned long maxlen;
    char *sq = (void *)-1;
    if (!feat) {
        goto fail;
    }
    maxlen = 64;
    sq = my_alloc(maxlen);
fail:
    unmap_buf(sq, maxlen);
}
"#;
    let r2_c11 = check_src(bad_unguarded, CStandard::C11);
    assert!(
        error_codes(&r2_c11).contains(&"E-CHECK-UNINIT-READ"),
        "unguarded read after goto fail under C11 must emit E-CHECK-UNINIT-READ, got: {:#?}",
        r2_c11.diagnostics.items()
    );
    let r2 = check_src(bad_unguarded, CStandard::Gnu11);
    assert!(
        !error_codes(&r2).contains(&"E-CHECK-UNINIT-READ")
            && warning_codes(&r2).contains(&"W-CHECK-MAYBE-UNINIT"),
        "unguarded read after goto fail under Gnu11 must emit W-CHECK-MAYBE-UNINIT warning, got: {:#?}",
        r2.diagnostics.items()
    );
}

#[test]
fn test_v2_3a2_07_review_p1_soundness_counterexamples() {
    // TEST-V2-3A2-07: All 8 P1 soundness counterexamples from adversarial review of 7b287db.
    let uninit_cases: [(&str, &str); 13] = [
        (
            "P1#1 if without else stale const_locals",
            r#"
int f(int c) {
    int uninit;
    int flag = 0;
    if (c) { flag = 1; }
    if (c) { goto done; }
    uninit = 42;
    flag = 2;
done:
    if (flag != 0) { return uninit; }
    return 0;
}
"#,
        ),
        (
            "P1#2 _Bool wrap (b == 2)",
            r#"
int f(int c) {
    int u;
    _Bool b = 0;
    if (c) { goto done; }
    u = 1;
    b = 1;
done:
    if (b == 2) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#2 unsigned int wrap (0x100000000ULL)",
            r#"
int f(int c) {
    int u;
    unsigned int x = 0;
    if (c) { goto done; }
    u = 1;
    x = 1;
done:
    if (x != 0x100000000ULL) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#2 signed char wrap (255)",
            r#"
int f(int c) {
    int u;
    signed char sc = -1;
    if (c) { goto done; }
    u = 1;
    sc = 0;
done:
    if (sc != 255) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#3 postinc in if without else",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    if (c) { flag++; }
    if (c) { goto done; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#3 paren PreInc in if",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    if (c) { ++(flag); }
    if (c) { goto done; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#3 paren AddrOf &(flag)",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    int *p = &(flag);
    *p = 1;
    if (c) { goto done; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#3 escaped &flag alias",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    int *p = &flag;
    flag = 0;
    *p = 1;
    if (c) { goto done; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#3 inline asm output",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    __asm__("" : "=r"(flag));
    if (c) { goto done; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#4 backward goto stale const_locals",
            r#"
int f(int c) {
    int u;
    int flag = 0;
    int iter = 0;
top:
    if (iter == 1) { goto done; }
    flag = 1;
    iter = 1;
    if (c) { goto top; }
    u = 1;
    flag = 2;
done:
    if (flag != 0) { return u; }
    return 0;
}
"#,
        ),
        (
            "P1#5 stacked labels a: b:",
            r#"
int f(int c) {
    int u;
    if (c) { goto a; }
    u = 1;
    goto b;
a:
b:
    return u;
}
"#,
        ),
        (
            "P1#6 for continue before init",
            r#"
int f(int n) {
    int step_v;
    int acc = 0;
    for (int i = 0; i < n; i += step_v) {
        if (i == 0) { continue; }
        step_v = 1;
        acc += step_v;
    }
    return acc;
}
"#,
        ),
        (
            "P1#7 switch fallthrough into default",
            r#"
int f(int k) {
    int out;
    switch (k) {
    case 1:
        out = 10;
        /* fallthrough */
    default:
        break;
    }
    return out;
}
"#,
        ),
    ];

    let mut missed = Vec::new();
    for (label, src) in uninit_cases {
        let c11 = check_src(src, CStandard::C11);
        if !error_codes(&c11).contains(&"E-CHECK-UNINIT-READ") {
            missed.push(format!("{label} (C11): got {:?}", error_codes(&c11)));
        }
        let gnu11 = check_src(src, CStandard::Gnu11);
        if error_codes(&gnu11).contains(&"E-CHECK-UNINIT-READ")
            || !warning_codes(&gnu11).contains(&"W-CHECK-MAYBE-UNINIT")
        {
            missed.push(format!(
                "{label} (Gnu11): got errors={:?} warns={:?}",
                error_codes(&gnu11),
                warning_codes(&gnu11)
            ));
        }
    }

    // P1#5 variant: case/default followed by label must not drop fallthrough edge.
    let case_label_src = r#"
int f(int k) {
    int u;
    switch (k) {
    case 1:
        u = 1;
        goto b;
    case 2:
    b:
        return u;
    default:
        return 0;
    }
}
"#;
    let check_maybe = |missed: &mut Vec<String>, label: &str, src: &str, check_c11: bool| {
        if check_c11 {
            let c11 = check_src(src, CStandard::C11);
            if !error_codes(&c11).contains(&"E-CHECK-UNINIT-READ") {
                missed.push(format!("{label} (C11): got {:?}", error_codes(&c11)));
            }
        }
        let gnu11 = check_src(src, CStandard::Gnu11);
        if error_codes(&gnu11).contains(&"E-CHECK-UNINIT-READ")
            || !warning_codes(&gnu11).contains(&"W-CHECK-MAYBE-UNINIT")
        {
            missed.push(format!(
                "{label} (Gnu11): got errors={:?} warns={:?}",
                error_codes(&gnu11),
                warning_codes(&gnu11)
            ));
        }
    };
    check_maybe(
        &mut missed,
        "P1#5 case followed by label",
        case_label_src,
        true,
    );

    // P1#8: do-while with continue and do-while with goto escaping body.
    let do_continue = r#"
int f(int c) {
    do {
        if (c) { continue; }
        return 1;
    } while (0);
}
"#;
    let dc_res = check_src(do_continue, CStandard::Gnu11);
    if !error_codes(&dc_res).contains(&"E-CHECK-MISSING-RETURN") {
        missed.push(format!(
            "P1#8 do-while with continue: got {:?}",
            error_codes(&dc_res)
        ));
    }

    let do_goto = r#"
int f(int c) {
    do {
        if (c) { goto out; }
        return 1;
    } while (0);
out:
    ;
}
"#;
    let dg_res = check_src(do_goto, CStandard::Gnu11);
    if !error_codes(&dg_res).contains(&"E-CHECK-MISSING-RETURN") {
        missed.push(format!(
            "P1#8 do-while with goto out: got {:?}",
            error_codes(&dg_res)
        ));
    }

    // Residual P1: collect_assigned_syms_in_stmt skipping BlockItem::Decl / ForInit::Decl / StmtExpr Decl.
    let decl_postinc = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int dummy = sq++;
        (void)dummy;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P1 BlockItem::Decl sq++",
        decl_postinc,
        true,
    );

    let decl_assign = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int dummy = (sq = 10);
        (void)dummy;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P1 BlockItem::Decl (sq = 10)",
        decl_assign,
        true,
    );

    let for_init_decl = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        for (int d = (sq = 10); d < 10; d++) { (void)d; }
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P1 ForInit::Decl (sq = 10)",
        for_init_decl,
        true,
    );

    let stmts_expr_decl = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int v = ({ int d = (sq = 10); d; });
        (void)v;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P1 StmtExpr BlockItem::Decl (sq = 10)",
        stmts_expr_decl,
        false,
    );

    let generic_assign = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int r = _Generic(1, int: (sq = 10), default: 0);
        (void)r;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P2 _Generic (sq = 10)",
        generic_assign,
        true,
    );

    let choose_assign = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int r = __builtin_choose_expr(0, (sq = 10), 0);
        (void)r;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P2 __builtin_choose_expr (sq = 10)",
        choose_assign,
        true,
    );

    let clit_assign = r#"
void use(unsigned long v);
int f(int feat, int cond) {
    unsigned long maxlen;
    int sq = -1;
    if (!feat) { goto fail; }
    maxlen = 64; sq = 10; goto fail;
fail:
    if (cond) {
        int *p = (int[]){ (sq = 10) };
        (void)p;
    }
    if (sq != -1) { use(maxlen); }
    return 0;
}
"#;
    check_maybe(
        &mut missed,
        "Residual P2 CompoundLiteral (sq = 10)",
        clit_assign,
        true,
    );

    // Exercise stmt_exits_or_jumps for Stmt::DoWhile:
    // If then_jumps were falsely true, null_ptr_locals would take after_else_null ({p})
    // and falsely report E-CHECK-NULL-DEREF on *p even though `then` can fall through with p = &x.
    let do_continue_null = r#"
int f(int x, int c) {
    int *p = &x;
    if (c) {
        do {
            continue;
        } while (0);
    } else {
        p = (void *)0;
    }
    return *p;
}
"#;
    let dcn_res = check_src(do_continue_null, CStandard::Gnu11);
    if error_codes(&dcn_res).contains(&"E-CHECK-NULL-DEREF") {
        missed.push(format!(
            "Residual P2 do-while continue falsely reported E-CHECK-NULL-DEREF: got {:?}",
            error_codes(&dcn_res)
        ));
    }

    let do_goto_null = r#"
int f(int x, int c) {
    int *p = &x;
    if (c) {
        do {
            if (c > 1) { goto inner; }
            return 1;
        inner:
            ;
        } while (0);
    } else {
        p = (void *)0;
    }
    return *p;
}
"#;
    let dgn_res = check_src(do_goto_null, CStandard::Gnu11);
    if error_codes(&dgn_res).contains(&"E-CHECK-NULL-DEREF") {
        missed.push(format!(
            "Residual P2 do-while internal goto falsely reported E-CHECK-NULL-DEREF: got {:?}",
            error_codes(&dgn_res)
        ));
    }

    assert!(
        missed.is_empty(),
        "P1 soundness counterexamples missed ({}):\n{}",
        missed.len(),
        missed.join("\n")
    );
}

#[test]
fn test_v2_3a3_02_declarator_scope_before_init_and_gnu_self_init() {
    let ok_src = r#"
struct S { int a; int b; };
void *alloc(unsigned long n);
int f(void) {
    struct S *p = alloc(sizeof(*p));
    char **t = alloc(sizeof *t * 2);
    int a[] = {1, 2, 3};
    char s[] = "hi";
    _Static_assert(sizeof(a) == 3 * sizeof(int), "unsized int array must complete to 3");
    _Static_assert(sizeof(s) == 3, "unsized char array must complete to 3");
    int x = x;
    return (p != 0) + (t != 0) + a[2] + s[0] + x;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let real_uninit = check_src(
        "int f(void) { int a; int b = a; return b; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&real_uninit).contains(&"E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ on `int b = a;`, got {:?}",
        error_codes(&real_uninit)
    );

    let strict_c11_self = check_src("int f(void) { int x = x; return x; }", CStandard::C11);
    assert!(
        error_codes(&strict_c11_self).contains(&"E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ on strict C11 `int x = x;`, got {:?}",
        error_codes(&strict_c11_self)
    );

    let gnu_non_bare_self = check_src("int f(void) { int x = x + 1; return x; }", CStandard::Gnu11);
    assert!(
        error_codes(&gnu_non_bare_self).contains(&"E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ on GNU `int x = x + 1;`, got {:?}",
        error_codes(&gnu_non_bare_self)
    );
}

#[test]
fn test_v2_3a3_03_inline_asm_write_only_output_inits_local() {
    let ok_src = r#"
double f(void) {
    double t;
    __asm__("pcmpeqd %0, %0" : "=x"(t));
    return t;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let rw_uninit = check_src(
        "int g(void) { int x; __asm__(\"inc %0\" : \"+r\"(x)); return x; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&rw_uninit).contains(&"E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ on `\"+r\"(x)` with uninit x, got {:?}",
        error_codes(&rw_uninit)
    );

    let input_read_uninit = check_src(
        "int h(void) { int x; __asm__(\"mov %1, %0\" : \"=r\"(x) : \"r\"(x)); return x; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&input_read_uninit).contains(&"E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ when uninit x is read as asm input, got {:?}",
        error_codes(&input_read_uninit)
    );
}

#[test]
fn test_v2_3a3_04_noreturn_symbol_exits_control_flow() {
    let ok_src = r#"
__attribute__((noreturn)) void die(void);
int f(int c) {
    if (c) {
        return 1;
    }
    die();
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let missing_ret = check_src(
        "void log_err(void); int g(int c) { if (c) { return 1; } log_err(); }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&missing_ret).contains(&"E-CHECK-MISSING-RETURN"),
        "expected E-CHECK-MISSING-RETURN after non-noreturn call, got {:?}",
        error_codes(&missing_ret)
    );
}

#[test]
fn test_v2_3a3_05_field_packed_and_gnu_flex_array_bounds() {
    let ok_src = r#"
typedef unsigned long long uint64_t;
typedef unsigned int uint32_t;
typedef unsigned char uint8_t;
#define PACKED __attribute__((packed))
typedef struct svstatus_t {
    uint64_t a PACKED;
    uint32_t b PACKED;
    uint32_t c PACKED;
    uint8_t d[4];
} svstatus_t;
_Static_assert(sizeof(svstatus_t) == 20, "field-level packed must yield sizeof == 20");
_Static_assert(_Alignof(svstatus_t) == 1, "field-level packed must yield alignof == 1");

struct Buf { int n; char data[1]; };
union U { char b[1]; int x; };
int f(struct Buf *d, union U *u) {
    return d->data[4] + u->b[3];
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let local_oob = check_src(
        "int f(void) { int a[4] = {0}; return a[4]; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&local_oob).contains(&"E-CHECK-ARRAY-BOUNDS"),
        "expected E-CHECK-ARRAY-BOUNDS on local a[4], got {:?}",
        error_codes(&local_oob)
    );

    let neg_idx = check_src(
        "struct Buf { int n; char data[1]; }; int g(struct Buf *d) { return d->data[-1]; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&neg_idx).contains(&"E-CHECK-ARRAY-BOUNDS"),
        "expected E-CHECK-ARRAY-BOUNDS on d->data[-1], got {:?}",
        error_codes(&neg_idx)
    );

    let non_trailing = check_src(
        "struct Mid { char data[1]; int x; }; int h(struct Mid *m) { return m->data[2]; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&non_trailing).contains(&"E-CHECK-ARRAY-BOUNDS"),
        "expected E-CHECK-ARRAY-BOUNDS on non-trailing m->data[2], got {:?}",
        error_codes(&non_trailing)
    );
}

#[test]
fn test_v2_3a3_10_unnamed_typedef_array_and_func_params() {
    let src = r#"
typedef struct S { int x; } jb[1];
typedef jb sjb;
_Noreturn void siglongjmp(sjb, int);
_Noreturn void siglongjmp(sjb buf, int ret) {
    (void)buf;
    (void)ret;
    for (;;) {}
}

typedef void fn_t(int);
void reg(fn_t);
void reg(fn_t f) {
    (void)f;
}
"#;
    let _ = check_ok(src, CStandard::Gnu11);
    let _ = check_ok(src, CStandard::C11);
}

#[test]
fn test_v2_3a3_11_asm_write_only_mem_output_inits_bare_local() {
    let ok_src = r#"
long long fistpll_demo(double x) {
    long long r;
    __asm__("fistpll %0" : "=m"(r) : "t"(x) : "st");
    return r;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let uninit_ptr = check_src(
        r#"
void bad_ptr(double x) {
    long long *p;
    __asm__("fistpll %0" : "=m"(*p) : "t"(x) : "st");
}
"#,
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&uninit_ptr).contains(&"E-CHECK-UNINIT-READ"),
        "\"=m\"(*p) with uninit p must still emit E-CHECK-UNINIT-READ, got {:?}",
        error_codes(&uninit_ptr)
    );

    let rw_mem = check_src(
        r#"
long long bad_rw_mem(void) {
    long long r;
    __asm__("addq $1, %0" : "+m"(r));
    return r;
}
"#,
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&rw_mem).contains(&"E-CHECK-UNINIT-READ"),
        "\"+m\"(r) with uninit r must still emit E-CHECK-UNINIT-READ, got {:?}",
        error_codes(&rw_mem)
    );
}

#[test]
fn test_v2_3a3_13_const_cond_dead_branch_and_goto_cfg_return() {
    let ok_src = r#"
enum { FALSE = 0, TRUE = 1, NY = 2 };
extern void use_int(int x);
extern int cond_fn(void);

int dead_bounds_and_sizeof(void) {
    int ty[2] = {1, 2};
    int w = 0;
    if (0) {
        w += ty[2];
    }
    if (NY == 3) {
        w += ty[2];
    }
    return w + (int)sizeof(ty[99]);
}

int short_circuit_dead_uninit(void) {
    int flags;
    if (0 && (flags & 1)) {
        return flags;
    }
    return 0;
}

int short_circuit_always_return(int ucs) {
    if (1 || ucs < 0x300) {
        return 1;
    }
}

int if_else_continue_init(int n, int a, int b) {
    int total = 0;
    for (int i = 0; i < n; i++) {
        int x;
        if (a) {
            x = 1;
        } else if (b) {
            x = 2;
        } else {
            continue;
        }
        use_int(x);
        total += x;
    }
    return total;
}

const char *while_enum_true_switch(const char *cp, int k) {
    while (TRUE) {
        switch (k) {
        case 1:
            k = cond_fn();
            break;
        default:
            return cp;
        }
    }
}

int cyclic_goto_again(void) {
again:
    if (cond_fn()) {
        return 1;
    }
    goto again;
}

int nested_cyclic_goto(int k) {
start_over:
    switch (k) {
    case 0:
        return 0;
    default:
        k = cond_fn();
        goto start_over;
    }
}

int process_sig_goto(int n) {
process_sig_list:
    if (n <= 0) {
        return 0;
    }
    n--;
    goto process_sig_list;
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    // Dead `if (0)` containing a label MUST still check the labeled body.
    let dead_if_with_label = check_src(
        r#"
int f(int c) {
    if (c) goto inside;
    if (0) {
    inside:
        {
            int a[2] = {0};
            return a[5];
        }
    }
    return 0;
}
"#,
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&dead_if_with_label).contains(&"E-CHECK-ARRAY-BOUNDS"),
        "labeled body inside if(0) must still be checked, got {:?}",
        error_codes(&dead_if_with_label)
    );

    // Genuine missing returns MUST still emit E-CHECK-MISSING-RETURN.
    for (name, src) in [
        (
            "goto out",
            "int f(int c) { if (c) goto out; return 1; out: ; }",
        ),
        (
            "do-while continue",
            "int f(int c) { do { if (c) continue; return 1; } while (0); }",
        ),
        (
            "do-while goto out",
            "int f(int c) { do { if (c) goto out; return 1; } while (0); out: ; }",
        ),
    ] {
        let res = check_src(src, CStandard::Gnu11);
        assert!(
            error_codes(&res).contains(&"E-CHECK-MISSING-RETURN"),
            "{name} must emit E-CHECK-MISSING-RETURN, got {:?}",
            error_codes(&res)
        );
    }
}

#[test]
fn test_v2_3a3_14_definite_vs_maybe_uninit_policy() {
    let definite_cases = [
        ("direct", "int f(void) { int x; return x; }"),
        ("inc", "int f(void) { int x; x++; return x; }"),
        (
            "asm rw",
            "int f(void) { int x; __asm__(\"\" : \"+r\"(x)); return x; }",
        ),
        ("self init add", "int f(void) { int x = x + 1; return x; }"),
        (
            "straight-line read-before-write",
            "int f(void) { int x; int y = x; x = 1; return y + x; }",
        ),
        (
            "asm out and input same uninit",
            "int f(void) { int x; __asm__(\"mov %1, %0\" : \"=r\"(x) : \"r\"(x)); return x; }",
        ),
    ];
    for (label, src) in definite_cases {
        for std in [CStandard::C11, CStandard::Gnu11] {
            let res = check_src(src, std);
            assert!(
                error_codes(&res).contains(&"E-CHECK-UNINIT-READ"),
                "definite uninit `{label}` under {std:?} must emit E-CHECK-UNINIT-READ, got errors={:?} warns={:?}",
                error_codes(&res),
                warning_codes(&res)
            );
        }
    }

    let maybe_cases = [
        (
            "if branch",
            "int f(int c) { int x; if (c) x = 1; return x; }",
        ),
        (
            "non-default switch",
            "int f(int k) { int x; switch (k) { case 1: x = 1; break; default: break; } return x; }",
        ),
        (
            "correlated flag",
            "int f(int flag, int c) { int x; if (flag) x = c; if (flag) return x; return 0; }",
        ),
        (
            "goto into loop",
            "int f(int c) { int x; int i = 0; if (c) goto L; for (; i < 2; i++) { x = i; L: if (x) return x; } return 0; }",
        ),
    ];
    for (label, src) in maybe_cases {
        let c11 = check_src(src, CStandard::C11);
        assert!(
            error_codes(&c11).contains(&"E-CHECK-UNINIT-READ"),
            "maybe uninit `{label}` under C11 must emit E-CHECK-UNINIT-READ, got errors={:?} warns={:?}",
            error_codes(&c11),
            warning_codes(&c11)
        );
        let gnu11 = check_src(src, CStandard::Gnu11);
        assert!(
            !error_codes(&gnu11).contains(&"E-CHECK-UNINIT-READ")
                && warning_codes(&gnu11).contains(&"W-CHECK-MAYBE-UNINIT"),
            "maybe uninit `{label}` under Gnu11 must emit W-CHECK-MAYBE-UNINIT warning only, got errors={:?} warns={:?}",
            error_codes(&gnu11),
            warning_codes(&gnu11)
        );
        let warn = gnu11
            .diagnostics
            .items()
            .iter()
            .find(|d| d.code == "W-CHECK-MAYBE-UNINIT")
            .expect("W-CHECK-MAYBE-UNINIT diagnostic");
        assert_eq!(warn.severity, "warning");
        assert!(
            !warn.related.is_empty(),
            "W-CHECK-MAYBE-UNINIT must attach declaration RelatedSpan"
        );
    }
}

#[test]
fn test_v2_3a3_26_asm_goto_missing_return() {
    let cases = [
        (
            "for_inf_asm_goto",
            r#"int f(void) { for (;;) { __asm__ goto ("" : : : : done); } done: ; }"#,
        ),
        (
            "do_while_0_asm_goto",
            r#"int g(void) { do { __asm__ goto ("" : : : : done); return 1; } while (0); done: ; }"#,
        ),
    ];
    for (name, src) in cases {
        let res = check_src(src, CStandard::Gnu11);
        assert!(
            error_codes(&res).contains(&"E-CHECK-MISSING-RETURN"),
            "{name} must emit E-CHECK-MISSING-RETURN, got errors={:?} warns={:?}",
            error_codes(&res),
            warning_codes(&res)
        );
    }
}

#[test]
fn test_v2_3a3_27_definite_vs_maybe_uninit_soundness() {
    let definite_counterexamples = [
        (
            "dead if(0) write + label",
            "int f(void) { int x; if (0) x = 1; label: ; return x; }",
        ),
        (
            "if(1) return before label write",
            "int f(void) { int x; if (1) return x; label: x = 1; return x; }",
        ),
        (
            "switch case return before default write",
            "int f(int n) { int x; switch (n) { case 0: return x; default: x = 1; return x; } }",
        ),
        (
            "for loop return before post-loop write",
            "int g(void) { int x; for (int i = 0; i < 1; i++) return x; x = 1; return x; }",
        ),
        (
            "while cond read before body write without goto",
            "int h(void) { int x; while (x) { x = 1; } return x; }",
        ),
    ];
    for (label, src) in definite_counterexamples {
        let gnu11 = check_src(src, CStandard::Gnu11);
        assert!(
            error_codes(&gnu11).contains(&"E-CHECK-UNINIT-READ"),
            "counterexample `{label}` under Gnu11 must emit hard error E-CHECK-UNINIT-READ, got errors={:?} warns={:?}",
            error_codes(&gnu11),
            warning_codes(&gnu11)
        );
    }

    let genuine_maybe = [
        (
            "tr.c loop backedge",
            "int f(int n) { int x; for (int i = 0; i < n; i++) { if (i > 0) return x; x = i; } return 0; }",
        ),
        (
            "aio.c conditional write",
            "int f(int c) { int err; if (c) { err = 1; goto out; } out: return err; }",
        ),
        (
            "expm1.c branch",
            "int f(int k) { int y; if (k) y = 2; if (k) return y; return 0; }",
        ),
        (
            "busybox less.c goto into while body",
            "int f(int n) { int s; goto start; while (s == 0) { n--; start: s = (n <= 0); } return n; }",
        ),
    ];
    for (label, src) in genuine_maybe {
        let c11 = check_src(src, CStandard::C11);
        assert!(
            error_codes(&c11).contains(&"E-CHECK-UNINIT-READ"),
            "`{label}` under C11 must emit E-CHECK-UNINIT-READ, got errors={:?} warns={:?}",
            error_codes(&c11),
            warning_codes(&c11)
        );
        let gnu11 = check_src(src, CStandard::Gnu11);
        assert!(
            !error_codes(&gnu11).contains(&"E-CHECK-UNINIT-READ")
                && warning_codes(&gnu11).contains(&"W-CHECK-MAYBE-UNINIT"),
            "`{label}` under Gnu11 must emit W-CHECK-MAYBE-UNINIT only, got errors={:?} warns={:?}",
            error_codes(&gnu11),
            warning_codes(&gnu11)
        );
    }
}

#[test]
fn test_v2_3a4_01_is_constexpr_and_gnu_void_sizeof() {
    let gnu_src = r#"
#define __is_constexpr(x) (sizeof(int) == sizeof(*(8 ? ((void *)((long)(x) * 0l)) : (int *)8)))
_Static_assert(__is_constexpr(42) == 1, "const literal");
_Static_assert(__is_constexpr(1 + 2 * 3) == 1, "const expr");
_Static_assert(sizeof(void) == 1, "gnu sizeof(void)");
_Static_assert(sizeof(void(void)) == 1, "gnu sizeof(func)");
int f(int x) { return __builtin_choose_expr(__is_constexpr(x), 111, 222); }
int g(void) { return __builtin_choose_expr(__is_constexpr(7), 111, 222); }
"#;
    let _ = check_ok(gnu_src, CStandard::Gnu11);

    let c11_sizeof_void = "int a = (int)sizeof(void);";
    let r_sz = check_src(c11_sizeof_void, CStandard::C11);
    assert!(
        error_codes(&r_sz).contains(&"E-C-TYPE")
            && r_sz
                .diagnostics
                .items()
                .iter()
                .any(|d| d.message.contains("incomplete type `void`")),
        "C11 sizeof(void) must emit E-C-TYPE for incomplete type `void`, got: {:?}",
        r_sz.diagnostics.items()
    );

    let c11_deref_void = "int a = (int)sizeof(*(void *)0);";
    let r_df = check_src(c11_deref_void, CStandard::C11);
    assert!(
        error_codes(&r_df).contains(&"E-TYPE-INCOMPLETE"),
        "C11 *(void *)0 must emit E-TYPE-INCOMPLETE, got: {:?}",
        r_df.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_02_gnu_local_label_sema() {
    let src = r#"
#define PICK(x) ({ \
    __label__ __out; \
    int __r = 0; \
    if ((x) > 0) { __r = 10; goto __out; } \
    __r = 20; \
__out: \
    __r; \
})
int sibling_labels(int a, int b) {
    int x = PICK(a);
    int y = PICK(b);
    return x + y;
}
int nested_labels(int a) {
    int v = ({
        __label__ l1, l2;
        int acc = 1;
        if (a) goto l1;
        goto l2;
    l1:
        acc += ({
            __label__ l1;
            goto l1;
        l1:
            5;
        });
        goto l2;
    l2:
        acc;
    });
    return v;
}
"#;
    let _ = check_ok(src, CStandard::Gnu11);
}

#[test]
fn test_v2_3a4_05_switch_default_do_while_return_trailing_semi() {
    let ok_src = r#"
int zstd_style(int s, int t) {
    switch (s) {
    case 0:
        return 0;
    case 1:
        switch (t) {
        case 10:
            break;
        default:
            do { return -2; } while (0);;
        }
        return 1;
    default:
        do { return -1; } while (0);;
    }
}
"#;
    let _ = check_ok(ok_src, CStandard::Gnu11);

    let bad_default = r#"
int falling_default(int s) {
    switch (s) {
    case 0:
        return 0;
    default:
        do { s += 1; } while (0);;
    }
}
"#;
    let r1 = check_src(bad_default, CStandard::Gnu11);
    assert!(
        error_codes(&r1).contains(&"E-CHECK-MISSING-RETURN"),
        "falling default must emit E-CHECK-MISSING-RETURN, got: {:?}",
        r1.diagnostics.items()
    );

    let bad_case = r#"
int missing_case_ret(int s) {
    switch (s) {
    case 0:
        break;
    default:
        return 1;
    }
}
"#;
    let r2 = check_src(bad_case, CStandard::Gnu11);
    assert!(
        error_codes(&r2).contains(&"E-CHECK-MISSING-RETURN"),
        "case with break must emit E-CHECK-MISSING-RETURN, got: {:?}",
        r2.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_06_unsigned_char_and_short_wchar_sema() {
    let t = target();
    let src = r#"
char c_val = -1;
_Static_assert((int)(char)0xff == 255, "unsigned char");
_Static_assert(sizeof(L'a') == 2, "short wchar char");
_Static_assert(sizeof(L"ab") == 6, "short wchar str");
"#;
    let mut pp_cfg = utiny_frontend_c::preproc::PreprocConfig::new(t, CStandard::Gnu11);
    pp_cfg.unsigned_char = true;
    pp_cfg.short_wchar = true;
    let pp = preprocess("k.c", src, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(
        !pp.diagnostics.has_errors(),
        "pp errors: {:?}",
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
        "parse errors: {:?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, CStandard::Gnu11);
    sema_cfg.char_unsigned = true;
    sema_cfg.short_wchar = true;
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked.diagnostics.has_errors(),
        "sema errors: {:?}",
        checked.diagnostics.items()
    );

    let macro_src = r#"
#ifndef __CHAR_UNSIGNED__
#error missing __CHAR_UNSIGNED__
#endif
_Static_assert(__SIZEOF_WCHAR_T__ == 2, "__SIZEOF_WCHAR_T__ must be 2");
"#;
    let pp2 = preprocess("km.c", macro_src, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(
        !pp2.diagnostics.has_errors(),
        "macro pp errors: {:?}",
        pp2.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_09_build_bug_noreturn_sema() {
    let t = target();
    let src = r#"
#ifdef __OPTIMIZE__
static inline int must_optimize_dead(int x) {
    if (x) {
        return x;
    }
    do {
        __attribute__((__noreturn__)) extern void __compiletime_assert_1(void)
            __attribute__((__error__("BUILD_BUG failed")));
        if (!(0))
            __compiletime_assert_1();
    } while (0);
}
#endif
"#;
    let mut pp_cfg = PreprocConfig::new(t, CStandard::Gnu11);
    pp_cfg.opt_level = 2;
    let pp = preprocess("bb.c", src, &pp_cfg, &MemoryHeaderProvider::default());
    assert!(!pp.diagnostics.has_errors(), "{:?}", pp.diagnostics.items());
    let parsed = parse_translation_unit_with_pragmas(
        &pp.tokens,
        &pp.pragma_visibilities,
        t,
        CStandard::Gnu11,
    );
    assert!(
        !parsed.diagnostics.has_errors(),
        "{:?}",
        parsed.diagnostics.items()
    );
    let mut sema_cfg = CSemaConfig::new(t, CStandard::Gnu11);
    sema_cfg.pragma_packs = pp.pragma_packs;
    sema_cfg.macro_origins = extract_macro_origins(&pp.tokens);
    let checked = check_parsed(&parsed, &sema_cfg);
    assert!(
        !checked
            .diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-CHECK-MISSING-RETURN"),
        "BUILD_BUG noreturn block must suppress E-CHECK-MISSING-RETURN: {:?}",
        checked.diagnostics.items()
    );
    assert!(
        !checked.diagnostics.has_errors(),
        "unexpected sema errors: {:?}",
        checked.diagnostics.items()
    );

    // Counterexample: genuine missing return must still emit E-CHECK-MISSING-RETURN.
    let bad = check_src(
        "static inline int real_missing(int x) { if (x) return x; }",
        CStandard::Gnu11,
    );
    assert!(
        error_codes(&bad).contains(&"E-CHECK-MISSING-RETURN"),
        "genuine missing return must fail: {:?}",
        bad.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_10_addr_of_lvalue_uninit() {
    let ok_src = r#"
struct list_head { struct list_head *next, *prev; };
struct inner { int b; };
struct outer { struct inner a; };
struct wait_q { int x; struct list_head entry; };

void ok_cases(void) {
    struct wait_q w = { .x = 1, .entry = { &(w).entry, &(w).entry } };
    struct outer o;
    int *pb = &o.a.b;
    int arr[4];
    int i = 2;
    int *pa = &arr[i];
    (void)w;
    (void)pb;
    (void)pa;
}
"#;
    let ok = check_src(ok_src, CStandard::Gnu11);
    assert!(
        !ok.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "address-of local lvalues must not fire E-CHECK-UNINIT-READ: {:?}",
        ok.diagnostics.items()
    );
    assert!(
        !ok.diagnostics.has_errors(),
        "unexpected sema errors: {:?}",
        ok.diagnostics.items()
    );

    // Counterexamples MUST still emit E-CHECK-UNINIT-READ.
    let bad_cases = [
        (
            "ptr member",
            r#"
struct list_head { struct list_head *next; };
struct wait_q { struct list_head entry; };
void *f(void) {
    struct wait_q *p;
    void *q = &p->entry;
    return q;
}
"#,
        ),
        (
            "ptr index",
            r#"
int *f(void) {
    int *p;
    int *q = &p[0];
    return q;
}
"#,
        ),
        (
            "uninit array index",
            r#"
int *f(void) {
    int arr[4];
    int i;
    int *q = &arr[i];
    return q;
}
"#,
        ),
        (
            "direct uninit return",
            r#"
int f(void) {
    int y;
    return y;
}
"#,
        ),
    ];
    for (name, src) in bad_cases {
        let res = check_src(src, CStandard::Gnu11);
        assert!(
            error_codes(&res).contains(&"E-CHECK-UNINIT-READ"),
            "counterexample `{name}` must emit E-CHECK-UNINIT-READ, got {:?}",
            res.diagnostics.items()
        );
    }
}

#[test]
fn test_v2_3a4_11_dead_code_after_terminated_compound() {
    let ok_src = r#"
void use(int x);
int f(int cond) {
    int flags;
    if (1 || cond) {
        return 0;
    }
    do {
        use(flags);
    } while (0);
    return 1;
}
"#;
    let res = check_src(ok_src, CStandard::Gnu11);
    assert!(
        warning_codes(&res).contains(&"W-UNREACHABLE-CODE"),
        "dead do-while after return must emit W-UNREACHABLE-CODE: {:?}",
        res.diagnostics.items()
    );
    assert!(
        !res.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "dead do-while after return must not emit E-CHECK-UNINIT-READ: {:?}",
        res.diagnostics.items()
    );

    // Labeled block after return MUST still emit E-CHECK-UNINIT-READ.
    let labeled_src = r#"
void use(int x);
int f(int cond) {
    int flags;
    if (cond) goto lbl;
    return 0;
lbl:
    use(flags);
    return 1;
}
"#;
    let labeled = check_src(labeled_src, CStandard::Gnu11);
    assert!(
        error_codes(&labeled).contains(&"E-CHECK-UNINIT-READ"),
        "labeled block after return must still emit E-CHECK-UNINIT-READ: {:?}",
        labeled.diagnostics.items()
    );

    // Live uninit read MUST still emit E-CHECK-UNINIT-READ.
    let live_src = r#"
void use(int x);
int f(void) {
    int flags;
    use(flags);
    return 0;
}
"#;
    let live = check_src(live_src, CStandard::Gnu11);
    assert!(
        error_codes(&live).contains(&"E-CHECK-UNINIT-READ"),
        "live uninit read must still emit E-CHECK-UNINIT-READ: {:?}",
        live.diagnostics.items()
    );
}

#[test]
fn test_v2_3a4_12_const_ternary_dead_branch_bounds() {
    let ok_src = r#"
int f(void) {
    int arr[4] = { 1, 2, 3, 4 };
    int *p = ((-1) == -1 ? &arr[0] : &arr[-1]);
    int v = (0 ? arr[99] : arr[0]);
    return *p + v;
}
"#;
    let ok = check_src(ok_src, CStandard::Gnu11);
    assert!(
        !ok.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-CHECK-ARRAY-BOUNDS"),
        "dead constant ternary branch must not emit E-CHECK-ARRAY-BOUNDS: {:?}",
        ok.diagnostics.items()
    );
    assert!(
        !ok.diagnostics.has_errors(),
        "unexpected sema errors: {:?}",
        ok.diagnostics.items()
    );

    for (name, src) in [
        (
            "const true oob",
            "int f(void) { int arr[4] = {0}; return (1 ? arr[99] : arr[0]); }",
        ),
        (
            "dynamic cond oob",
            "int f(int c) { int arr[4] = {0}; return (c ? arr[0] : arr[-1]); }",
        ),
    ] {
        let res = check_src(src, CStandard::Gnu11);
        assert!(
            error_codes(&res).contains(&"E-CHECK-ARRAY-BOUNDS"),
            "`{name}` must still emit E-CHECK-ARRAY-BOUNDS: {:?}",
            res.diagnostics.items()
        );
    }
}

#[test]
fn test_v2_3a4_17_one_past_end_addr_of_array_bounds() {
    let ok_src = r#"
struct item { int x; };
struct box_s { struct item arr[2]; };
int ok(struct box_s *s) {
    int arr[2] = { 1, 2 };
    int sum = 0;
    int *p;
    for (p = &arr[0]; p < &arr[2]; p++) {
        sum += *p;
    }
    int *q1 = &(arr)[2];
    struct item *q2 = &s->arr[2];
    struct box_s local = { .arr = { { 1 }, { 2 } } };
    struct item *q3 = &local.arr[2];
    return sum + (q1 == &arr[2]) + (q2 == &s->arr[2]) + (q3 == &local.arr[2]);
}
"#;
    for std in [CStandard::C11, CStandard::Gnu11] {
        let ok = check_src(ok_src, std);
        assert!(
            !ok.diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-CHECK-ARRAY-BOUNDS"),
            "{std:?}: one-past-the-end &arr[2] must not emit E-CHECK-ARRAY-BOUNDS: {:?}",
            ok.diagnostics.items()
        );
    }

    for (name, src) in [
        (
            "lvalue one-past-end",
            "int f(void) { int arr[2] = {0}; return arr[2]; }",
        ),
        (
            "addr past +2",
            "int *f(void) { static int arr[2]; return &arr[3]; }",
        ),
        (
            "addr negative",
            "int *f(void) { static int arr[2]; return &arr[-1]; }",
        ),
        (
            "member on one-past-end",
            "struct item { int x; }; int *f(void) { static struct item arr[2]; return &arr[2].x; }",
        ),
    ] {
        for std in [CStandard::C11, CStandard::Gnu11] {
            let res = check_src(src, std);
            assert!(
                error_codes(&res).contains(&"E-CHECK-ARRAY-BOUNDS"),
                "{std:?} `{name}` must emit E-CHECK-ARRAY-BOUNDS: {:?}",
                res.diagnostics.items()
            );
        }
    }
}

#[test]
fn test_v2_3a4_18_unreachable_goto_label_after_terminated() {
    let ok_src = r#"
int slab_free_repro(int cond) {
    int prior;
    int flags;
    if (1 || cond) {
        return 0;
    }
    do {
        prior = 1;
        flags = 2;
    } while (0);
    if (cond) goto slab_empty;
    return 0;
slab_empty:
    return prior + flags;
}
"#;
    let ok = check_src(ok_src, CStandard::Gnu11);
    assert!(
        warning_codes(&ok).contains(&"W-UNREACHABLE-CODE"),
        "unreachable label repro must emit W-UNREACHABLE-CODE: {:?}",
        ok.diagnostics.items()
    );
    assert!(
        !ok.diagnostics
            .items()
            .iter()
            .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "unreachable goto label after return must not emit E-CHECK-UNINIT-READ: {:?}",
        ok.diagnostics.items()
    );

    // 1. Live goto jumping to label with uninit var (definite uninit in both C11 and Gnu11).
    let live_goto = r#"
int f(int cond) {
    int x;
    if (cond) goto bad;
    return 0;
bad:
    return x;
}
"#;
    for std in [CStandard::C11, CStandard::Gnu11] {
        let res = check_src(live_goto, std);
        assert!(
            error_codes(&res).contains(&"E-CHECK-UNINIT-READ"),
            "{std:?} live goto must emit E-CHECK-UNINIT-READ: {:?}",
            res.diagnostics.items()
        );
    }

    // 2. Computed goto *(&&bad) making bad potentially reachable.
    let computed_goto = r#"
int f(int cond) {
    int x;
    void *p = &&bad;
    if (cond) goto *p;
    return 0;
bad:
    return x;
}
"#;
    let res2 = check_src(computed_goto, CStandard::Gnu11);
    assert!(
        error_codes(&res2).contains(&"E-CHECK-UNINIT-READ"),
        "computed goto must emit E-CHECK-UNINIT-READ: {:?}",
        res2.diagnostics.items()
    );

    // 3. asm goto targeting a label after return.
    let asm_goto = r#"
int f(void) {
    int x;
    __asm__ goto("jmp %l[bad]" : : : : bad);
    return 0;
bad:
    return x;
}
"#;
    let res3 = check_src(asm_goto, CStandard::Gnu11);
    assert!(
        error_codes(&res3).contains(&"E-CHECK-UNINIT-READ"),
        "asm goto must emit E-CHECK-UNINIT-READ: {:?}",
        res3.diagnostics.items()
    );

    // 4. switch case after return.
    let switch_case = r#"
int f(int c) {
    int x;
    switch (c) {
    case 0:
        return 0;
    case 1:
        return x;
    }
    return 0;
}
"#;
    for std in [CStandard::C11, CStandard::Gnu11] {
        let res4 = check_src(switch_case, std);
        assert!(
            error_codes(&res4).contains(&"E-CHECK-UNINIT-READ"),
            "{std:?} switch case after return must emit E-CHECK-UNINIT-READ: {:?}",
            res4.diagnostics.items()
        );
    }
}

#[test]
fn test_v2_w5_perf_02_sema_local_state_isolated_and_lazy_macro_origins() {
    // 1. Sequential functions sharing identical local names keep independent
    //    initialized/read/written/null/poisoned local sets (zero cross-fn leak).
    let src = r#"
int f1(void) {
    int x = 1;
    int w = 2;
    w = 3;
    return x;
}
int f2(void) {
    int x;
    int w = 4;
    return x + w;
}
int f3(void) {
    int *p = 0;
    return *p;
}
"#;
    let checked = utiny_frontend_c::c_v2::parse_and_check(
        "perf02.c",
        src,
        utiny_frontend_kit::TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap(),
        CStandard::Gnu11,
    );
    let codes: Vec<&str> = checked
        .diagnostics
        .items()
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E-CHECK-UNINIT-READ"),
        "f2 uninit read of `x` must still fire after f1 initialized its own `x`: {codes:?}"
    );
    assert!(
        codes.contains(&"W-WRITE-ONLY-LOCAL"),
        "f1 write-only `w` must still fire independently of f2 reading its own `w`: {codes:?}"
    );
    assert!(
        codes.contains(&"W-NULL-DEREF") || codes.contains(&"E-CHECK-NULL-DEREF"),
        "f3 null deref warning/error must still fire: {:?}",
        checked.diagnostics.items()
    );

    // 2. Lazy token-based macro origin attachment matches eager extraction on
    //    diagnostics raised inside macro expansions (with dedup and macro_name).
    let macro_src = r#"
#define INNER(v) ((v) + missing_sym)
#define OUTER(v) INNER(v)
int caller(int a) {
    return OUTER(a);
}
"#;
    let target = utiny_frontend_kit::TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap();
    let lazy_checked =
        utiny_frontend_c::c_v2::parse_and_check("lazy.c", macro_src, target, CStandard::Gnu11);
    let eager_diags = {
        let pp_cfg = utiny_frontend_c::preproc::PreprocConfig::new(target, CStandard::Gnu11);
        let pp = utiny_frontend_c::preproc::preprocess(
            "lazy.c",
            macro_src,
            &pp_cfg,
            &utiny_frontend_c::preproc::MemoryHeaderProvider::default(),
        );
        let parsed = utiny_frontend_c::c_v2::parse_translation_unit_with_pragmas(
            &pp.tokens,
            &pp.pragma_visibilities,
            target,
            CStandard::Gnu11,
        );
        let mut cfg = CSemaConfig::new(target, CStandard::Gnu11);
        cfg.pragma_packs = pp.pragma_packs;
        cfg.macro_origins = extract_macro_origins(&pp.tokens);
        check_parsed(&parsed, &cfg).diagnostics
    };
    let lazy_macro_spans: Vec<_> = lazy_checked
        .diagnostics
        .items()
        .iter()
        .flat_map(|d| d.related.iter())
        .filter(|r| r.kind.as_deref() == Some("macro_definition"))
        .map(|r| (r.file.clone(), r.start, r.end, r.label.clone()))
        .collect();
    let eager_macro_spans: Vec<_> = eager_diags
        .items()
        .iter()
        .flat_map(|d| d.related.iter())
        .filter(|r| r.kind.as_deref() == Some("macro_definition"))
        .map(|r| (r.file.clone(), r.start, r.end, r.label.clone()))
        .collect();
    assert!(
        !lazy_macro_spans.is_empty(),
        "lazy attach_macro_origins_from_tokens must attach macro_definition spans"
    );
    assert_eq!(
        lazy_macro_spans, eager_macro_spans,
        "lazy macro origin spans must match eager extraction identically"
    );
}

// TEST-V2-W9-9C-SQLITE-SEMA-01
#[test]
fn test_v2_w9_9c_sqlite_sema_member_assign_and_logand_null() {
    let ok_src = r#"
union Minor { int yy9; const char *z; };
struct Node { int v; };
int init_ptr(struct Node **out);
int use_union_and_logand(int sel, int flag, int x) {
    int res = 0;
    switch (sel) {
        union Minor yylhsminor;
        case 1:
            yylhsminor.yy9 = x | 1;
            res = yylhsminor.yy9;
            break;
        default:
            break;
    }

    struct Node *p = 0;
    if (flag && init_ptr(&p)) {
        res += p->v;
    }
    return res;
}
"#;
    let ok = check_src(ok_src, CStandard::Gnu11);
    assert!(
        !ok.diagnostics.has_errors(),
        "valid union member write and LogAnd out-param init must pass sema without errors, got: {:#?}",
        ok.diagnostics.items()
    );

    let bad_member_self = r#"
union Minor { int yy9; };
int bad(int sel) {
    int res = 0;
    switch (sel) {
        union Minor u;
        case 1:
            u.yy9 = u.yy9 + 1;
            res = u.yy9;
            break;
        default:
            break;
    }
    return res;
}
"#;
    let r_self = check_src(bad_member_self, CStandard::Gnu11);
    assert!(
        error_codes(&r_self).contains(&"E-CHECK-UNINIT-READ"),
        "u.yy9 = u.yy9 + 1 after switch jump must still emit E-CHECK-UNINIT-READ, got: {:#?}",
        r_self.diagnostics.items()
    );

    let bad_null_after_guard = r#"
struct Node { int v; };
int bad_null(void) {
    struct Node *p = 0;
    if (p != 0 && p->v) {
        return 1;
    }
    return p->v;
}
"#;
    let r_null = check_src(bad_null_after_guard, CStandard::Gnu11);
    assert!(
        error_codes(&r_null).contains(&"E-CHECK-NULL-DEREF"),
        "p != 0 && p->v must not drop p from must-be-null set after if, got: {:#?}",
        r_null.diagnostics.items()
    );
}
