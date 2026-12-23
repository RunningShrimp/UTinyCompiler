//! r18-c86: loop-free predicate path guards for `mm/swapfile.o` (`swapon`).
//!
//! Only functions whose body tokens contain no real `for`/`while`/`do`
//! keyword enable predicate condition keys, goto/label path facts and
//! body-derived predicate guards.  Loop-containing functions keep the c80
//! behavior unchanged.  Every C source here is checked with
//! `clang -fsyntax-only -std=gnu11`.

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

const POS_SWAPFILE_SHAPE: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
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

const POS_SWAPFILE_RENAMED: &str = r#"
struct page { int x; };
static inline _Bool guard_bad_ptr(const void *q)
{
    return !q || (unsigned long)q >= (unsigned long)-4095;
}
static inline _Bool guard_err_ptr(const void *q)
{
    return (unsigned long)q >= (unsigned long)-4095;
}
struct page *fetch_page(struct page *);
void consume_page(struct page *, void *);
int mapped(int skip, struct page *arg)
{
    struct page *hpage = 0;
    unsigned char *guard_hdr;
    if (skip)
        goto cleanup;
    hpage = fetch_page(arg);
    if (guard_err_ptr(hpage))
        goto cleanup;
    guard_hdr = (unsigned char *)arg;
cleanup:
    if (!guard_bad_ptr(hpage))
        consume_page(hpage, guard_hdr);
    return 0;
}
"#;

const POS_SWAPFILE_CHAIN: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int swapon_chain(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    int error = 0;
    if (flag) {
        error = -1;
        goto bad;
    }
    folio = read_folio(k);
    if (IS_ERR(folio)) {
        error = -2;
        goto unlock;
    }
    swap_header = (void *)(long)k;
    if (flag == 2) {
        error = -3;
        goto unlock;
    }
    error = 0;
    goto out;
unlock:
    error = error;
bad:
    error = error;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return error;
}
"#;

const POS_PRED_NONNULL: &str = r#"
struct task { int x; };
static inline _Bool is_present(const void *p) { return p != 0; }
struct task *get_task(int);
void use_task(struct task *, void *);
void f(int skip, int k)
{
    struct task *t = 0;
    void *payload;
    if (skip)
        goto done;
    t = get_task(k);
    payload = (void *)t;
done:
    if (is_present(t))
        use_task(t, payload);
}
"#;

const POS_PRED_BANG_NULL: &str = r#"
struct box { int x; };
static inline _Bool is_null(const void *p) { return !p; }
struct box *open_box(int);
void close_box(struct box *, void *);
int f(int skip, int k)
{
    struct box *b = 0;
    void *data;
    if (skip)
        goto out;
    b = open_box(k);
    if (is_null(b))
        goto out;
    data = (void *)(long)k;
out:
    if (!is_null(b))
        close_box(b, data);
    return 0;
}
"#;

const POS_PRED_RANGE_INVERSE: &str = r#"
struct item { int x; };
static inline _Bool looks_valid(const void *p)
{
    return (unsigned long)p < (unsigned long)-4095;
}
struct item *get_item(int);
void consume_item(struct item *, void *);
void f(int skip, int k)
{
    struct item *it = 0;
    void *extra;
    if (skip)
        goto done;
    it = get_item(k);
    extra = (void *)k;
done:
    if (!looks_valid(it))
        consume_item(it, extra);
}
"#;

const POS_PRED_RANGE_AND: &str = r#"
static inline _Bool is_err(const void *p)
{
    return (unsigned long)p >= (unsigned long)-4095;
}
static inline _Bool bad_ptr(const void *p)
{
    return !p || ((unsigned long)p >= (unsigned long)-4095 &&
                  (unsigned long)p <= (unsigned long)-1);
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (is_err(folio))
        goto out;
    h = (void *)(long)k;
out:
    if (!bad_ptr(folio))
        release(folio, h);
    return 0;
}
"#;

