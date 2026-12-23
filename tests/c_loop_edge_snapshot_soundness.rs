//! r18-c84: loop-crossing edge snapshot soundness.
//!
//! A goto/asm-goto/break/continue edge snapped inside a loop can execute on a
//! later iteration after the loop body/condition/post wrote a local. Any
//! null/value fact, guard, shadow guard, or path fact captured at that edge
//! that mentions a loop-written local must be scrubbed before the edge is
//! merged at a label outside the loop. Fresh facts established after the loop
//! must still work.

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

fn check_uninit_var(tag: &str, src: &str, var: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    let needle = format!("`{var}`");
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains(&needle)),
        "{tag}: check must reject `{var}` with E-CHECK-UNINIT-READ, got {diags:?}"
    );
}

// 1. Verbatim rejected probes from r18-c83 independent verification
//    (probes-c83e / probes-c83f).

const NN: &str = "static inline _Bool nn(const void *p) { return p != 0; }\n\n";

#[test]
fn neg_c83f_min_no_preloop_goto_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_uninit_var("c84-neg-c83f-min-no-preloop", &src, "q");
}

#[test]
fn neg_c83f_min_assign_not_init_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p;
    p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83f-assign-not-init", &src);
}

#[test]
fn neg_c83f_min_conditional_write_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k, int flag)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        if (flag) p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83f-conditional-write", &src);
}

#[test]
fn neg_c83f_min_do_while_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    do {
        if (m-- <= 0) goto L;
        p = &k;
    } while (1);
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83f-do-while", &src);
}

#[test]
fn neg_c83e_goto_inside_always_loop_stale_null_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) {
            goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-while", &src);
}

#[test]
fn neg_c83e_goto_inside_for_always_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    for (;;) {
        if (m-- <= 0) {
            goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-for", &src);
}

#[test]
fn neg_c83e_goto_inside_do_always_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    do {
        if (m-- <= 0) {
            goto L;
        }
        p = &k;
    } while (1);
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-do", &src);
}

#[test]
fn neg_c83e_goto_inside_loop_cond_write_duplicate_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) {
            goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-cond-dup", &src);
}

#[test]
fn neg_c83e_label_after_always_loop_fresh_fact_missing_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (m-- > 0) {
        if (m == 0) {
            goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-missing-fresh", &src);
}

#[test]
fn neg_c83e_goto_inside_nested_block_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        {
            if (m-- <= 0) {
                goto L;
            }
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-inner-block", &src);
}

#[test]
fn neg_c83e_goto_inside_for_init_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    for (int i = 0; ; i++) {
        if (m-- <= 0) {
            goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) {
        return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-c83e-for-init", &src);
}

// 2. Loop edge variants: non-constant loop, for post/init/cond writes, nested
//    loops, goto into a loop label, condition writes, shadow, plain value and
//    comparison guards, multi-variable/multi-predicate, asm goto, break and
//    continue paths.

#[test]
fn neg_while_nonconstant_goto_after_prior_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (m-- > 0) {
        if (m == 0) goto L;
        p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-while-nonconst", &src);
}

#[test]
fn neg_for_post_write_goto_before_body_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    for (;; p = &k) {
        if (m-- <= 0) goto L;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_uninit_var("c84-neg-for-post-write", &src, "q");
}

#[test]
fn neg_for_init_write_goto_inside() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    for (p = &k; ; ) {
        if (m-- <= 0) goto L;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-for-init-write", &src);
}

#[test]
fn neg_while_cond_write_goto_inside() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while ((p = &k), 1) {
        if (m-- <= 0) goto L;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-while-cond-write", &src);
}

#[test]
fn neg_for_cond_write_goto_inside() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    for (; (p = &k), 1; ) {
        if (m-- <= 0) goto L;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-for-cond-write", &src);
}

#[test]
fn neg_do_cond_write_goto_inside() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    do {
        if (m-- <= 0) goto L;
    } while ((p = &k), 1);
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-do-cond-write", &src);
}

#[test]
fn neg_do_unbraced_body_cond_write_goto_after_prev_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    do if (m-- <= 0) goto L; while ((p = &k), 1);
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-do-unbraced-cond", &src);
}

#[test]
fn neg_nested_loops_inner_write_goto_out() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        while (1) {
            if (m-- <= 0) goto L;
            p = &k;
        }
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-nested-inner", &src);
}

