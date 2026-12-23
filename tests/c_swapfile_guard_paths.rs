//! r18-c81: generalized simple-predicate path guards across goto label merges.
//!
//! A unary static inline predicate whose body is a pure assertion over its
//! pointer parameter (null check and pointer-bit range comparison) is
//! summarized from its actual definition.  Goto edges and fallthrough paths
//! retain their condition facts at label merges; when every path where a
//! local is not initialized satisfies a summarized predicate, the branch
//! where that predicate is false is recorded as an initialization guard.
//! Nothing here keys on a function or variable name.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const ERR_DEFS: &str = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr) { return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
"#;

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

fn err_src(body: &str) -> String {
    format!("{ERR_DEFS}\n{body}")
}

// 1. Target shape: swap_header is only unread on folio != null && !IS_ERR.

#[test]
fn swapfile_shape_clean() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(struct folio *);
void folio_release_kmap(struct folio *, void *);
int swapon_shape(int flag, struct folio *in)
{
    struct folio *folio = 0;
    void *swap_header;
    int error = 0;
    if (flag) {
        error = -1;
        goto out;
    }
    folio = read_folio(in);
    if (IS_ERR(folio)) {
        error = -2;
        goto out;
    }
    swap_header = (void *)in;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return error;
}
"#,
    );
    check_clean("c81-swapfile-shape", &src);
}

#[test]
fn swapfile_guard_chain_shape_clean() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(struct folio *);
void folio_release_kmap(struct folio *, void *);
int swapon_chain(int flag, struct folio *in)
{
    struct folio *folio = 0;
    void *swap_header;
    int error = 0;
    if (flag) {
        error = -1;
        goto bad;
    }
    folio = read_folio(in);
    if (IS_ERR(folio)) {
        error = -2;
        goto unlock;
    }
    swap_header = (void *)in;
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
"#,
    );
    check_clean("c81-swapfile-chain", &src);
}

// 2. Renamed function/variable and a predicate written without kernel macros.

#[test]
fn renamed_predicate_and_locals_clean() {
    let src = r#"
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
    check_clean("c81-renamed-predicate", src);
}

#[test]
fn different_nonnull_predicate_clean() {
    let src = r#"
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
    check_clean("c81-nonnull-predicate", src);
}

#[test]
fn valid_range_predicate_inverse_clean() {
    let src = r#"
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
    check_clean("c81-valid-range-predicate", src);
}

#[test]
fn all_paths_assign_clean() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int c, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (c)
        swap_header = (void *)k;
    else
        swap_header = (void *)(long)k;
    folio = read_folio(k);
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_clean("c81-all-paths-assign", &src);
}