const POS_GOTO_LABEL_PATH: &str = r#"
static inline _Bool present(const void *p) { return p != 0; }
int f(int flag, void *arg)
{
    int h;
    void *p = arg;
    if (!present(p)) {
        h = 1;
    } else if (flag) {
        goto out;
    } else {
        goto out;
    }
out:
    if (!present(p))
        return h;
    return 0;
}
"#;

const POS_PLAIN_GUARD: &str = r#"
int f(int a)
{
    int v;
    if (a)
        v = 1;
    if (a)
        return v;
    return 0;
}
"#;

const POS_COMPARE_GUARD: &str = r#"
int f(int flags)
{
    int v;
    if (flags == 7)
        v = 1;
    if (flags == 7)
        return v;
    return 0;
}
"#;

const NEG_SWAPFILE_VALID_PTR_PATH: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *get_folio(struct folio *);
void folio_release_kmap(struct folio *, void *);
int f(int flag, struct folio *arg)
{
    struct folio *folio = 0;
    void *swap_header;
    folio = get_folio(arg);
    if (flag)
        goto out;
    if (IS_ERR(folio))
        goto out;
    swap_header = (void *)arg;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;

const NEG_SWAPFILE_MISSING_GUARD: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    swap_header = (void *)(long)k;
out:
    folio_release_kmap(folio, swap_header);
    return 0;
}
"#;

const NEG_SWAPFILE_REVERSED_GUARD: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    swap_header = (void *)(long)k;
out:
    if (IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;

const NEG_PRED_NULL_ONLY: &str = r#"
static inline _Bool only_null(const void *p) { return p == 0; }
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if ((unsigned long)folio >= (unsigned long)-4095)
        goto out;
    h = (void *)(long)k;
out:
    if (!only_null(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_PRED_WRONG_POLARITY: &str = r#"
static inline _Bool only_null(const void *p) { return p == 0; }
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    h = (void *)(long)k;
out:
    if (only_null(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_PRED_TOO_LOOSE: &str = r#"
static inline _Bool only_minus_one(const void *p)
{
    return (unsigned long)p >= (unsigned long)-1;
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if ((unsigned long)folio >= (unsigned long)-4095)
        goto out;
    h = (void *)(long)k;
out:
    if (!only_minus_one(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_RET_U8: &str = r#"
static inline unsigned char odd(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag)
            goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!odd(p))
        return q;
    return 0;
}
"#;

const NEG_RET_U16: &str = r#"
static inline unsigned short odd(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag)
            goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!odd(p))
        return q;
    return 0;
}
"#;

const NEG_RET_INT: &str = r#"
static inline int odd(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag)
            goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!odd(p))
        return q;
    return 0;
}
"#;

const NEG_CAST_INT_ARG: &str = r#"
static inline _Bool is_hi(const void *p)
{
    return (unsigned long)p >= 0x100000000UL;
}
int f(unsigned int x)
{
    int q;
    if (is_hi((void *)(long)x))
        q = 1;
    if (is_hi((void *)(int)x))
        return q;
    return 0;
}
"#;

const NEG_CAST_SHORT_ARG: &str = r#"
static inline _Bool is_hi(const void *p)
{
    return (unsigned long)p >= 0x10000UL;
}
int f(unsigned int x)
{
    int q;
    if (is_hi((void *)(unsigned long)x))
        q = 1;
    if (is_hi((void *)(short)x))
        return q;
    return 0;
}
"#;

const NEG_FIELD_CALL_MUTATION: &str = r#"
struct S { void *f; };
static inline _Bool nn(const void *p) { return p != 0; }
void mutate(struct S *s);
int f(struct S *s)
{
    int q;
    if (nn(s->f))
        q = 1;
    else
        mutate(s);
    if (nn(s->f))
        return q;
    return 0;
}
"#;

const NEG_FIELD_DIRECT_WRITE: &str = r#"
struct S { void *f; };
static inline _Bool nn(const void *p) { return p != 0; }
void *other;
int f(struct S *s)
{
    int q;
    if (nn(s->f))
        q = 1;
    else
        s->f = &other;
    if (nn(s->f))
        return q;
    return 0;
}
"#;

const NEG_GLOBAL_CALL_MUTATION: &str = r#"
static inline _Bool present(const void *p) { return p != 0; }
void *gp;
void set_gp(void);
int f(void)
{
    int q;
    if (present(gp))
        q = 1;
    else
        set_gp();
    if (present(gp))
        return q;
    return 0;
}
"#;

const NEG_DEREF_ARG_MUTATION: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int flag, void **pp)
{
    int q;
    if (nn(*pp)) {
        q = 1;
    } else {
        if (flag)
            *pp = 0;
    }
    if (nn(*pp))
        return q;
    return 0;
}
"#;

const NEG_ADDRESS_TAKEN: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
void store(void **pp);
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (flag)
        goto out;
    if (nn(p))
        goto out;
    q = 1;
out:
    store(&p);
    if (!nn(p))
        return q;
    return 0;
}
"#;

