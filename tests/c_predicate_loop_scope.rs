//! r18-c83: loop-written predicate scope soundness.
//!
//! Predicate facts and guards captured before a loop may not be relied on
//! when the loop body/header/post can write their locals, but a loop must
//! not permanently poison a variable name: fresh predicate facts built after
//! the loop (or after a shadowing loop in an inner scope) stay usable.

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

// 1. Verbatim rejected positive probes from r18-c82 verification.

#[test]
fn pos_swapfile_retry_loop_folio_verbatim() {
    let src = r#"#define MAX_ERRNO 4095
#define unlikely(x) __builtin_expect(!!(x), 0)
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline _Bool IS_ERR(const void *ptr){ return IS_ERR_VALUE((unsigned long)ptr); }
static inline _Bool IS_ERR_OR_NULL(const void *ptr){ return unlikely(!ptr) || IS_ERR_VALUE((unsigned long)ptr); }
struct folio { int x; }; struct folio *read_folio(int); int retry_folio(int); void release_folio(struct folio*,void*);
int swapon_retry(int flag,int k){
 struct folio *folio=0; void *hdr; int err=0;
 if(flag){ err=-1; goto out; }
 folio=read_folio(k);
 while(retry_folio(k)){ folio=read_folio(k); }
 if(IS_ERR(folio)){ err=-2; goto out; }
 hdr=(void*)(long)k;
out:
 if(!IS_ERR_OR_NULL(folio)) release_folio(folio,hdr);
 return err;
}
"#;
    check_clean("c83-pos-swapfile-retry-folio", src);
}

#[test]
fn pos_swapfile_retry_loop_explicit_nn_verbatim() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }

struct item { int x; };
struct item *fetch_item(int);
int retry_item(int);
void consume_item(struct item *, void *);
int f(int skip, int k)
{
    struct item *it = 0;
    void *payload;
    if (skip) goto out;
    it = fetch_item(k);
    while (retry_item(k)) {
        it = fetch_item(k);
    }
    if (nn(it)) {
        payload = (void *)(long)k;
    } else {
        goto out;
    }
out:
    if (nn(it))
        consume_item(it, payload);
    return 0;
}
"#;
    check_clean("c83-pos-swapfile-retry-explicit-nn", src);
}

#[test]
fn pos_loop_write_p_then_label_guard_verbatim() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }

int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    while (n-- > 0) {
        p = arg;
    }
    if (nn(p)) {
        q = 1;
    } else {
        if (flag) goto done;
    }
done:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_clean("c83-pos-loop-write-p-label-guard", src);
}

#[test]
fn pos_shadow_inner_loop_same_name_verbatim() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }

int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    {
        int p = 0;
        while (n-- > 0) {
            p = 1;
        }
    }
    if (nn(p)) {
        q = 1;
    } else {
        if (flag) goto done;
    }
done:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_clean("c83-pos-shadow-inner-loop", src);
}

// 2. Positive variants: fresh facts after for/do/while loops, multiple and
// nested loops, and shadowing loops that leave outer facts intact.

#[test]
fn pos_for_loop_write_p_then_label_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    for (int i = 0; i < n; i++) {
        p = arg;
    }
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-for-loop-label-guard", src);
}

#[test]
fn pos_do_loop_write_p_then_label_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    do {
        p = arg;
    } while (n-- > 0);
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-do-loop-label-guard", src);
}

#[test]
fn pos_nested_loops_then_new_fact() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, void *arg)
{
    int q;
    void *p = arg;
    while (n-- > 0) {
        while (m-- > 0) {
            p = arg;
        }
        p = arg;
    }
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-nested-loops-new-fact", src);
}

#[test]
fn pos_multiple_loops_then_new_fact() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int m, int flag, void *arg)
{
    int q;
    void *p = arg;
    while (n-- > 0) {
        p = arg;
    }
    for (int i = 0; i < m; i++) {
        p = arg;
    }
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-multiple-loops-new-fact", src);
}

#[test]
fn pos_pre_loop_fact_invalidated_then_rebuilt_after_loop() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
        p = arg;
    }
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-rebuild-after-loop", src);
}

#[test]
fn pos_shadow_loop_preserves_outer_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        q = 1;
    }
    {
        int p = 0;
        while (n-- > 0) {
            p = 1;
        }
    }
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c83-pos-shadow-preserves-outer", src);
}

