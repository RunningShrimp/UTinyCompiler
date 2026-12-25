//! r18-c66: persistent truthiness facts across early-exit branches.
//!
//! A terminating early-exit branch (`return`, `goto`, or a `noreturn` call)
//! leaves a continuation path that satisfies the opposite condition polarity.
//! Those facts must survive branch merge for guarded reads but must not leak
//! across writes, scopes, loops, switches, labels, or address-escaped locals.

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

#[test]
fn noreturn_early_exit_root_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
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
    check_clean("r18c66-root-shape", src);
}

#[test]
fn mm_init_do_while_early_exit_shape_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int get_table(int c);
int f(int c, int log2qty)
{
    int virt;
    int huge;
    int table;
    do {
        virt = 0;
        table = get_table(c);
        if (c) {
            table = get_table(c + 1);
            virt = 1;
            if (table)
                huge = 1;
        }
    } while (!table && log2qty-- > 0);
    if (!table)
        panic("Failed to allocate hash table");
    return virt ? (huge ? 1 : 2) : 3;
}
"#;
    check_clean("r18c66-mm-init-shape", src);
}

#[test]
fn terminating_else_branch_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (p)
        huge = 1;
    else
        panic("no p");
    return huge;
}
"#;
    check_clean("r18c66-term-else", src);
}

#[test]
fn ordinary_early_return_checks_clean() {
    let src = r#"int f(int p)
{
    int huge;
    if (p)
        huge = 1;
    if (!p)
        return 0;
    return huge;
}
"#;
    check_clean("r18c66-ordinary-return", src);
}

#[test]
fn nested_and_consecutive_early_exits_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int nested(int p, int q)
{
    int huge;
    if (p)
        huge = 1;
    if (!p) {
        if (q)
            panic("q");
        panic("p");
    }
    if (!p)
        panic("p2");
    return huge;
}
int reassigned_other(int p, int q)
{
    int huge;
    if (!p)
        return 0;
    p = 1;
    if (q)
        huge = 2;
    if (!q)
        panic("q");
    return huge;
}
"#;
    check_clean("r18c66-nested-consecutive", src);
}

#[test]
fn early_exit_fact_used_for_null_pointer_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int *p)
{
    p = 0;
    if (!p)
        panic("null");
    return *p;
}
"#;
    check_clean("r18c66-null-pointer-fact", src);
}

#[test]
fn unprotected_conditional_init_reports_uninit() {
    let src = r#"int f(int p, int q)
{
    int huge;
    if (p)
        huge = 1;
    if (q)
        return 0;
    return huge;
}
"#;
    check_has_uninit("r18c66-unprotected", src);
}

#[test]
fn assignment_invalidation_reports_uninit() {
    let src = r#"int f(int p)
{
    int huge;
    if (!p)
        return 0;
    p = 0;
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_has_uninit("r18c66-assignment-invalidation", src);
}

#[test]
fn addressed_alias_fact_not_persisted_reports_uninit() {
    let src = r#"int f(int p)
{
    int huge;
    if (!p)
        return 0;
    int **pp = &p;
    *pp = 0;
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_has_uninit("r18c66-addressed-alias", src);
}

#[test]
fn block_local_fact_does_not_leak() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    {
        if (!p)
            panic("p");
        if (p)
            huge = 1;
    }
    return huge;
}
"#;
    check_has_uninit("r18c66-block-leak", src);
}

#[test]
fn loop_body_fact_does_not_leak() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p, int c)
{
    int huge;
    while (c) {
        if (!p)
            panic("p");
        if (p)
            huge = 1;
    }
    return huge;
}
"#;
    check_has_uninit("r18c66-loop-leak", src);
}

#[test]
fn label_goto_skipping_fact_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p, int d)
{
    int huge;
    if (d)
        goto L;
    if (p)
        huge = 1;
    if (!p)
        panic("p");
L:
    return huge;
}
"#;
    check_has_uninit("r18c66-label-goto", src);
}

#[test]
fn switch_case_fact_does_not_leak() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int x, int p)
{
    int huge;
    switch (x) {
    case 0:
        if (!p)
            panic("p");
        if (p)
            huge = 1;
        break;
    default:
        break;
    }
    return huge;
}
"#;
    check_has_uninit("r18c66-switch-leak", src);
}

#[test]
fn nested_uninit_branch_guard_not_marked_initialized() {
    let src = r#"int f(int c, int table)
{
    int huge;
    if (c) {
        if (table)
            huge = 1;
    }
    if (table)
        return huge;
    return 0;
}
"#;
    check_has_uninit("r18c66-nested-guard-soundness", src);
}