const NEG_ALIAS_WRITE: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    void **pp = &p;
    if (flag)
        goto out;
    if (nn(p))
        goto out;
    q = 1;
out:
    *pp = 0;
    if (!nn(p))
        return q;
    return 0;
}
"#;

const NEG_STALE_FACT_AFTER_WRITE_GOTO: &str = r#"
static inline _Bool looks_valid(const void *p)
{
    return p != 0 && (unsigned long)p < (unsigned long)-4095;
}
int f(void *arg, void *q)
{
    int h;
    void *p = arg;
    if (looks_valid(p)) {
        p = q;
        goto out;
    }
    h = 1;
out:
    if (!looks_valid(p))
        return h;
    return 0;
}
"#;

const NEG_STALE_FACT_AFTER_WRITE_ELSE: &str = r#"
static inline _Bool looks_valid(const void *p)
{
    return p != 0 && (unsigned long)p < (unsigned long)-4095;
}
int f(void *arg, void *q)
{
    int h;
    void *p = arg;
    if (looks_valid(p)) {
        h = 1;
    } else {
        p = q;
        goto out;
    }
out:
    if (looks_valid(p))
        return h;
    return 0;
}
"#;

const NEG_WRITE_AFTER_LABEL: &str = r#"
static inline _Bool bad_ptr(const void *p)
{
    return !p || (unsigned long)p >= (unsigned long)-4095;
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if ((unsigned long)folio >= (unsigned long)-4095)
        goto out;
    h = (void *)(long)k;
out:
    folio = read_folio(k);
    if (!bad_ptr(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_WRITE_IN_BRANCH: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    h = (void *)(long)k;
    folio = read_folio(k);
out:
    if (!IS_ERR_OR_NULL(folio)) {
        folio = 0;
        release(folio, h);
    }
    return 0;
}
"#;

const NEG_SHADOW_GOTO: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int c, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        {
            void *p = 0;
            if (nn(p))
                (void)p;
        }
        goto L;
    } else {
        q = 1;
    }
L:
    if (nn(p))
        return q;
    return 0;
}
"#;

const NEG_SHADOW_WRITE: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int c, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    } else {
        {
            void *p = arg;
            if (nn(p))
                (void)p;
        }
        p = arg;
    }
    if (nn(p))
        return q;
    return 0;
}
"#;

const NEG_LABEL_MULTI_PATH: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        if (flag)
            goto L;
        goto L;
    } else {
        goto L;
    }
L:
    if (!nn(p))
        return q;
    return 0;
}
"#;

const NEG_LABEL_GOTO_FALSE_PRED: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int c, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        q = 1;
    } else {
        goto L;
    }
L:
    if (!nn(p))
        return q;
    return 0;
}
"#;

const NEG_FALLTHROUGH_GOTO_NULL: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int c, void *arg)
{
    int q;
    void *p = arg;
    if (!nn(p))
        goto L;
    q = 1;
L:
    if (!nn(p))
        return q;
    return 0;
}
"#;