#[test]
fn pos_goto_after_loop_with_fresh_fact() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
struct item { int x; };
struct item *fetch(int);
void consume(struct item *, void *);
int f(int skip, int n, int k)
{
    struct item *it = 0;
    void *payload;
    if (skip) goto out;
    it = fetch(k);
    while (n-- > 0) {
        it = fetch(k);
    }
    if (!nn(it)) goto out;
    payload = (void *)(long)k;
out:
    if (nn(it)) consume(it, payload);
    return 0;
}
"#;
    check_clean("c83-pos-goto-after-loop-fresh", src);
}

// 3. Original r18-c81 soundness probes (unchanged).

#[test]
fn neg_c81_call_cast_width_branch() {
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
    check_has_uninit("c83-neg-c81-cast-width", src);
}

#[test]
fn neg_c81_call_cast_int_local() {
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
    check_has_uninit("c83-neg-c81-cast-int", src);
}

#[test]
fn neg_c81_summary_return_narrow() {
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
    check_has_uninit("c83-neg-c81-narrow", src);
}

#[test]
fn neg_c81_field_call_mutation() {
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
    check_has_uninit("c83-neg-c81-field-mutation", src);
}

#[test]
fn neg_c81_global_call_mutation() {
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
    check_has_uninit("c83-neg-c81-global-mutation", src);
}

#[test]
fn neg_c81_loop_stale_path_fact() {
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
    check_has_uninit("c83-neg-c81-loop-stale", src);
}

// 4. r18-c82 loop stale probes and new loop-scope negatives.

#[test]
fn neg_loop_pre_guard_write_after_read() {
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
    check_has_uninit("c83-neg-loop-guard-after", src);
}

#[test]
fn neg_loop_label_pre_guard_write_after_read() {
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
    check_has_uninit("c83-neg-loop-label-guard-after", src);
}

#[test]
fn neg_loop_stale_path_do() {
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
    check_has_uninit("c83-neg-loop-stale-do", src);
}

#[test]
fn neg_loop_stale_path_nested() {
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
    check_has_uninit("c83-neg-loop-stale-nested", src);
}

#[test]
fn neg_goto_into_for_loop_stale_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    if (flag) goto L;
    for (int i = 0; i < n; i++) {
L:
        if (nn(p)) {
            return q;
        }
        p = arg;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-goto-into-for", src);
}

#[test]
fn neg_loop_stale_path_for() {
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
    check_has_uninit("c83-neg-loop-stale-for", src);
}

#[test]
fn neg_goto_into_while_loop_stale_guard() {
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
    check_has_uninit("c83-neg-goto-into-while", src);
}

#[test]
fn neg_goto_into_do_loop_stale_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    if (flag) goto L;
    do {
L:
        if (nn(p)) {
            return q;
        }
        p = arg;
    } while (n-- > 0);
    return 0;
}
"#;
    check_has_uninit("c83-neg-goto-into-do", src);
}

#[test]
fn neg_loop_exit_stale_predicate_label() {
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
    check_has_uninit("c83-neg-loop-exit-stale-label", src);
}

#[test]
fn neg_loop_writes_p_then_label_uses_old_fact() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int k)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-loop-old-fact-label", src);
}

#[test]
fn neg_loop_exit_without_rebuilt_fact() {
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
    check_has_uninit("c83-neg-loop-exit-no-rebuild", src);
}

#[test]
fn neg_goto_out_of_loop_stale_label() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    if (nn(p)) {
        q = 1;
    }
    while (n-- > 0) {
        if (flag) {
            p = arg;
            goto done;
        }
        p = arg;
    }
done:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-goto-out-loop", src);
}

#[test]
fn neg_shadow_inner_loop_outer_old_fact_not_reused() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, void *arg)
{
    int q;
    void *p = arg;
    {
        int inner = 0;
        void *p = 0;
        while (n-- > 0) {
            p = &inner;
        }
        if (nn(p)) {
            q = 1;
        }
    }
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-shadow-outer-reuse", src);
}

#[test]
fn neg_nested_loop_outer_write_guard() {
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
    check_has_uninit("c83-neg-nested-outer-write", src);
}

// 5. Unbraced do-while condition writes must invalidate pre-loop facts.

#[test]
fn neg_do_unbraced_shortcircuit_write() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }

int f(int n, int m, void *arg)
{
    int q;
    void *p = arg;
    if (n) {
        q = 1;
        goto L;
    }
    do m--; while (m > 0 && (p = 0));
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-do-unbraced-shortcircuit", src);
}

#[test]
fn neg_do_unbraced_bang_write() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }

int f(int n, int m, void *arg)
{
    int q;
    void *p = arg;
    if (n) {
        q = 1;
        goto L;
    }
    do m--; while (m > 0 && !(p = 0));
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#;
    check_has_uninit("c83-neg-do-unbraced-bang", src);
}