#[test]
fn neg_nested_loops_outer_write_goto_out() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        for (int i = 0; i < 2; i++) {
            p = &k;
        }
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-nested-outer", &src);
}

#[test]
fn neg_goto_label_inside_loop_stale_null() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
L:
        if (nn(p)) return q;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-label-inside-loop", &src);
}

#[test]
fn neg_label_inside_loop_cond_write_stale() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while ((p = &k), 1) {
L:
        if (nn(p)) return q;
        if (m-- <= 0) break;
    }
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-label-inside-loop-cond", &src);
}

#[test]
fn neg_plain_value_guard_stale_after_loop_write() {
    let src = r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (p) q = 1;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
    }
L:
    if (p) return q;
    return 0;
}
"#;
    check_has_uninit("c84-neg-plain-guard", src);
}

#[test]
fn neg_comparison_guard_stale_after_loop_write() {
    let src = r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (p != 0) q = 1;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
    }
L:
    if (p != 0) return q;
    return 0;
}
"#;
    check_has_uninit("c84-neg-cmp-guard", src);
}

#[test]
fn neg_multi_var_multi_predicate_stale_guard() {
    let src = format!(
        "{NN}{}",
        r#"static inline _Bool is_null(const void *p) { return p == 0; }
int f(int n, int m, int k)
{
    int q;
    int r;
    void *p = 0;
    void *s = 0;
    if (nn(p)) q = 1;
    if (is_null(s)) r = 1;
    if (n) {
        q = 1;
        r = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        p = &k;
        s = &k;
    }
L:
    if (nn(p)) return q + r;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-multi-var", &src);
}

#[test]
fn neg_asm_goto_inside_loop_stale_null() {
    let src = r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) asm goto("jmp %l[L];" : : : : L);
        p = &k;
    }
L:
    if (p != 0) return q;
    return 0;
}
"#;
    check_has_uninit("c84-neg-asm-goto", src);
}

#[test]
fn neg_break_before_write_stale_null() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) break;
        p = &k;
    }
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-break-stale", &src);
}

#[test]
fn neg_continue_before_write_stale_null() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k, int flag)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (flag) continue;
        if (m-- <= 0) break;
        p = &k;
    }
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-continue-stale", &src);
}

#[test]
fn neg_shadow_inner_block_outer_write_beside_it() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k, int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
    while (1) {
        if (m-- <= 0) goto done;
        {
            void *p = 0;
            p = &k;
        }
        p = &k;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c84-neg-shadow-outer-write", &src);
}

// 3. Positives that must remain clean: the four r18-c83 rejected-positive
//    fixes, freshly rebuilt facts after loops, and loops that never write the
//    guarded local.

#[test]
fn pos_c83_swapfile_retry_loop_folio_verbatim() {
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
    check_clean("c84-pos-c83-swapfile-folio", src);
}

#[test]
fn pos_c83_swapfile_retry_loop_explicit_nn_verbatim() {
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
    check_clean("c84-pos-c83-explicit-nn", src);
}

#[test]
fn pos_c83_loop_write_p_then_label_guard_verbatim() {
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
    check_clean("c84-pos-c83-loop-label-guard", src);
}

#[test]
fn pos_c83_shadow_inner_loop_same_name_verbatim() {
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
    check_clean("c84-pos-c83-shadow-inner-loop", src);
}

#[test]
fn pos_fresh_fact_after_loop_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = 0;
    while (1) {
        if (n-- <= 0) break;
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
    check_clean("c84-pos-fresh-fact-loop", src);
}

#[test]
fn pos_loop_does_not_write_guarded_local() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    if (nn(p)) {
        q = 1;
    } else if (flag) {
        goto done;
    }
    while (n-- > 0) {
        arg = 0;
    }
done:
    if (nn(p)) return q;
    return 0;
}
"#;
    check_clean("c84-pos-loop-no-write", src);
}

#[test]
fn pos_for_post_loop_write_then_rebuild_guard() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    for (int i = 0; i < n; i++, p = arg) {
        if (flag) goto next;
    next:
        ;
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
    check_clean("c84-pos-for-post-rebuild", src);
}

#[test]
fn pos_do_unbraced_cond_write_then_fresh_fact() {
    let src = r#"static inline _Bool nn(const void *p) { return p != 0; }
int f(int n, int flag, void *arg)
{
    int q;
    void *p = arg;
    do m_loop: n--; while (n > 0 && (p = arg));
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
    check_clean("c84-pos-do-unbraced-fresh", src);
}