const NEG_RANGE_OFF_BY_ONE: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool bad_ptr_off(const void *p)
{
    return !p || (unsigned long)p >= (unsigned long)-4094;
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    h = (void *)(long)k;
out:
    if (!bad_ptr_off(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_RANGE_PARTIAL_OVERLAP: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool bad_ptr_gap(const void *p)
{
    return !p ||
        ((unsigned long)p >= (unsigned long)-4095 &&
         (unsigned long)p <= (unsigned long)-3000) ||
        ((unsigned long)p >= (unsigned long)-2000 &&
         (unsigned long)p <= (unsigned long)-1);
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    h = (void *)(long)k;
out:
    if (!bad_ptr_gap(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_RANGE_EMPTY: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool bad_ptr_empty(const void *p)
{
    return !p ||
        ((unsigned long)p >= (unsigned long)-4095 && (unsigned long)p < 0);
}
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    h = (void *)(long)k;
out:
    if (!bad_ptr_empty(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_LOOP_GATE_WHILE: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p))
        q = 1;
    while (n-- > 0) {
    }
    if (nn(p))
        return q;
    return 0;
}
"#;

const NEG_LOOP_GATE_FOR: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p))
        q = 1;
    for (int i = 0; i < n; i++) {
    }
    if (nn(p))
        return q;
    return 0;
}
"#;

const NEG_LOOP_GATE_DO: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p))
        q = 1;
    do {
        n--;
    } while (n > 0);
    if (nn(p))
        return q;
    return 0;
}
"#;

const REG_EARLY_EXIT_CLEAN: &str = r#"
void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (p)
        huge = 1;
    if (!p)
        panic("no p");
    return huge;
}
"#;

const REG_EARLY_EXIT_BAD: &str = r#"
int f(int p, int q)
{
    int huge;
    if (p)
        huge = 1;
    if (q)
        return 0;
    return huge;
}
"#;

const REG_GOTO_PARTIAL: &str = r#"
int f(int c)
{
    int err;
    if (c) {
        err = 1;
        goto out;
    }
    goto out;
out:
    return err;
}
"#;

const REG_SHADOW_RESTORE: &str = r#"
int f(int p)
{
    int v;
    if (p)
        v = 1;
    {
        int v = 5;
        (void)v;
    }
    return v;
}
"#;

const REG_SAME_CONDITION_CLEAN: &str = r#"
int report(int whole, int n)
{
    int min_flt;
    if (whole)
        min_flt = 1;
    if (whole) {
        n = n + 1;
    } else {
        min_flt = 2;
    }
    return min_flt + n;
}
"#;

const REG_POINTER_GUARD_CLEAN: &str = r#"
struct node { int x; };
int read_v(int c)
{
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    }
    if (p)
        return v;
    return 0;
}
"#;

const REG_FIRST_ITERATION_BAD: &str = r#"
void *claim(void);
int read_field(void *);
int f(int n)
{
    int copy;
    void *slot;
    for (int i = 0; i < n; i++) {
        slot = claim();
        if (slot)
            copy = read_field(slot);
    }
    return copy;
}
"#;

const POS_SWAPFILE_MACRO_DO_WHILE: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
#define INIT_ONCE(p) do { (p) = (p); } while (0)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; };
struct folio *read_folio(int);
void release(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *h;
    INIT_ONCE(k);
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    h = (void *)(long)k;
out:
    if (!IS_ERR_OR_NULL(folio))
        release(folio, h);
    return 0;
}
"#;

const NEG_LOOP_GATE_SOURCE_DO_ZERO: &str = r#"
static inline _Bool nn(const void *p) { return p != 0; }
int f(int arg)
{
    int q;
    void *p = (void *)(long)arg;
    if (nn(p))
        q = 1;
    do {
        arg = arg;
    } while (0);
    if (nn(p))
        return q;
    return 0;
}
"#;

const NEG_BRANCH_MERGE_WRITE_GUARD: &str = r#"
int f(int c, int g, int h)
{
    int v;
    if (c) {
        v = 1;
    } else {
        if (g)
            v = 2;
    }
    g = h;
    if (g)
        return v;
    return 0;
}
"#;

