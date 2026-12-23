//! r18-c82: soundness regressions for summarized predicate condition keys,
//! return-type conversions, field/global arguments, and loop-carried path
//! facts.  Every negative case is a real uninitialized read that r18-c81
//! accepted; positives keep the swapfile target shape and plain bool
//! predicates working.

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

// 1. Verbatim rejected probes (r18-c81 independent verification).

#[test]
fn exp_call_cast_width_branch_verbatim() {
    let src = r#"static inline _Bool is_hi(const void *p) { return (unsigned long)p >= 0xFFFFFFFF00000000UL; }
int f(void *p)
{
    int q;
    if (is_hi((void *)(int)p)) {
        q = 1;
    }
    if (is_hi(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-exp-call-cast-width-branch", src);
}

#[test]
fn exp_call_cast_int_local_verbatim() {
    let src = r#"static inline _Bool is_hi(const void *p) { return (unsigned long)p >= 0x100000000UL; }
int f(unsigned int x)
{
    int q;
    if (is_hi((void *)(long)x)) {
        q = 1;
    }
    if (is_hi((void *)(int)x)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-exp-call-cast-int-local", src);
}

#[test]
fn exp_summary_return_narrow_verbatim() {
    let src = r#"static inline unsigned char odd(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag) goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!odd(p)) return q;
    return 0;
}
"#;
    check_has_uninit("c82-exp-summary-return-narrow", src);
}

#[test]
fn exp_field_call_mutation_verbatim() {
    let src = r#"struct S { void *f; };
static inline _Bool nn(const void *p) { return p != 0; }
void mutate(struct S *s);
int f(struct S *s)
{
    int q;
    if (nn(s->f)) {
        q = 1;
    } else {
        mutate(s);
    }
    if (nn(s->f)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-exp-field-call-mutation", src);
}

#[test]
fn exp_global_call_mutation_verbatim() {
    let src = r#"static inline _Bool present(const void *p) { return p != 0; }
void *gp;
void set_gp(void);
int f(void)
{
    int q;
    if (present(gp)) {
        q = 1;
    } else {
        set_gp();
    }
    if (present(gp)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-exp-global-call-mutation", src);
}

#[test]
fn exp_loop_stale_path_fact_verbatim() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        while (n-- > 0) {
            if (m) {
                p = 0;
                continue;
            }
            if (flag) {
                q = 1;
            } else {
                goto L;
            }
            L:
            if (!nn(p))
                return q;
        }
    }
    return 0;
}
"#;
    check_has_uninit("c82-exp-loop-stale-path-fact", src);
}

// 2. Call-argument casts and width/sign conversions cannot share a key.

#[test]
fn predicate_call_cast_short_truncation_reports() {
    let src = r#"static inline _Bool is_hi(const void *p) { return (unsigned long)p >= 0xFFFFFFFF00000000UL; }
int f(unsigned int x)
{
    int q;
    if (is_hi((void *)(long)x)) {
        q = 1;
    }
    if (is_hi((void *)(short)x)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-cast-short", src);
}

#[test]
fn predicate_call_cast_ushort_truncation_reports() {
    let src = r#"static inline _Bool is_mid(const void *p) { return (unsigned long)p == 0x8000UL; }
int f(unsigned int x)
{
    int q;
    if (is_mid((void *)(long)x)) {
        q = 1;
    }
    if (is_mid((void *)(unsigned short)x)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-cast-ushort", src);
}

#[test]
fn predicate_call_cast_parenthesized_reports() {
    let src = r#"static inline _Bool is_hi(const void *p) { return (unsigned long)p >= 0x100000000UL; }
int f(unsigned int x)
{
    int q;
    if (is_hi((void *)(long)x)) {
        q = 1;
    }
    if (is_hi(((void *)((int)x)))) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-cast-paren", src);
}

#[test]
fn predicate_call_cast_sign_extension_reports() {
    let src = r#"static inline _Bool is_hi(const void *p) { return (unsigned long)p >= 0xFFFFFFFF00000000UL; }
int f(long x)
{
    int q;
    if (is_hi((void *)(unsigned long)x)) {
        q = 1;
    }
    if (is_hi((void *)(int)x)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-cast-sign-ext", src);
}

// 3. Narrow integer return types truncate the predicate truth value.

#[test]
fn narrow_unsigned_short_predicate_reports() {
    let src = r#"static inline unsigned short narrow(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag) goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!narrow(p)) return q;
    return 0;
}
"#;
    check_has_uninit("c82-narrow-ushort", src);
}

#[test]
fn narrow_unsigned_int_predicate_reports() {
    let src = r#"static inline unsigned int narrow(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag) goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!narrow(p)) return q;
    return 0;
}
"#;
    check_has_uninit("c82-narrow-uint", src);
}

#[test]
fn narrow_signed_char_predicate_reports() {
    let src = r#"static inline signed char narrow(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag) goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!narrow(p)) return q;
    return 0;
}
"#;
    check_has_uninit("c82-narrow-schar", src);
}

#[test]
fn narrow_typedef_uchar_predicate_reports() {
    let src = r#"typedef unsigned char u8;
static inline u8 narrow(const void *p) { return (unsigned long)p; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (p) {
        if (flag) goto L;
        goto L;
    } else {
        q = 1;
    }
L:
    if (!narrow(p)) return q;
    return 0;
}
"#;
    check_has_uninit("c82-narrow-typedef", src);
}

// 4. Field/global lvalues and address-taken predicate arguments.

#[test]
fn field_call_mutation_renamed_reports() {
    let src = r#"struct S { void *f; };
static inline _Bool not_null(const void *p) { return p != 0; }
void mutate(struct S *s);
int f(struct S *s, int flag)
{
    int q;
    if (not_null(s->f)) {
        q = 1;
    } else {
        if (flag) mutate(s);
    }
    if (not_null(s->f)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-field-call-renamed", src);
}

#[test]
fn field_direct_write_reports() {
    let src = r#"struct S { void *f; };
static inline _Bool not_null(const void *p) { return p != 0; }
void *other;
int f(struct S *s)
{
    int q;
    if (not_null(s->f)) {
        q = 1;
    } else {
        s->f = &other;
    }
    if (not_null(s->f)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-field-direct-write", src);
}

#[test]
fn array_lvalue_predicate_reports() {
    let src = r#"struct S { void *f; };
static inline _Bool nn(const void *p) { return p != 0; }
int f(struct S *s)
{
    int q;
    void *arr[2];
    arr[0] = s;
    if (nn(arr[0])) {
        q = 1;
    } else {
        arr[0] = 0;
    }
    if (nn(arr[0])) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-array-lvalue", src);
}

#[test]
fn global_call_mutation_variant_reports() {
    let src = r#"static inline _Bool present(const void *p) { return p != 0; }
void *slot;
void refill(void);
int f(int flag)
{
    int q;
    if (present(slot)) {
        q = 1;
    } else {
        if (flag) refill();
    }
    if (present(slot)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-global-call-variant", src);
}

#[test]
fn predicate_arg_address_taken_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
void store(void **pp);
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    if (flag) goto out;
    if (nn(p)) goto out;
    q = 1;
out:
    store(&p);
    if (!nn(p))
        return q;
    return 0;
}
"#;
    check_has_uninit("c82-arg-address-taken", src);
}

#[test]
fn predicate_arg_alias_write_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int flag, void *arg)
{
    int q;
    void *p = arg;
    void **pp = &p;
    if (flag) goto out;
    if (nn(p)) goto out;
    q = 1;
out:
    *pp = 0;
    if (!nn(p))
        return q;
    return 0;
}
"#;
    check_has_uninit("c82-arg-alias-write", src);
}

// 5. Loop-carried facts and guards over predicate parameters.

#[test]
fn loop_pre_guard_write_after_read_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
        if (nn(p)) {
            return q;
        }
        p = arg;
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-guard-write-after", src);
}

#[test]
fn loop_label_pre_guard_write_after_read_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
L:
        if (nn(p)) {
            return q;
        }
        if (flag) {
            p = arg;
        }
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-label-guard-write-after", src);
}

#[test]
fn loop_stale_path_fact_nested_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, int flag2, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        while (n-- > 0) {
            if (flag) {
                p = 0;
                flag = 0;
                continue;
            }
            while (m-- > 0) {
                if (flag2) {
                    q = 1;
                }
            }
            if (flag2) {
                q = 1;
            } else {
                goto L;
            }
L:
            if (!nn(p)) {
                return q;
            }
        }
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-nested", src);
}

#[test]
fn loop_stale_path_fact_do_while_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        do {
            if (m) {
                p = 0;
                m = 0;
                continue;
            }
            if (flag) {
                q = 1;
            } else {
                goto L;
            }
L:
            if (!nn(p)) {
                return q;
            }
        } while (n-- > 0);
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-do-while", src);
}

#[test]
fn loop_stale_path_fact_for_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        for (int i = 0; i < n; i++) {
            if (m) {
                p = 0;
                m = 0;
                continue;
            }
            if (flag) {
                q = 1;
            } else {
                goto L;
            }
L:
            if (!nn(p)) {
                return q;
            }
        }
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-for", src);
}

#[test]
fn goto_into_loop_stale_predicate_guard_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    if (flag) goto L;
    while (n-- > 0) {
L:
        if (nn(p)) {
            return q;
        }
        p = arg;
    }
    return 0;
}
"#;
    check_has_uninit("c82-goto-into-loop-predicate-guard", src);
}

#[test]
fn loop_exit_stale_predicate_label_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, void *arg)
{
    int q;
    void *p = arg;
    if (n) {
        q = 1;
        goto L;
    }
    while (m-- > 0) {
        p = 0;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c82-loop-exit-stale-predicate-label", src);
}

#[test]
fn nested_loop_outer_write_guard_reports() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, void *start, void *arg)
{
    int q;
    void *p = start;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
        while (m-- > 0) {
            if (nn(p)) {
                return q;
            }
        }
        p = arg;
    }
    return 0;
}
"#;
    check_has_uninit("c82-nested-outer-write", src);
}

// 6. Positive targets that must remain accepted.

#[test]
fn swapfile_shape_clean() {
    let src = r#"#define MAX_ERRNO 4095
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
    check_clean("c82-pos-swapfile-shape", src);
}

#[test]
fn swapfile_custom_bool_predicate_clean() {
    let src = r#"static inline _Bool bad_ptr(const void *p) { return p == 0 || (unsigned long)p >= (unsigned long)-4095; }
struct folio { int x; };
struct folio *read_folio(int);
void release_folio(struct folio *, void *);
int f(int skip, int k)
{
    struct folio *folio = 0;
    void *h;
    if (skip) goto out;
    folio = read_folio(k);
    if (bad_ptr(folio)) goto out;
    h = (void *)(long)k;
out:
    if (!bad_ptr(folio)) release_folio(folio, h);
    return 0;
}
"#;
    check_clean("c82-pos-swapfile-custom", src);
}

#[test]
fn typedef_bool_predicate_clean() {
    let src = r#"typedef _Bool bool;
static inline bool is_err(const void *p) { return (unsigned long)p >= (unsigned long)-4095; }
static inline bool is_err_or_null(const void *p) { return !p || (unsigned long)p >= (unsigned long)-4095; }
struct folio { int x; };
struct folio *read_folio(int);
void release_folio(struct folio *, void *);
int f(int skip, int k)
{
    struct folio *folio = 0;
    void *h;
    if (skip) goto out;
    folio = read_folio(k);
    if (is_err(folio)) goto out;
    h = (void *)(long)k;
out:
    if (!is_err_or_null(folio)) release_folio(folio, h);
    return 0;
}
"#;
    check_clean("c82-pos-typedef-bool", src);
}

#[test]
fn repeat_bool_predicate_guard_clean() {
    let src = r#"static inline _Bool present(const void *p) { return p != 0; }
int f(void *arg)
{
    int q;
    void *p = arg;
    if (present(p)) {
        q = 1;
    }
    if (present(p)) {
        return q;
    }
    return 0;
}
"#;
    check_clean("c82-pos-repeat-bool", src);
}

#[test]
fn no_loop_goto_label_path_fact_clean() {
    let src = r#"static inline _Bool present(const void *p) { return p != 0; }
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
    if (!present(p)) {
        return h;
    }
    return 0;
}
"#;
    check_clean("c82-pos-noloop-goto-label", src);
}
