//! r18-c85: loop-entry predicate-only scrubbing and scope-aware loop writes.
//!
//! r18-c84 scrubbed every `init_guard` that mentioned a loop-written local at
//! loop entry, dropping ordinary value/comparison guards that are still valid
//! (a zero write or self-assignment keeps `if (p)`/`if (p != 0)` safe).  It
//! also collected loop-written names by bare identifier, so an inner block
//! shadow write polluted the outer same-named binding.  These tests pin the
//! four rejected positive probes, their loop/shadow/guard variants, and the
//! still-required uninitialized-read soundness probes.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";
const NN: &str = "static inline _Bool nn(const void *p) { return p != 0; }\n\n";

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

// 1. Verbatim rejected positive probes from the r18-c84 independent review.

#[test]
fn pos_plain_guard_inside_loop_before_zero_write_verbatim() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        p = 0;
    }
    return 0;
}
"#;
    check_clean("c85-pos-loop-before-zero", src);
}

#[test]
fn pos_plain_guard_inside_loop_cmp_before_zero_write_verbatim() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p != 0) q = 1;
    while (n-- > 0) {
        if (p != 0) return q;
        p = 0;
    }
    return 0;
}
"#;
    check_clean("c85-pos-loop-cmp-before-zero", src);
}

#[test]
fn pos_plain_guard_shadow_write_in_loop_verbatim() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        {
            int p = 0;
            p = 1;
        }
    }
    return 0;
}
"#;
    check_clean("c85-pos-shadow-write-loop", src);
}

#[test]
fn pos_plain_guard_shadow_inner_loop_outer_verbatim() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        { int p = 1; p++; }
    }
    return 0;
}
"#;
    check_clean("c85-pos-shadow-inner-loop", src);
}

// 2. Loop-form, guard-form, shadow, and post-loop positive variants.

#[test]
fn pos_plain_guard_for_zero_write() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    for (int i = 0; i < n; i++) {
        if (p) return q;
        p = 0;
    }
    return 0;
}
"#;
    check_clean("c85-pos-for-zero", src);
}

#[test]
fn pos_plain_guard_do_zero_write() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    do {
        if (p) return q;
        p = 0;
    } while (n-- > 0);
    return 0;
}
"#;
    check_clean("c85-pos-do-zero", src);
}

#[test]
fn pos_plain_guard_cmp_eq_zero_for() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p == 0) q = 1;
    for (int i = 0; i < n; i++) {
        if (p == 0) return q;
        p = (void *)(long)&i;
    }
    return 0;
}
"#;
    check_clean("c85-pos-cmp-eq-zero-for", src);
}

#[test]
fn pos_plain_guard_self_assign_while() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        p = p;
    }
    return 0;
}
"#;
    check_clean("c85-pos-self-assign", src);
}

#[test]
fn pos_plain_guard_nested_two_layer_shadow() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        {
            int p = 0;
            {
                int p = 1;
                p++;
            }
            p = 2;
        }
    }
    return 0;
}
"#;
    check_clean("c85-pos-nested-shadow", src);
}

#[test]
fn pos_plain_guard_inner_for_shadow_init() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        for (int p = 0; p < 1; p++) {
            p = 2;
        }
    }
    return 0;
}
"#;
    check_clean("c85-pos-inner-for-shadow", src);
}

#[test]
fn pos_plain_guard_inner_loop_block_shadow() {
    let src = r#"int f(int n, void *p)
{
    int q;
    if (p) q = 1;
    while (n-- > 0) {
        if (p) return q;
        {
            void *p = 0;
            do {
                p = (void *)(long)&n;
                p++;
            } while (0);
        }
    }
    return 0;
}
"#;
    check_clean("c85-pos-inner-loop-block-shadow", src);
}

#[test]
fn pos_plain_guard_rebuilt_after_loop_clean() {
    let src = r#"int f(int n, void *arg)
{
    int q;
    void *p = 0;
    while (n-- > 0) {
        p = arg;
    }
    if (p) q = 1;
    if (p) return q;
    return 0;
}
"#;
    check_clean("c85-pos-rebuilt-after-loop", src);
}

#[test]
fn pos_outer_loop_do_while0_assigned_guard() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int *out, void *arg)
{
    int q;
    for (int i = 0; i < n; i++) {
        void *p;
        p = arg;
        if (nn(p)) q = 1;
        do { *out = i; } while (0);
        if (nn(p)) return q;
    }
    return 0;
}
"#
    );
    check_clean("c85-pos-outer-do0-guard", &src);
}

// 3. r18-c83 goto-edge snapshot probes (10+ verbatim).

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
    check_uninit_var("c85-neg-c83f-no-preloop", &src, "q");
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
    check_has_uninit("c85-neg-c83f-assign-not-init", &src);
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
    check_has_uninit("c85-neg-c83f-conditional-write", &src);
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
    check_has_uninit("c85-neg-c83f-do-while", &src);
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
    check_has_uninit("c85-neg-c83e-while", &src);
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
    check_has_uninit("c85-neg-c83e-for", &src);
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
    check_has_uninit("c85-neg-c83e-do", &src);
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
    check_has_uninit("c85-neg-c83e-cond-dup", &src);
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
    check_has_uninit("c85-neg-c83e-missing-fresh", &src);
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
    check_has_uninit("c85-neg-c83e-inner-block", &src);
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
    check_has_uninit("c85-neg-c83e-for-init", &src);
}

// 4. r18-c82 rejected probes verbatim.

#[test]
fn neg_c82_call_cast_width_branch_verbatim() {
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
    check_has_uninit("c85-neg-c82-cast-width", src);
}

