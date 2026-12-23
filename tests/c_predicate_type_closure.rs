//! r18-c87: predicate-summary type closure and `__builtin_expect` long semantics.
//!
//! Covers integer specifier combinations (`short int`, `unsigned short int`,
//! order permutations, `long`/`long long`, `signed char`/`unsigned char`,
//! `_Bool`/typedef bool, conservative `__int128` rejection), boundary
//! constants (65536, 65535, 0xffff, -1, UINT64_MAX), `__builtin_expect`
//! returning signed 64-bit `long` with unevaluated constant `expected`, and
//! conservative rejection of volatile/atomic qualified predicate parameters.
//! Every C source here is checked with `clang -fsyntax-only -std=gnu11`.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn diags_of(out: &utiny_compiler::CheckOutcome) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect()
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        out.ok,
        "{tag}: check must accept the TU, got: {:?}",
        diags_of(&out)
    );
}

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
}

const EXP_SHORT_INT_CAST: &str = r#"
static _Bool bad(const void *p) { return (long)p == (short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (bad(p))
        use_t(p, h);
    return 0;
}
"#;

const EXP_UNSIGNED_SHORT_INT_CAST: &str = r#"
static _Bool bad(const void *p) { return (long)p == (unsigned short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (bad(p))
        use_t(p, h);
    return 0;
}
"#;

const EXP_BUILTIN_EXPECT_SIGNED: &str = r#"
static _Bool bad(const void *p) { return __builtin_expect((unsigned long)p, 1) < -1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!bad(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_INT_SHORT_ORDER_65536: &str = r#"
static _Bool P(const void *p) { return (long)p == (int short)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_UNSIGNED_INT_SHORT_ORDER_65536: &str = r#"
static _Bool P(const void *p) { return (unsigned long)p == (unsigned int short)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_SHORT_UNSIGNED_ORDER_65536: &str = r#"
static _Bool P(const void *p) { return (unsigned long)p == (short unsigned int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_SIGNED_SHORT_INT_0XFFFF_NEG1: &str = r#"
static _Bool P(const void *p) { return (long)p == (signed short int)0xffff; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_SHORT_INT_65535_NEG1: &str = r#"
static _Bool P(const void *p) { return (long)p == (short int)65535; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_LONG_INT_NEG1: &str = r#"
static _Bool P(const void *p) { return (long)p == (long int)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_UNSIGNED_LONG_MAX: &str = r#"
static _Bool P(const void *p)
{
    return (unsigned long)p == (unsigned long)18446744073709551615UL;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_LONG_LONG_NEG1: &str = r#"
static _Bool P(const void *p) { return (long long)p == (long long)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_LONG_UNSIGNED_ORDER_NEG1: &str = r#"
static _Bool P(const void *p) { return (unsigned long)p == (long unsigned int)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_SIGNED_CHAR_0XFF: &str = r#"
static _Bool P(const void *p) { return (long)p == (signed char)0xff; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_UNSIGNED_CHAR_255: &str = r#"
static _Bool P(const void *p)
{
    return (unsigned long)p == (unsigned long)(unsigned char)255;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_UNSIGNED_SHORT_INT_0X1FFFF: &str = r#"
static _Bool P(const void *p)
{
    return (unsigned long)p == (unsigned long)(unsigned short int)0x1ffff;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_CAST_VOLATILE: &str = r#"
static _Bool P(const void *p) { return (volatile unsigned long)p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_INT128_CAST: &str = r#"
static _Bool P(const void *p) { return (unsigned __int128)(long)p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_BOOL_CAST_PARAM: &str = r#"
static _Bool P(const void *p) { return (_Bool)p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_BOOL_TYPEDEF_CAST: &str = r#"
typedef _Bool bool_t;
static _Bool P(const void *p) { return (bool_t)0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_INT_LONG_ORDER_CLEAN: &str = r#"
static _Bool P(const void *p) { return (int long)p == (long)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_INT_LONG_LONG_ORDER_CLEAN: &str = r#"
static _Bool P(const void *p) { return (int long long)p == (long long)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_LONG_INT_ORDER_CLEAN: &str = r#"
static _Bool P(const void *p) { return (long int)p == (long)-1; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_SHORT_INT_NARROW_FALSE: &str = r#"
static _Bool P(const void *p) { return (long)p != (short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_UNSIGNED_SHORT_INT_NARROW_FALSE: &str = r#"
static _Bool P(const void *p) { return (unsigned long)p != (unsigned short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_SHORT_INT_TRUTH_ZERO: &str = r#"
static _Bool P(const void *p) { return (short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_SHORT_INT_NEGATIVE_ZERO: &str = r#"
static _Bool P(const void *p) { return (short int)-65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_SHORT_INT_EQ_COMPLEMENT: &str = r#"
static _Bool P(const void *p) { return (long)p == (short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_UNSIGNED_SHORT_INT_EQ_COMPLEMENT: &str = r#"
static _Bool P(const void *p) { return (long)p == (unsigned short int)65536; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_SWAPFILE_LIKELY: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define likely(x) __builtin_expect(!!(x), 1)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return likely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int swapon_shape(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    int error = 0;
    if (flag) {
        error = -1;
        goto out;
    }
    folio = read_folio(k);
    if (IS_ERR(folio)) {
        error = -2;
        goto out;
    }
    swap_header = (void *)(long)k;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return error;
}
"#;

const POS_EXPECT_NORMAL_BOOL: &str = r#"
static _Bool P(const void *p) { return __builtin_expect(p != 0, 1); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_CAST_LONG_NE_ZERO: &str = r#"
static _Bool P(const void *p) { return __builtin_expect((long)p, 1) != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_NOT_CAST_LONG: &str = r#"
static _Bool P(const void *p) { return !__builtin_expect((long)p, 0); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_RANGE_BOOL: &str = r#"
static _Bool P(const void *p) { return __builtin_expect((unsigned long)p >= 4096, 0); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_EXPECTED_TYPE: &str = r#"
static _Bool P(const void *p) { return __builtin_expect(p != 0, (signed char)-1); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_EXPECT_EXPECTED_ULONG: &str = r#"
static _Bool P(const void *p) { return __builtin_expect(p != 0, (unsigned long)-1); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_CONST_POINTER_PARAM: &str = r#"
static _Bool P(void * const p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_SIGNED_GT_NEG2: &str = r#"
static _Bool P(const void *p) { return __builtin_expect((unsigned long)p, 1) > -2; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_SIGNED_LT_ZERO: &str = r#"
static _Bool P(const void *p) { return __builtin_expect((long)p, 1) < 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_HIGH_POINTER_EQ_HIGHBIT: &str = r#"
static _Bool P(const void *p)
{
    return __builtin_expect((unsigned long)p, 1) == (long)0x8000000000000000UL;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_SIGNED_EQ_NEG1: &str = r#"
static _Bool P(const void *p)
{
    return __builtin_expect((unsigned long)p, 1) == -1;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_EMBED_AND: &str = r#"
static _Bool P(const void *p)
{
    return __builtin_expect((unsigned long)p, 1) < -1 && (p == 0);
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_EMBED_OR: &str = r#"
static _Bool P(const void *p)
{
    return __builtin_expect((unsigned long)p, 1) < -1 || (long)p == -1;
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (!P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_EMBED_NOT: &str = r#"
static _Bool P(const void *p)
{
    return !(__builtin_expect((unsigned long)p, 1) < -1);
}
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_SIDE_EFFECT: &str = r#"
int side;
static _Bool P(const void *p) { return __builtin_expect(p != 0, (side++, 0)); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_EXPECTED_PARAM: &str = r#"
static _Bool P(const void *p) { return __builtin_expect(p != 0, (long)p); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_EXPECT_EXPECTED_TYPE_TRUE: &str = r#"
static _Bool P(const void *p) { return __builtin_expect(p == 0, (unsigned long)-1); }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_VOLATILE_POINTEE_PARAM: &str = r#"
static _Bool P(volatile void *p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_VOLATILE_POINTER_PARAM: &str = r#"
static _Bool P(void * volatile p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_CONST_VOLATILE_POINTEE_PARAM: &str = r#"
static _Bool P(const volatile void *p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_ATOMIC_POINTER_PARAM: &str = r#"
static _Bool P(void * _Atomic p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_VOLATILE_INNER_POINTER_PARAM: &str = r#"
static _Bool P(volatile void **p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_TYPEDEF_VOLATILE_CAST: &str = r#"
typedef volatile unsigned long vulong;
static _Bool P(const void *p) { return (vulong)p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const NEG_TYPEDEF_VOLATILE_PTR_PARAM: &str = r#"
typedef volatile void *vptr;
static _Bool P(vptr p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

const POS_TYPEDEF_CONST_PTR_PARAM: &str = r#"
typedef const void *cptr;
static _Bool P(cptr p) { return p != 0; }
void use_t(void *p, void *h);
int f(int flag)
{
    void *h;
    void *p = 0;
    if (flag)
        goto out;
    p = (void *)(long)1;
    h = (void *)1;
out:
    if (P(p))
        use_t(p, h);
    return 0;
}
"#;

#[test]
fn short_int_cast_exploits_report_uninit() {
    check_has_uninit("c87-exp-short-int", EXP_SHORT_INT_CAST);
    check_has_uninit("c87-exp-ushort-int", EXP_UNSIGNED_SHORT_INT_CAST);
    check_has_uninit("c87-exp-expect-signed", EXP_BUILTIN_EXPECT_SIGNED);
}

#[test]
fn short_int_specifier_order_narrows_to_zero() {
    check_has_uninit("c87-neg-int-short", NEG_INT_SHORT_ORDER_65536);
    check_has_uninit("c87-neg-uint-short", NEG_UNSIGNED_INT_SHORT_ORDER_65536);
    check_has_uninit("c87-neg-short-uint", NEG_SHORT_UNSIGNED_ORDER_65536);
}

#[test]
fn integer_cast_boundaries_narrow() {
    check_has_uninit("c87-neg-sshort-ffff", NEG_SIGNED_SHORT_INT_0XFFFF_NEG1);
    check_has_uninit("c87-neg-short-65535", NEG_SHORT_INT_65535_NEG1);
    check_has_uninit("c87-neg-long-int-neg1", NEG_LONG_INT_NEG1);
    check_has_uninit("c87-neg-ulong-max", NEG_UNSIGNED_LONG_MAX);
    check_has_uninit("c87-neg-longlong-neg1", NEG_LONG_LONG_NEG1);
    check_has_uninit("c87-neg-ulong-order", NEG_LONG_UNSIGNED_ORDER_NEG1);
    check_has_uninit("c87-neg-schar-ff", NEG_SIGNED_CHAR_0XFF);
    check_has_uninit("c87-neg-uchar-255", NEG_UNSIGNED_CHAR_255);
    check_has_uninit("c87-neg-ushort-1ffff", NEG_UNSIGNED_SHORT_INT_0X1FFFF);
}

#[test]
fn conservative_type_rejections_report_uninit() {
    check_has_uninit("c87-neg-cast-volatile", NEG_CAST_VOLATILE);
    check_has_uninit("c87-neg-int128", NEG_INT128_CAST);
    check_has_uninit("c87-neg-bool-param", NEG_BOOL_CAST_PARAM);
}

#[test]
fn positive_long_order_and_bool_typedef_clean() {
    check_clean("c87-pos-bool-typedef", POS_BOOL_TYPEDEF_CAST);
    check_clean("c87-pos-int-long", POS_INT_LONG_ORDER_CLEAN);
    check_clean("c87-pos-int-longlong", POS_INT_LONG_LONG_ORDER_CLEAN);
    check_clean("c87-pos-long-int", POS_LONG_INT_ORDER_CLEAN);
}

#[test]
fn narrowing_positive_predicates_clean() {
    check_clean("c87-pos-short-narrow-false", POS_SHORT_INT_NARROW_FALSE);
    check_clean(
        "c87-pos-ushort-narrow-false",
        POS_UNSIGNED_SHORT_INT_NARROW_FALSE,
    );
    check_clean("c87-pos-short-truth-zero", POS_SHORT_INT_TRUTH_ZERO);
    check_clean("c87-pos-short-neg-zero", POS_SHORT_INT_NEGATIVE_ZERO);
    check_clean("c87-pos-short-eq-complement", POS_SHORT_INT_EQ_COMPLEMENT);
    check_clean(
        "c87-pos-ushort-eq-complement",
        POS_UNSIGNED_SHORT_INT_EQ_COMPLEMENT,
    );
}

#[test]
fn expect_positive_predicates_clean() {
    check_clean("c87-pos-expect-swapfile", POS_EXPECT_SWAPFILE_LIKELY);
    check_clean("c87-pos-expect-bool", POS_EXPECT_NORMAL_BOOL);
    check_clean("c87-pos-expect-cast-long", POS_EXPECT_CAST_LONG_NE_ZERO);
    check_clean("c87-pos-expect-not-cast", POS_EXPECT_NOT_CAST_LONG);
    check_clean("c87-pos-expect-range", POS_EXPECT_RANGE_BOOL);
    check_clean("c87-pos-expect-type", POS_EXPECT_EXPECTED_TYPE);
    check_clean("c87-pos-expect-ulong", POS_EXPECT_EXPECTED_ULONG);
    check_clean("c87-pos-const-pointer", POS_CONST_POINTER_PARAM);
}

#[test]
fn expect_signed_and_embedded_exploits_report_uninit() {
    check_has_uninit("c87-neg-expect-gt-neg2", NEG_EXPECT_SIGNED_GT_NEG2);
    check_has_uninit("c87-neg-expect-lt-zero", NEG_EXPECT_SIGNED_LT_ZERO);
    check_has_uninit("c87-neg-expect-highbit", NEG_EXPECT_HIGH_POINTER_EQ_HIGHBIT);
    check_has_uninit("c87-neg-expect-eq-neg1", NEG_EXPECT_SIGNED_EQ_NEG1);
    check_has_uninit("c87-neg-expect-and", NEG_EXPECT_EMBED_AND);
    check_has_uninit("c87-neg-expect-or", NEG_EXPECT_EMBED_OR);
    check_has_uninit("c87-neg-expect-not", NEG_EXPECT_EMBED_NOT);
}

#[test]
fn expect_expected_argument_handling() {
    check_has_uninit("c87-neg-expect-side", NEG_EXPECT_SIDE_EFFECT);
    check_has_uninit("c87-neg-expect-param", NEG_EXPECT_EXPECTED_PARAM);
    check_has_uninit("c87-neg-expect-type-true", NEG_EXPECT_EXPECTED_TYPE_TRUE);
}

#[test]
fn volatile_and_atomic_predicate_params_rejected() {
    check_has_uninit("c87-neg-vol-pointee", NEG_VOLATILE_POINTEE_PARAM);
    check_has_uninit("c87-neg-vol-pointer", NEG_VOLATILE_POINTER_PARAM);
    check_has_uninit("c87-neg-cvol-pointee", NEG_CONST_VOLATILE_POINTEE_PARAM);
    check_has_uninit("c87-neg-atomic-pointer", NEG_ATOMIC_POINTER_PARAM);
    check_has_uninit("c87-neg-vol-inner", NEG_VOLATILE_INNER_POINTER_PARAM);
    check_has_uninit("c87-neg-td-vol-cast", NEG_TYPEDEF_VOLATILE_CAST);
    check_has_uninit("c87-neg-td-vol-ptr", NEG_TYPEDEF_VOLATILE_PTR_PARAM);
    check_clean("c87-pos-td-const-ptr", POS_TYPEDEF_CONST_PTR_PARAM);
}
