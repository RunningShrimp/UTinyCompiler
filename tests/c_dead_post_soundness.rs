//! r18-c72: soundness of dead `for` post expressions and adjacent
//! type-check-only paths.
//!
//! A `for` post expression that is unreachable from the loop head
//! (`post_reachable == false`) is lowered for type checking only: it must
//! neither commit initialization state into the enclosing scope nor report
//! runtime uninitialized reads. Every embedded C source is validated with
//! `clang -fsyntax-only -std=gnu11` (negatives also inspected with
//! `-Wall -Wextra`).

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

/// Asserts the TU is rejected with `E-CHECK-UNINIT-READ` whose primary span is
/// the final `return x` read, not a read inside the dead post expression.
fn check_uninit_return_x(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok,
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
    let expected = src
        .rfind("return x")
        .and_then(|at| at.checked_add("return ".len()))
        .expect("source must contain a final `return x`");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-CHECK-UNINIT-READ")
        .unwrap_or_else(|| panic!("{tag}: missing E-CHECK-UNINIT-READ, got {diags:?}"));
    let primary = diag
        .primary
        .as_ref()
        .expect("E-CHECK-UNINIT-READ must carry a primary span");
    assert_eq!(
        (primary.start, primary.end),
        (expected, expected + 1),
        "{tag}: uninit diagnostic must point at the live `return x` read, got {diags:?}"
    );
    assert_eq!(&src[primary.start..primary.end], "x", "{tag}: span text");
}

#[test]
fn neg_dead_for_post_assign_verbatim() {
    let src = r#"int f(int c)
{
    int x;
    for (; c; x = 1) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-assign", src);
}

#[test]
fn neg_dead_for_post_addr_verbatim() {
    let src = r#"int f(int c)
{
    int x;
    for (; c; (void)&x) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-addr", src);
}

#[test]
fn neg_dead_for_post_stmtexpr_verbatim() {
    let src = r#"int f(int c)
{
    int x;
    for (; c; ({ int local = 1; x = local; })) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-stmtexpr", src);
}

#[test]
fn neg_dead_for_post_macro_assign_verbatim() {
    let src = r#"#define SET_X() ({ int local = 1; x = local; })
int f(int c)
{
    int x;
    for (; c; SET_X()) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-macro-assign", src);
}

#[test]
fn neg_dead_for_post_compound() {
    let src = r#"int f(int c)
{
    int x;
    for (; c; x += 1) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-compound", src);
}

#[test]
fn neg_dead_for_post_inc() {
    let src = r#"int f(int c)
{
    int x;
    for (; c; x++) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-inc", src);
}

#[test]
fn neg_dead_for_post_member_assign() {
    let src = r#"struct Box { int value; };
int f(int c, struct Box *b)
{
    int x;
    for (; c; x = b->value) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-member-assign", src);
}

#[test]
fn neg_dead_for_post_index_assign() {
    let src = r#"int f(int c, int *p)
{
    int x;
    for (; c; x = p[0]) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-index-assign", src);
}

#[test]
fn neg_dead_for_post_index_read() {
    let src = r#"int f(int c, int *p)
{
    int x;
    for (; c; p[x] = 1) {
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-index-read", src);
}

#[test]
fn neg_dead_for_post_const_true_break() {
    let src = r#"int f(int c)
{
    int x;
    for (;; x = 1) {
        if (c)
            break;
        return 0;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-const-true-break", src);
}

#[test]
fn neg_dead_for_post_nested_break() {
    let src = r#"int f(int c, int d)
{
    int x;
    for (; c; x = 1) {
        while (d) {
            if (d > 1)
                break;
            return 0;
        }
        break;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-nested-break", src);
}

#[test]
fn neg_dead_for_post_nested_continue() {
    let src = r#"int f(int c, int d)
{
    int x;
    for (; c; ) {
        for (; d; x = 1) {
            return 0;
        }
        if (d)
            continue;
        break;
    }
    return x;
}
"#;
    check_uninit_return_x("r18c72-dead-post-nested-continue", src);
}

#[test]
fn neg_dead_for_post_recovery() {
    let src = r#"int f(int c)
{
    int x;
    int y = 1 / 0;
    for (; c; x = 1) {
        return 0;
    }
    return x + y;
}
"#;
    check_uninit_return_x("r18c72-dead-post-recovery", src);
}

#[test]
fn pos_dead_for_post_uninit_read() {
    let src = r#"int f(void)
{
    int x;
    for (;; x) {
        return 0;
    }
}
"#;
    check_clean("r18c72-pos-dead-post-uninit-read", src);
}

#[test]
fn pos_dead_for_post_stmt_expr_uninit_read() {
    let src = r#"int f(void)
{
    int x;
    for (;; ({ x; })) {
        return 0;
    }
}
"#;
    check_clean("r18c72-pos-dead-post-stmt-expr-uninit-read", src);
}

#[test]
fn pos_dead_for_post_stmt_expr_local() {
    let src = r#"int f(void)
{
    for (;; ({ int t = 1; t; })) {
        return 0;
    }
}
"#;
    check_clean("r18c72-pos-dead-post-stmt-expr-local", src);
}

#[test]
fn pos_dead_for_post_macro_local() {
    let src = r#"#define READ_LOCAL() ({ int local = 0; local; })
int f(void)
{
    for (;; READ_LOCAL()) {
        return 0;
    }
}
"#;
    check_clean("r18c72-pos-dead-post-macro-local", src);
}

#[test]
fn pos_live_for_post_expr_init() {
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
    check_clean("r18c72-pos-live-for-post-expr-init", src);
}

#[test]
fn pos_live_for_post_stmt_expr() {
    let src = r#"int f(int c)
{
    int x = 0;
    for (int i = 0; i < c; ({ int t = 1; x = t; i++; })) {
    }
    return x;
}
"#;
    check_clean("r18c72-pos-live-for-post-stmt-expr", src);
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
    check_clean("r18c72-pos-while-label-restore-safe", src);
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
    check_clean("r18c72-pos-for-label-restore-safe", src);
}

#[test]
fn pos_live_do_while() {
    let src = r#"int f(int c)
{
    int x = 0;
    do {
        x++;
    } while (--c > 0);
    return x;
}
"#;
    check_clean("r18c72-pos-live-do-while", src);
}

#[test]
fn pos_live_stmt_expr_assign() {
    let src = r#"int f(int c)
{
    int x;
    x = ({ int t = 1; t + c; });
    return x;
}
"#;
    check_clean("r18c72-pos-live-stmt-expr-assign", src);
}

#[test]
fn neg_volatile_loop_guard_retained() {
    let src = r#"int f(int c)
{
    int x;
    volatile int flag = 0;
    if (flag)
        x = 1;
    while (c) {
        if (c)
            break;
    }
    if (flag)
        return x;
    return 0;
}
"#;
    check_uninit_return_x("r18c72-neg-volatile-loop-guard", src);
}