#[test]
fn neg_c82_call_cast_int_local_verbatim() {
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
    check_has_uninit("c85-neg-c82-cast-int", src);
}

#[test]
fn neg_c82_summary_return_narrow_verbatim() {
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
    check_has_uninit("c85-neg-c82-narrow", src);
}

#[test]
fn neg_c82_field_call_mutation_verbatim() {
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
    check_has_uninit("c85-neg-c82-field", src);
}

#[test]
fn neg_c82_global_call_mutation_verbatim() {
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
    check_has_uninit("c85-neg-c82-global", src);
}

#[test]
fn neg_c82_loop_stale_path_fact_verbatim() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int flag, void *arg)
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
"#
    );
    check_has_uninit("c85-neg-c82-loop-stale", &src);
}

// 5. Key r18-c84 malicious shapes (loop type, edge kind, shadow, guards).

#[test]
fn neg_while_always_goto_before_write() {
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
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-while-always", &src);
}

#[test]
fn neg_for_always_goto_before_write() {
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
        if (m-- <= 0) goto L;
        p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-for-always", &src);
}

#[test]
fn neg_do_always_goto_before_write() {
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
        p = &k;
    } while (1);
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-do-always", &src);
}

#[test]
fn neg_while_cond_write_goto() {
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
    check_has_uninit("c85-neg-while-cond-write", &src);
}

#[test]
fn neg_for_cond_write_goto() {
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
    check_has_uninit("c85-neg-for-cond-write", &src);
}

#[test]
fn neg_for_init_write_goto() {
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
    check_has_uninit("c85-neg-for-init-write", &src);
}

#[test]
fn neg_for_post_write_goto() {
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
    check_has_uninit("c85-neg-for-post-write", &src);
}

#[test]
fn neg_do_cond_write_goto() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    do {
        if (m-- <= 0) goto L;
    } while ((p = &k), 1);
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-do-cond-write", &src);
}

#[test]
fn neg_break_before_write_stale() {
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
    check_has_uninit("c85-neg-break-stale", &src);
}

#[test]
fn neg_continue_before_write_stale() {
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
    check_has_uninit("c85-neg-continue-stale", &src);
}

#[test]
fn neg_asm_goto_inside_loop_stale() {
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
    check_has_uninit("c85-neg-asm-goto", src);
}

#[test]
fn neg_shadow_inner_goto_outer_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k, int flag)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    if (flag) goto L;
    while (1) {
        {
            int p = 0;
            p = 1;
            if (m-- <= 0) goto L;
        }
        p = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-shadow-outer-write", &src);
}

#[test]
fn neg_shadow_inner_plain_goto_outer_write() {
    let src = r#"int f(int n, int m, int k, int flag)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    if (flag) goto L;
    while (1) {
        {
            int p = 0;
            p = 1;
            if (m-- <= 0) goto L;
        }
        p = &k;
    }
L:
    if (p) return q;
    return 0;
}
"#;
    check_has_uninit("c85-neg-shadow-outer-plain", src);
}

#[test]
fn neg_outer_write_then_shadow_then_goto() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        p = &k;
        {
            int p = 0;
            p = 1;
            if (m-- <= 0) goto L;
        }
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-outer-before-shadow", &src);
}

#[test]
fn neg_outer_plain_write_then_shadow_then_goto() {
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
        p = &k;
        {
            int p = 0;
            p = 1;
            if (m-- <= 0) goto L;
        }
    }
L:
    if (p) return q;
    return 0;
}
"#;
    check_has_uninit("c85-neg-outer-plain-before-shadow", src);
}

#[test]
fn neg_plain_value_guard_stale() {
    let src = r#"int f(int n, int m, int k)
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
    }
L:
    if (p) return q;
    return 0;
}
"#;
    check_has_uninit("c85-neg-plain-stale", src);
}

#[test]
fn neg_plain_guard_loop_write_then_check() {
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
    check_has_uninit("c85-neg-plain-write-check", src);
}

#[test]
fn neg_condition_var_postinc_guard_reuse() {
    let src = r#"int f(int n, int m, int flag)
{
    int q;
    int c = flag;
    if (c) q = 1;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        c++;
    }
L:
    if (c) return q;
    return 0;
}
"#;
    check_has_uninit("c85-neg-cond-postinc", src);
}

#[test]
fn neg_null_deref_guard_stale() {
    let src = r#"int f(int n, int m, int *k)
{
    int q;
    int *p = 0;
    if (p) q = *p;
    if (n) {
        q = 1;
        goto L;
    }
    while (1) {
        if (m-- <= 0) goto L;
        p = k;
    }
L:
    if (p) return q;
    return 0;
}
"#;
    check_has_uninit("c85-neg-null-deref", src);
}

#[test]
fn neg_cast_rhs_write_in_loop() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        p = (void *)(long)&k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-cast-rhs", &src);
}

#[test]
fn neg_cast_addr_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        *(void **)(&p) = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-cast-addr", &src);
}

#[test]
fn neg_addr_of_in_loop_write() {
    let src = format!(
        "{NN}{}",
        r#"int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        void **pp = &p;
        *pp = &k;
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-addr-of", &src);
}

#[test]
fn neg_macro_write_in_loop() {
    let src = format!(
        "{NN}{}",
        r#"#define SETP() (p = &k)
int f(int n, int m, int k)
{
    int q;
    void *p = 0;
    if (n) q = 1;
    while (1) {
        if (m-- <= 0) goto L;
        SETP();
    }
L:
    if (nn(p)) return q;
    return 0;
}
"#
    );
    check_has_uninit("c85-neg-macro-write", &src);
}