#[test]
fn swapfile_shape_clean() {
    check_clean("c86-swapfile-shape", POS_SWAPFILE_SHAPE);
}

#[test]
fn swapfile_renamed_predicate_clean() {
    check_clean("c86-swapfile-renamed", POS_SWAPFILE_RENAMED);
}

#[test]
fn swapfile_chain_clean() {
    check_clean("c86-swapfile-chain", POS_SWAPFILE_CHAIN);
}

#[test]
fn nonnull_predicate_clean() {
    check_clean("c86-nonnull-predicate", POS_PRED_NONNULL);
}

#[test]
fn bang_null_predicate_clean() {
    check_clean("c86-bang-null-predicate", POS_PRED_BANG_NULL);
}

#[test]
fn range_inverse_predicate_clean() {
    check_clean("c86-range-inverse-predicate", POS_PRED_RANGE_INVERSE);
}

#[test]
fn range_and_predicate_clean() {
    check_clean("c86-range-and-predicate", POS_PRED_RANGE_AND);
}

#[test]
fn goto_label_path_fact_clean() {
    check_clean("c86-goto-label-path", POS_GOTO_LABEL_PATH);
}

#[test]
fn plain_guard_clean() {
    check_clean("c86-plain-guard", POS_PLAIN_GUARD);
}

#[test]
fn compare_guard_clean() {
    check_clean("c86-compare-guard", POS_COMPARE_GUARD);
}

#[test]
fn valid_pointer_uninit_path_reports() {
    check_has_uninit("c86-valid-pointer-path", NEG_SWAPFILE_VALID_PTR_PATH);
}

#[test]
fn missing_guard_reports() {
    check_has_uninit("c86-missing-guard", NEG_SWAPFILE_MISSING_GUARD);
}

#[test]
fn reversed_guard_reports() {
    check_has_uninit("c86-reversed-guard", NEG_SWAPFILE_REVERSED_GUARD);
}

#[test]
fn null_only_predicate_reports() {
    check_has_uninit("c86-null-only-predicate", NEG_PRED_NULL_ONLY);
}

#[test]
fn wrong_polarity_predicate_reports() {
    check_has_uninit("c86-wrong-polarity", NEG_PRED_WRONG_POLARITY);
}

#[test]
fn too_loose_range_predicate_reports() {
    check_has_uninit("c86-too-loose-range", NEG_PRED_TOO_LOOSE);
}

#[test]
fn narrow_u8_return_reports() {
    check_has_uninit("c86-ret-u8", NEG_RET_U8);
}

#[test]
fn narrow_u16_return_reports() {
    check_has_uninit("c86-ret-u16", NEG_RET_U16);
}

#[test]
fn narrow_int_return_reports() {
    check_has_uninit("c86-ret-int", NEG_RET_INT);
}

#[test]
fn cast_int_argument_reports() {
    check_has_uninit("c86-cast-int-arg", NEG_CAST_INT_ARG);
}

#[test]
fn cast_short_argument_reports() {
    check_has_uninit("c86-cast-short-arg", NEG_CAST_SHORT_ARG);
}

#[test]
fn field_call_mutation_reports() {
    check_has_uninit("c86-field-call-mutation", NEG_FIELD_CALL_MUTATION);
}

#[test]
fn field_direct_write_reports() {
    check_has_uninit("c86-field-direct-write", NEG_FIELD_DIRECT_WRITE);
}

#[test]
fn global_call_mutation_reports() {
    check_has_uninit("c86-global-call-mutation", NEG_GLOBAL_CALL_MUTATION);
}

#[test]
fn deref_argument_predicate_reports() {
    check_has_uninit("c86-deref-arg", NEG_DEREF_ARG_MUTATION);
}

#[test]
fn address_taken_predicate_argument_reports() {
    check_has_uninit("c86-address-taken", NEG_ADDRESS_TAKEN);
}