#[test]
fn macro_wrapped_predicate_clean() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
#define SAFE_FOLIO(p) (!IS_ERR_OR_NULL(p))
int f(int skip, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (skip)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    swap_header = (void *)(long)k;
out:
    if (SAFE_FOLIO(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_clean("c81-macro-predicate", &src);
}

#[test]
fn predicate_defined_after_prototype_clean() {
    let src = r#"
struct box { int x; };
static inline _Bool box_invalid(const void *p);
struct box *open_box(int);
void close_box(struct box *, void *);
int f(int skip, int k)
{
    struct box *b = 0;
    void *data;
    if (skip)
        goto out;
    b = open_box(k);
    if (box_invalid(b))
        goto out;
    data = (void *)(long)k;
out:
    if (!box_invalid(b))
        close_box(b, data);
    return 0;
}
static inline _Bool box_invalid(const void *p)
{
    return !p || (unsigned long)p >= (unsigned long)-4095;
}
"#;
    check_clean("c81-late-predicate-def", src);
}

// 3. Counterexamples: valid paths still uninitialized / wrong conditions.

#[test]
fn valid_pointer_uninit_path_reports() {
    let src = err_src(
        r#"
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
"#,
    );
    check_has_uninit("c81-valid-pointer-path", &src);
}

#[test]
fn missing_guard_reports() {
    let src = err_src(
        r#"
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
"#,
    );
    check_has_uninit("c81-missing-guard", &src);
}

#[test]
fn reversed_guard_reports() {
    let src = err_src(
        r#"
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
"#,
    );
    check_has_uninit("c81-reversed-guard", &src);
}

#[test]
fn null_only_predicate_does_not_exclude_error_pointer() {
    let src = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool only_null(const void *p) { return p == 0; }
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
    if (!only_null(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;
    check_has_uninit("c81-null-only-predicate", src);
}

#[test]
fn too_loose_range_predicate_reports() {
    let src = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool only_minus_one(const void *p)
{
    return (unsigned long)p >= (unsigned long)-1;
}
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
    if (!only_minus_one(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;
    check_has_uninit("c81-too-loose-range", src);
}

#[test]
fn guard_on_unrelated_variable_reports() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    struct folio *other;
    void *swap_header;
    if (flag)
        goto out;
    folio = read_folio(k);
    if (IS_ERR(folio))
        goto out;
    swap_header = (void *)(long)k;
    other = read_folio(k);
out:
    if (!IS_ERR_OR_NULL(other))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_has_uninit("c81-unrelated-var", &src);
}

#[test]
fn predicate_not_excluding_error_and_wrong_polarity_reports() {
    let src = r#"
#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr) { return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool only_null(const void *p) { return p == 0; }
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
    if (only_null(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;
    check_has_uninit("c81-wrong-polarity", src);
}

#[test]
fn negated_error_check_goto_reports() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int k)
{
    struct folio *folio = 0;
    void *swap_header;
    folio = read_folio(k);
    if (!IS_ERR(folio))
        goto out;
    swap_header = (void *)(long)k;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_has_uninit("c81-negated-goto", &src);
}

#[test]
fn truthy_goto_path_reports() {
    let src = err_src(
        r#"
struct folio { int x; };
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int k)
{
    struct folio *folio = 0;
    void *swap_header;
    folio = read_folio(k);
    if (folio)
        goto out;
    swap_header = (void *)(long)k;
out:
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_has_uninit("c81-truthy-goto", &src);
}

#[test]
fn guard_variable_written_in_branch_reports() {
    let src = err_src(
        r#"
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
    folio = read_folio(k);
out:
    if (!IS_ERR_OR_NULL(folio)) {
        folio = 0;
        folio_release_kmap(folio, swap_header);
    }
    return 0;
}
"#,
    );
    check_has_uninit("c81-guard-write-branch", &src);
}

#[test]
fn condition_fact_written_before_goto_reports() {
    let src = r#"
static inline _Bool looks_valid(const void *p)
{
    return p != 0 && (unsigned long)p < (unsigned long)-4095;
}
int f(void *arg)
{
    int h;
    void *p = arg;
    if (looks_valid(p)) {
        p = 0;
        goto out;
    }
    h = 1;
out:
    if (!looks_valid(p))
        return h;
    return 0;
}
"#;
    check_has_uninit("c81-stale-condition-after-write", src);
}

#[test]
fn condition_fact_written_in_else_before_goto_reports() {
    let src = r#"
static inline _Bool looks_valid(const void *p)
{
    return p != 0 && (unsigned long)p < (unsigned long)-4095;
}
int f(void *arg)
{
    int h;
    void *p = arg;
    if (looks_valid(p)) {
        h = 1;
    } else {
        p = 0;
        goto out;
    }
out:
    if (!looks_valid(p))
        return h;
    return 0;
}
"#;
    check_has_uninit("c81-stale-else-condition", src);
}

#[test]
fn guard_variable_written_after_label_reports() {
    let src = err_src(
        r#"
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
    folio = read_folio(k);
    if (!IS_ERR_OR_NULL(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#,
    );
    check_has_uninit("c81-guard-write-after-label", &src);
}

#[test]
fn side_effect_predicate_not_summarized_reports() {
    let src = r#"
int side_effect(void);
struct folio { int x; };
static inline _Bool sneaky(const void *p) { return side_effect() || p == 0; }
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (flag)
        goto out;
    folio = read_folio(k);
    swap_header = (void *)(long)k;
out:
    if (!sneaky(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;
    check_has_uninit("c81-side-effect-predicate", src);
}

#[test]
fn nonstatic_definition_not_summarized_reports() {
    let src = r#"
struct folio { int x; };
_Bool local_null_check(const void *p) { return p == 0; }
struct folio *read_folio(int);
void folio_release_kmap(struct folio *, void *);
int f(int flag, int k)
{
    struct folio *folio = 0;
    void *swap_header;
    if (flag)
        goto out;
    folio = read_folio(k);
    swap_header = (void *)(long)k;
out:
    if (!local_null_check(folio))
        folio_release_kmap(folio, swap_header);
    return 0;
}
"#;
    check_has_uninit("c81-nonstatic-predicate", src);
}

// 4. Sampled c66-c80 soundness regressions.

#[test]
fn early_exit_flow_fact_soundness_regression() {
    let clean = r#"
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
    check_clean("c81-c66-flow-clean", clean);
    let bad = r#"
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
    check_has_uninit("c81-c66-flow-bad", bad);
}

#[test]
fn goto_partial_path_soundness_regression() {
    let bad = r#"
int f(int c) {
    int err;
    if (c) { err = 1; goto out; }
    goto out;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_uninit("c81-goto-partial", bad);
}

#[test]
fn shadow_restore_soundness_regression() {
    let src = r#"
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
    check_has_uninit("c81-shadow-restore", src);
}

#[test]
fn first_iteration_direct_write_soundness_regression() {
    let src = r#"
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
    check_has_uninit("c81-first-iteration-write", src);
}
