//! r18-c64: third round of loop-guard soundness regressions.
//!
//! C23/GNU declaration shadows (`_BitInt`, `__uint128`, `typeof`, `auto`,
//! `constexpr`, `thread_local`, `alignas`, `_Atomic`, attributes, enum and
//! pointer/array declarators) and parenthesized function or function-pointer
//! calls misread as zero casts must not let the loop-carried guard proof
//! discharge uninitialized reads.
//!
//! Every C11/C23 source below was checked with
//! `clang -fsyntax-only -std=gnu11` (or `-std=c23` for C23-only syntax) on
//! 2026-12-22.  The `__uint128` source uses an `#ifdef __UTINY_VM64__` branch
//! so clang sees the standard `unsigned __int128` typedef spelling while
//! UTiny's `c11-native/0.5` profile exercises its fused `__uint128` type
//! keyword (`SPEC-STD-001` AC-STD-NATIVE-05).

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";
const C23: &str = "c23/0.4";

fn manifest_in(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_clean(tag: &str, src: &str) {
    check_clean_profile(tag, NATIVE, src);
}

fn check_has_uninit_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got: {msgs:?}"
    );
}

fn check_has_uninit(tag: &str, src: &str) {
    check_has_uninit_profile(tag, NATIVE, src);
}

const BITINT_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        _BitInt(32) x;
        g = p;
        x = 1;
    }
}
"#;

const UNSIGNED_BITINT_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        unsigned _BitInt(32) x;
        g = p;
        x = 1;
    }
}
"#;

const UINT128_KEYWORD_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
#ifdef __UTINY_VM64__
        __uint128 x;
#else
        typedef unsigned __int128 u128_compat;
        u128_compat x;
#endif
        g = p;
        x = 1;
    }
}
"#;

const UNSIGNED_INT128_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        unsigned __int128 x;
        g = p;
        x = 1;
    }
}
"#;

const TYPEOF_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        typeof(1) x;
        g = p;
        x = 1;
    }
}
"#;

const ATOMIC_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        _Atomic(int) x;
        g = p;
        x = 1;
    }
}
"#;

const AUTO_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        auto x = 0;
        g = p;
        x = 1;
    }
}
"#;

const CONSTEXPR_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        constexpr int x = 0;
        g = p;
    }
}
"#;

const THREAD_LOCAL_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        static thread_local int x;
        g = p;
        x = 1;
    }
}
"#;

const ALIGNAS_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        alignas(16) int x;
        g = p;
        x = 1;
    }
}
"#;

const ENUM_VARIABLE_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        enum E { A } x;
        g = p;
        x = 1;
    }
}
"#;

const ATTRIBUTE_PREFIX_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        __attribute__((unused)) int x;
        g = p;
        x = 1;
    }
}
"#;

const ATTRIBUTE_BRACKET_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        [[maybe_unused]] int x;
        g = p;
        x = 1;
    }
}
"#;

const TYPEDEF_ENUM_NULLPTR_BODY: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) use2(0, x);
        typedef enum { nullptr = 5 } E;
        g = nullptr;
    }
}
"#;

const MULTI_DECLARATOR_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        int y = 0, x;
        g = p;
        x = 1;
        (void)y;
    }
}
"#;

const POINTER_DECLARATOR_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int *x;
    while (c) {
        if (g) sink += (x != 0);
        int *x;
        g = p;
        x = 0;
    }
}
"#;

const ARRAY_DECLARATOR_TARGET_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        int a[2], x;
        g = p;
        x = 1;
        (void)a;
    }
}
"#;

const TYPEDEF_PAREN_DECLARATOR_TARGET_SHADOW: &str = r#"typedef int T;
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        T (x);
        g = p;
        x = 1;
    }
}
"#;

const ZERO_FUNC_CALL_PAREN_INT: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (nonzero)(0);
    }
}
"#;

const ZERO_FUNC_CALL_PAREN_PTR: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
extern int obj;
void *nonzero_ptr(int v) { (void)v; return &obj; }
void f(int c)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = (nonzero_ptr)(0);
    }
}
"#;

const ZERO_CAST_INT_THEN_FUNC_CALL: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (int)(nonzero)(0);
    }
}
"#;

const ZERO_FP_VARIABLE_CALL: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    int (*fp)(int) = nonzero;
    while (c) {
        if (g) sink += (int)x;
        g = (fp)(0);
    }
}
"#;