#[test]
fn alias_write_predicate_argument_reports() {
    check_has_uninit("c86-alias-write", NEG_ALIAS_WRITE);
}

#[test]
fn stale_fact_after_write_before_goto_reports() {
    check_has_uninit("c86-stale-write-goto", NEG_STALE_FACT_AFTER_WRITE_GOTO);
}

#[test]
fn stale_fact_after_write_in_else_reports() {
    check_has_uninit("c86-stale-write-else", NEG_STALE_FACT_AFTER_WRITE_ELSE);
}

#[test]
fn guard_variable_written_after_label_reports() {
    check_has_uninit("c86-write-after-label", NEG_WRITE_AFTER_LABEL);
}

#[test]
fn guard_variable_written_in_branch_reports() {
    check_has_uninit("c86-write-in-branch", NEG_WRITE_IN_BRANCH);
}

#[test]
fn shadow_same_name_goto_reports() {
    check_has_uninit("c86-shadow-goto", NEG_SHADOW_GOTO);
}

#[test]
fn shadow_same_name_write_reports() {
    check_has_uninit("c86-shadow-write", NEG_SHADOW_WRITE);
}

#[test]
fn label_multi_path_mixed_facts_reports() {
    check_has_uninit("c86-label-multi-path", NEG_LABEL_MULTI_PATH);
}

#[test]
fn label_goto_false_predicate_reports() {
    check_has_uninit("c86-label-goto-false", NEG_LABEL_GOTO_FALSE_PRED);
}

#[test]
fn fallthrough_goto_null_path_reports() {
    check_has_uninit("c86-fallthrough-goto-null", NEG_FALLTHROUGH_GOTO_NULL);
}

#[test]
fn range_off_by_one_reports() {
    check_has_uninit("c86-range-off-by-one", NEG_RANGE_OFF_BY_ONE);
}

#[test]
fn range_partial_overlap_reports() {
    check_has_uninit("c86-range-gap", NEG_RANGE_PARTIAL_OVERLAP);
}

#[test]
fn range_empty_reports() {
    check_has_uninit("c86-range-empty", NEG_RANGE_EMPTY);
}

#[test]
fn loop_gate_disables_predicate_paths() {
    check_has_uninit("c86-loop-while", NEG_LOOP_GATE_WHILE);
    check_has_uninit("c86-loop-for", NEG_LOOP_GATE_FOR);
    check_has_uninit("c86-loop-do", NEG_LOOP_GATE_DO);
    check_has_uninit("c86-loop-source-do-zero", NEG_LOOP_GATE_SOURCE_DO_ZERO);
}

#[test]
fn macro_zero_do_while_keeps_predicate_paths() {
    check_clean("c86-macro-do-while", POS_SWAPFILE_MACRO_DO_WHILE);
}

#[test]
fn branch_merge_preserved_guard_after_write_reports() {
    check_has_uninit("c86-branch-merge-guard-write", NEG_BRANCH_MERGE_WRITE_GUARD);
}

#[test]
fn early_exit_flow_fact_regression() {
    check_clean("c86-reg-early-clean", REG_EARLY_EXIT_CLEAN);
    check_has_uninit("c86-reg-early-bad", REG_EARLY_EXIT_BAD);
}

#[test]
fn goto_partial_regression() {
    check_has_uninit("c86-reg-goto-partial", REG_GOTO_PARTIAL);
}

#[test]
fn shadow_restore_regression() {
    check_has_uninit("c86-reg-shadow-restore", REG_SHADOW_RESTORE);
}

#[test]
fn same_condition_guard_regression() {
    check_clean("c86-reg-same-condition", REG_SAME_CONDITION_CLEAN);
}

#[test]
fn pointer_guard_regression() {
    check_clean("c86-reg-pointer-guard", REG_POINTER_GUARD_CLEAN);
}

#[test]
fn first_iteration_direct_write_regression() {
    check_has_uninit("c86-reg-first-iteration", REG_FIRST_ITERATION_BAD);
}
