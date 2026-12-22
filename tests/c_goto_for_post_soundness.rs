//! r18-c73: soundness of dead `for` post expressions when a function-level
//! `goto` can enter a label defined inside the loop body.
//!
//! A `for` post expression that is unreachable from the loop head is only a
//! dead zone when no `goto` can detour into a labeled statement in the body.
//! With such a detour, the post expression can run at runtime and must keep
//! the pre-c72 (parent) lowering and diagnostic behavior. Every embedded C
//! source is validated with `clang -fsyntax-only -std=gnu11`.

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

/// Asserts the TU is rejected with `E-CHECK-UNINIT-READ` on a read of `var`.
fn check_uninit_var(tag: &str, src: &str, var: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok,
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
    let needle = format!("`{var}`");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains(&needle))
        .unwrap_or_else(|| panic!("{tag}: missing E-CHECK-UNINIT-READ for `{var}`, got {diags:?}"));
    let primary = diag
        .primary
        .as_ref()
        .expect("E-CHECK-UNINIT-READ must carry a primary span");
    assert_eq!(
        &src[primary.start..primary.end],
        var,
        "{tag}: uninit diagnostic span must cover `{var}`, got {diags:?}"
    );
}

#[test]
fn neg_goto_into_body_dead_post_read_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-body-post-read", src, "x");
}

#[test]
fn neg_goto_into_body_dead_post_stmtexpr_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; ({ x; })) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-body-post-stmtexpr", src, "x");
}

#[test]
fn neg_goto_into_body_dead_post_call_verbatim() {
    let src = r#"int side(int);
int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; side(x)) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-body-post-call", src, "x");
}

#[test]
fn neg_goto_after_loop_dead_post_read_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    if (d)
        goto inside;
    return y;
}
"#;
    check_uninit_var("r18c73-goto-after-post-read", src, "x");
}

#[test]
fn neg_goto_in_nested_block_before_loop() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d) {
        goto inside;
    }
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-nested-before-loop", src, "x");
}

#[test]
fn neg_goto_to_nested_block_label() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; x) {
        return 0;
        {
        inside:
            ;
        }
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-nested-block-label", src, "x");
}

#[test]
fn neg_goto_to_nested_block_label_after_loop() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    for (; c; x) {
        return 0;
        {
        inside:
            ;
        }
    }
    if (d)
        goto inside;
    return y;
}
"#;
    check_uninit_var("r18c73-goto-nested-label-after", src, "x");
}

#[test]
fn neg_goto_into_body_post_compound_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; x += 1) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-post-compound", src, "x");
}

#[test]
fn neg_goto_into_body_post_member_read() {
    let src = r#"struct Box { int value; };
int f(int c, int d, struct Box *b)
{
    struct Box *p;
    int y = 0;
    if (d)
        goto inside;
    for (; c; b->value = p->value) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-post-member", src, "p");
}

#[test]
fn neg_goto_into_body_post_index_read() {
    let src = r#"int f(int c, int d, int *p)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; p[x] = 1) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-post-index", src, "x");
}

#[test]
fn neg_goto_into_body_post_inc_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; x++) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-post-inc", src, "x");
}

#[test]
fn neg_goto_into_body_post_call_nested_label() {
    let src = r#"int side(int);
int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c; side(x)) {
        return 0;
        {
        inside:
            ;
        }
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-post-call-nested", src, "x");
}

#[test]
fn neg_goto_into_body_const_true_cond_post_read() {
    let src = r#"int f(int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (;; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-const-true-post", src, "x");
}

#[test]
fn neg_goto_into_body_nonconst_cond_post_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto inside;
    for (; c > 1; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-nonconst-post", src, "x");
}

#[test]
fn neg_inner_goto_in_body_dead_post_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    for (; c; x) {
        return 0;
        if (d) {
            goto inside;
        }
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_var("r18c73-goto-inner-body", src, "x");
}

#[test]
fn pos_goto_into_body_dead_post_assign_sound_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        goto inside;
    for (; c; c = 0, x = 1) {
        return 0;
    inside:
        ;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-goto-body-assign", src);
}

#[test]
fn pos_goto_after_loop_dead_post_assign_sound() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    for (; c; c = 0, x = 1) {
        return 0;
    inside:
        ;
    }
    if (d)
        goto inside;
    return x;
}
"#;
    check_clean("r18c73-pos-goto-after-assign", src);
}

#[test]
fn pos_goto_before_loop_simple_assign_sound() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        goto inside;
    for (; c; x = 1, c = 0) {
        return 0;
    inside:
        ;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-goto-before-assign", src);
}

#[test]
fn pos_goto_into_body_post_compound_init_sound() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        goto inside;
    for (; c; x = 0, x += 1, c = 0) {
        return 0;
    inside:
        ;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-goto-post-compound", src);
}

#[test]
fn pos_goto_into_body_post_inc_init_sound() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        goto inside;
    for (; c; x = 0, x++, c = 0) {
        return 0;
    inside:
        ;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-goto-post-inc", src);
}

#[test]
fn pos_goto_nested_block_label_assign_sound() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        goto inside;
    for (; c; c = 0, x = 1) {
        return 0;
        {
        inside:
            ;
        }
    }
    return x;
}
"#;
    check_clean("r18c73-pos-goto-nested-assign", src);
}

#[test]
fn pos_dead_post_for_ever_x_still_suppressed() {
    let src = r#"int f(void)
{
    int x;
    for (;; x) {
        return 0;
    }
}
"#;
    check_clean("r18c73-pos-dead-post-forever", src);
}

#[test]
fn pos_dead_post_label_self_goto_still_suppressed() {
    let src = r#"int f(int c)
{
    int x = 0;
    for (; c; ({ goto L; L: 0; })) {
        return 0;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-dead-post-self-goto", src);
}

#[test]
fn pos_goto_other_label_keeps_dead_post_suppression() {
    let src = r#"int f(int c, int d)
{
    int x;
    for (; c; x) {
        return 0;
    other:
        return 0;
    }
    if (d)
        goto out;
    return 0;
out:
    return 0;
}
"#;
    check_clean("r18c73-pos-other-label", src);
}

#[test]
fn pos_live_for_post_init_clean() {
    let src = r#"int side(int *p);
int f(int c)
{
    int x = 0;
    for (; c; x = side(&x)) {
        if (c > 1)
            break;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-live-post", src);
}

#[test]
fn pos_while_label_restore_safe() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    while (c) {
    inside:
        x = 1;
        if (d)
            x = 2;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-while-label", src);
}

#[test]
fn pos_for_label_restore_safe() {
    let src = r#"int f(int c, int d)
{
    int x;
    goto inside;
    for (; c; ) {
    inside:
        x = 1;
        if (d)
            x = 2;
    }
    return x;
}
"#;
    check_clean("r18c73-pos-for-label", src);
}