const ZERO_SHADOWED_TYPEDEF_CALL_OUTER: &str = r#"typedef int T;
extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    int (*T)(int) = nonzero;
    while (c) {
        if (g) sink += (int)x;
        g = (T)(0);
    }
}
"#;

const ZERO_SHADOWED_TYPEDEF_CALL_INNER: &str = r#"typedef int T;
extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        int (*T)(int) = nonzero;
        g = (T)(0);
    }
}
"#;

const ZERO_GLOBAL_FP_CALL: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
int (*gfp)(int) = nonzero;
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (gfp)(0);
    }
}
"#;

const ZERO_NONZERO_CAST_LITERAL: &str = r#"extern int sink;
void f(int c)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = (int)1;
    }
}
"#;

const POS_VOID_PTR_CAST: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = (void *)0;
    }
}
"#;

const POS_INT_CAST: &str = r#"extern int sink;
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (int)0;
    }
}
"#;

const POS_UNSIGNED_LONG_CAST: &str = r#"extern int sink;
void f(int c)
{
    unsigned long g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (unsigned long)0;
    }
}
"#;

const POS_STRUCT_POINTER_CAST: &str = r#"struct foo { int a; };
extern int sink;
void f(int c)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) sink += (g != 0) + (int)x;
        g = (struct foo *)0;
    }
}
"#;

const POS_NESTED_PAREN_CAST: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    void *g = ((void *)0);
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = ((void *)0);
    }
}
"#;

const POS_CHAINED_CAST: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = (void *)(unsigned long)0;
    }
}
"#;

const POS_INT_LITERAL: &str = r#"extern int sink;
void f(int c)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = 0;
    }
}
"#;

const POS_CHAR_LITERAL: &str = r#"extern int sink;
void f(int c)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = '\0';
    }
}
"#;

const POS_TYPEDEF_CAST: &str = r#"typedef int T;
extern int sink;
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (T)0;
    }
}
"#;

const POS_C23_FALSE: &str = r#"extern int sink;
void f(int c)
{
    bool g = false;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = false;
    }
}
"#;

const POS_C23_NULLPTR: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    void *g = nullptr;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = nullptr;
    }
}
"#;

const POS_SCATTERLIST_SHAPE: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
#define NULL ((void *)0)
extern void *next_sg;
int f(int cond)
{
    void *prv;
    unsigned int prv_max_ents;
    prv = NULL;
    do {
        if (prv)
            use2(prv, prv_max_ents);
        prv = next_sg;
        prv_max_ents = 4;
    } while (cond);
    return 0;
}
"#;

const POS_PAGE_ALLOC_SHAPE: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
#define WARN_ONCE(x) ({ if (x) sink += 1; 1; })
struct page { unsigned long flags; };
extern struct page *pfn_to_page(unsigned long pfn);
extern void free_prepared_contig_range(struct page *p, unsigned long n);
extern unsigned long memdesc_section(unsigned long flags);
extern int keep_page(struct page *p);
void f(unsigned long pfn, unsigned long nr_pages, int frozen)
{
    struct page *page, *start = (void *)0;
    unsigned long nr_start = 0;
    unsigned long start_sec;
    unsigned long i;
    for (i = 0; i < nr_pages; i++) {
        int can_free = 1;
        page = pfn_to_page(pfn + i);
        WARN_ONCE(i == 3);
        if (!frozen)
            can_free = keep_page(page);
        if (!can_free) {
            if (start) {
                free_prepared_contig_range(start, i - nr_start);
                start = (void *)0;
            }
            continue;
        }
        if (start && memdesc_section(page->flags) != start_sec) {
            free_prepared_contig_range(start, i - nr_start);
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        } else if (!start) {
            start = page;
            nr_start = i;
            start_sec = memdesc_section(page->flags);
        }
    }
    if (start)
        free_prepared_contig_range(start, nr_pages - nr_start);
}
"#;

const POS_FORWARD_GOTO_LABEL_BEFORE_LOOP: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p, int d)
{
    void *g = (void *)0;
    unsigned int x;
    if (d)
        goto L;
L:
    while (c) {
        if (g) use2(g, x);
        g = p;
        x = 1;
    }
}
"#;

const POS_GOTO_LABEL_AFTER_LOOP: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p, int d)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = p;
        x = 1;
    }
    if (d)
        goto out;
out:
    return;
}
"#;

const POS_ORDINARY_ASM_AFTER_LOOP: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = p;
        x = 1;
    }
    __asm__ __volatile__("" : : : "memory");
}
"#;

const POS_ORDINARY_STMT_EXPR_NO_CONTROL: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p, int d)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = p;
        x = ({ int t = d; t; });
    }
}
"#;

const POS_ALIGNAS_DECL_NO_SHADOW: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        _Alignas(16) unsigned int y = 1;
        (void)y;
        if (g) use2(g, x);
        g = p;
        x = 1;
    }
}
"#;

const POS_BRACKET_ATTR_DECL_NO_SHADOW: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c, void *p)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        [[maybe_unused]] int y = 1;
        if (g) use2(g, x);
        g = p;
        x = 1;
    }
}
"#;

const POS_BITINT_DECL_NO_SHADOW: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        _BitInt(32) y = 1;
        (void)y;
        if (g) sink += x;
        g = p;
        x = 1;
    }
}
"#;

#[test]
fn bitint_target_shadow_still_reports() {
    check_has_uninit_profile("bitint-target-shadow", C23, BITINT_TARGET_SHADOW);
}

#[test]
fn unsigned_bitint_target_shadow_still_reports() {
    check_has_uninit_profile(
        "unsigned-bitint-target-shadow",
        C23,
        UNSIGNED_BITINT_TARGET_SHADOW,
    );
}

#[test]
fn uint128_keyword_target_shadow_still_reports() {
    // The `__UTINY_VM64__` branch selects UTiny's fused `__uint128` keyword;
    // clang validates the standard `unsigned __int128` spelling in the other.
    check_has_uninit(
        "uint128-keyword-target-shadow",
        UINT128_KEYWORD_TARGET_SHADOW,
    );
}

#[test]
fn unsigned_int128_target_shadow_still_reports() {
    check_has_uninit(
        "unsigned-int128-target-shadow",
        UNSIGNED_INT128_TARGET_SHADOW,
    );
}

#[test]
fn typeof_target_shadow_still_reports() {
    check_has_uninit("typeof-target-shadow", TYPEOF_TARGET_SHADOW);
}

#[test]
fn atomic_target_shadow_still_reports() {
    check_has_uninit("atomic-target-shadow", ATOMIC_TARGET_SHADOW);
}

#[test]
fn auto_inferred_target_shadow_still_reports() {
    check_has_uninit_profile("auto-target-shadow", C23, AUTO_TARGET_SHADOW);
}

#[test]
fn constexpr_target_shadow_still_reports() {
    check_has_uninit_profile("constexpr-target-shadow", C23, CONSTEXPR_TARGET_SHADOW);
}

#[test]
fn thread_local_target_shadow_still_reports() {
    check_has_uninit_profile(
        "thread-local-target-shadow",
        C23,
        THREAD_LOCAL_TARGET_SHADOW,
    );
}

#[test]
fn alignas_target_shadow_still_reports() {
    check_has_uninit_profile("alignas-target-shadow", C23, ALIGNAS_TARGET_SHADOW);
}

#[test]
fn enum_variable_target_shadow_still_reports() {
    check_has_uninit("enum-variable-target-shadow", ENUM_VARIABLE_TARGET_SHADOW);
}

#[test]
fn attribute_prefix_target_shadow_still_reports() {
    check_has_uninit(
        "attribute-prefix-target-shadow",
        ATTRIBUTE_PREFIX_TARGET_SHADOW,
    );
}

#[test]
fn attribute_bracket_target_shadow_still_reports() {
    check_has_uninit(
        "attribute-bracket-target-shadow",
        ATTRIBUTE_BRACKET_TARGET_SHADOW,
    );
}

#[test]
fn typedef_enum_nullptr_body_still_reports() {
    check_has_uninit("typedef-enum-nullptr-body", TYPEDEF_ENUM_NULLPTR_BODY);
}

#[test]
fn multi_declarator_target_shadow_still_reports() {
    check_has_uninit(
        "multi-declarator-target-shadow",
        MULTI_DECLARATOR_TARGET_SHADOW,
    );
}

#[test]
fn pointer_declarator_target_shadow_still_reports() {
    check_has_uninit(
        "pointer-declarator-target-shadow",
        POINTER_DECLARATOR_TARGET_SHADOW,
    );
}

#[test]
fn array_declarator_target_shadow_still_reports() {
    check_has_uninit(
        "array-declarator-target-shadow",
        ARRAY_DECLARATOR_TARGET_SHADOW,
    );
}

#[test]
fn typedef_paren_declarator_target_shadow_still_reports() {
    check_has_uninit(
        "typedef-paren-declarator-target-shadow",
        TYPEDEF_PAREN_DECLARATOR_TARGET_SHADOW,
    );
}

#[test]
fn zero_func_call_paren_int_still_reports() {
    check_has_uninit("zero-func-call-paren-int", ZERO_FUNC_CALL_PAREN_INT);
}

#[test]
fn zero_func_call_paren_ptr_still_reports() {
    check_has_uninit("zero-func-call-paren-ptr", ZERO_FUNC_CALL_PAREN_PTR);
}

#[test]
fn zero_cast_int_then_func_call_still_reports() {
    check_has_uninit("zero-cast-int-then-func-call", ZERO_CAST_INT_THEN_FUNC_CALL);
}

#[test]
fn zero_fp_variable_call_still_reports() {
    check_has_uninit("zero-fp-variable-call", ZERO_FP_VARIABLE_CALL);
}

#[test]
fn zero_shadowed_typedef_call_outer_still_reports() {
    check_has_uninit(
        "zero-shadowed-typedef-call-outer",
        ZERO_SHADOWED_TYPEDEF_CALL_OUTER,
    );
}

#[test]
fn zero_shadowed_typedef_call_inner_still_reports() {
    check_has_uninit(
        "zero-shadowed-typedef-call-inner",
        ZERO_SHADOWED_TYPEDEF_CALL_INNER,
    );
}

#[test]
fn zero_global_fp_call_still_reports() {
    check_has_uninit("zero-global-fp-call", ZERO_GLOBAL_FP_CALL);
}

#[test]
fn zero_nonzero_cast_literal_still_reports() {
    check_has_uninit("zero-nonzero-cast-literal", ZERO_NONZERO_CAST_LITERAL);
}

#[test]
fn zero_casts_and_literals_check_clean() {
    check_clean("pos-void-ptr-cast", POS_VOID_PTR_CAST);
    check_clean("pos-int-cast", POS_INT_CAST);
    check_clean("pos-unsigned-long-cast", POS_UNSIGNED_LONG_CAST);
    check_clean("pos-struct-pointer-cast", POS_STRUCT_POINTER_CAST);
    check_clean("pos-nested-paren-cast", POS_NESTED_PAREN_CAST);
    check_clean("pos-chained-cast", POS_CHAINED_CAST);
    check_clean("pos-int-literal", POS_INT_LITERAL);
    check_clean("pos-char-literal", POS_CHAR_LITERAL);
    check_clean("pos-typedef-cast", POS_TYPEDEF_CAST);
}

#[test]
fn c23_false_and_nullptr_keywords_check_clean() {
    check_clean_profile("pos-c23-false", C23, POS_C23_FALSE);
    check_clean_profile("pos-c23-nullptr", C23, POS_C23_NULLPTR);
}

#[test]
fn scatterlist_and_page_alloc_shapes_check_clean() {
    check_clean("pos-scatterlist-shape", POS_SCATTERLIST_SHAPE);
    check_clean("pos-page-alloc-shape", POS_PAGE_ALLOC_SHAPE);
}

#[test]
fn forward_goto_label_before_loop_checks_clean() {
    check_clean(
        "pos-forward-goto-label-before-loop",
        POS_FORWARD_GOTO_LABEL_BEFORE_LOOP,
    );
}

#[test]
fn goto_to_label_after_loop_checks_clean() {
    check_clean("pos-goto-label-after-loop", POS_GOTO_LABEL_AFTER_LOOP);
}

#[test]
fn ordinary_asm_after_loop_checks_clean() {
    check_clean("pos-ordinary-asm-after-loop", POS_ORDINARY_ASM_AFTER_LOOP);
}

#[test]
fn ordinary_stmt_expr_without_control_checks_clean() {
    check_clean(
        "pos-ordinary-stmt-expr-no-control",
        POS_ORDINARY_STMT_EXPR_NO_CONTROL,
    );
}

#[test]
fn non_shadow_declarations_check_clean() {
    check_clean("pos-alignas-decl-no-shadow", POS_ALIGNAS_DECL_NO_SHADOW);
    check_clean(
        "pos-bracket-attr-decl-no-shadow",
        POS_BRACKET_ATTR_DECL_NO_SHADOW,
    );
    check_clean_profile("pos-bitint-decl-no-shadow", C23, POS_BITINT_DECL_NO_SHADOW);
}
