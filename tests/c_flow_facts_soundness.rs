//! r18-c67: soundness regressions for persisted early-exit flow facts.
//!
//! Covers branch writes/escapes of condition variables, unreachable switch
//! tails that re-added facts, and same-named shadow declarations polluting
//! name-indexed guard/flag state. Every C source is checked with
//! `clang -fsyntax-only -std=gnu11` before being wired into a test.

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

fn check_uninit(tag: &str, src: &str) {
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
fn if_else_write_cond_fact_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (!p)
        panic("p");
    else
        p = 0;
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-if-else-write-cond", src);
}

#[test]
fn if_else_write_cond_fact_block_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p, int d)
{
    int huge;
    if (!p) {
        panic("p");
    } else {
        if (d)
            p = 1;
        p = 0;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-if-else-write-cond-block", src);
}

#[test]
fn if_else_write_cond_fact_compound_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (!p)
        panic("p");
    else
        p &= 0;
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-if-else-write-cond-compound", src);
}

#[test]
fn if_else_write_cond_fact_false_polarity_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (p)
        panic("p");
    else
        p = 1;
    if (!p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-if-else-write-cond-false-polarity", src);
}

#[test]
fn if_then_write_cond_fact_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (p) {
        p = 0;
    } else {
        panic("p");
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-if-then-write-cond", src);
}

#[test]
fn const_cond_live_arm_write_cond_fact_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (1) {
        p = 0;
    } else {
        panic("p");
    }
    if (p)
        huge = 1;
    return huge;
}
int g(int p)
{
    int huge;
    if (0) {
        panic("p");
    } else {
        p = 1;
    }
    if (!p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-const-cond-live-write", src);
}

#[test]
fn live_branch_nested_block_write_cond_fact_reports_uninit() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p, int d)
{
    int huge;
    if (!p)
        panic("p");
    else {
        if (d) {
            {
                p = 0;
            }
        }
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-live-nested-write-cond", src);
}

#[test]
fn live_branch_address_taken_cond_fact_reports_uninit() {
    let src = r#"void clobber(int *q);
void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p)
{
    int huge;
    if (!p)
        panic("p");
    else
        clobber(&p);
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-live-address-taken-cond", src);
}

#[test]
fn live_branch_member_root_write_reports_uninit() {
    let src = r#"struct S { int p; };
int f(int d)
{
    struct S s;
    int huge;
    s.p = 1;
    if (!s.p)
        return 0;
    if (d) {
        s.p = 0;
    }
    if (s.p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-live-member-root-write", src);
}

#[test]
fn live_branch_index_root_write_reports_uninit() {
    let src = r#"int f(int d)
{
    int a[2];
    int huge;
    a[0] = 1;
    if (!a[0])
        return 0;
    if (d) {
        a[0] = 0;
    }
    if (a[0])
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-live-index-root-write", src);
}

#[test]
fn switch_unreachable_readd_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        if (!p)
            return 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-switch-unreachable-readd", src);
}

#[test]
fn switch_brace_unreachable_readd_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0: {
        p = 0;
        break;
        if (!p)
            return 1;
    }
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-switch-brace-unreachable-readd", src);
}

#[test]
fn switch_dead_return_if_readd_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        return 1;
        if (!p)
            return 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-switch-dead-return-readd", src);
}

#[test]
fn switch_dead_goto_if_readd_reports_uninit() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        break;
        goto done;
        if (!p)
            return 1;
    default:
        break;
    }
done:
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_uninit("r18c67-switch-dead-goto-readd", src);
}

#[test]
fn switch_dead_after_return_stays_safe_checks_clean() {
    let src = r#"int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        p = 0;
        return 1;
        if (!p)
            return 2;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c67-switch-dead-after-return-safe", src);
}

#[test]
fn shadow_flag_guard_activation_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        {
            int flag = 1;
        }
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-flag-activation", src);
}

#[test]
fn shadow_flag_guard_activation2_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        int flag = 1;
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-flag-activation2", src);
}

#[test]
fn shadow_param_flag_pollutes_guard_reports_uninit() {
    let src = r#"int f(int c, int p, int flag)
{
    int x;
    flag = 0;
    if (c) {
        {
            int flag = 1;
        }
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-param-flag", src);
}

#[test]
fn shadow_for_init_flag_pollutes_guard_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        for (int flag = 1; flag; ) {
            break;
        }
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-for-init-flag", src);
}

#[test]
fn shadow_switch_scope_flag_pollutes_guard_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        switch (p) {
            int flag = 1;
        case 0:
            break;
        default:
            break;
        }
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-switch-scope-flag", src);
}

#[test]
fn shadow_nested_block_flag_pollutes_guard_reports_uninit() {
    let src = r#"int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        {
            {
                int flag = 1;
            }
        }
        if (p)
            x = 1;
    }
    {
        int flag = 1;
        if (flag) {
            if (p)
                return x;
        }
    }
    return 0;
}
"#;
    check_uninit("r18c67-shadow-nested-block-flag", src);
}

#[test]
fn noreturn_early_exit_root_still_checks_clean() {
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
    check_clean("r18c67-pos-root", src);
}

#[test]
fn mm_init_shape_still_checks_clean() {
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
    check_clean("r18c67-pos-mm-init", src);
}

#[test]
fn terminating_else_and_ordinary_early_return_still_check_clean() {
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
int g(int p)
{
    int huge;
    if (p)
        huge = 1;
    if (!p)
        return 0;
    return huge;
}
"#;
    check_clean("r18c67-pos-early-exits", src);
}

#[test]
fn nested_consecutive_early_exits_still_check_clean() {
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
"#;
    check_clean("r18c67-pos-nested-consecutive", src);
}

#[test]
fn early_exit_null_pointer_fact_still_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int *p)
{
    p = 0;
    if (!p)
        panic("null");
    return *p;
}
"#;
    check_clean("r18c67-pos-null-pointer", src);
}

#[test]
fn else_live_branch_without_cond_write_keeps_fact() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int p, int d)
{
    int huge;
    if (!p)
        panic("p");
    else {
        if (d) {
        }
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c67-pos-else-live-no-cond-write", src);
}

#[test]
fn switch_normal_case_fact_use_and_clean_exit_check_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int k, int p)
{
    int huge;
    if (!p)
        return 0;
    switch (k) {
    case 0:
        if (p)
            huge = 1;
        return huge;
    default:
        return 0;
    }
}
int g(int k, int p)
{
    int huge = 0;
    switch (k) {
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
    check_clean("r18c67-pos-switch-normal", src);
}

#[test]
fn flag_truthy_without_shadow_still_checks_clean() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
int g(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    if (flag) {
        if (p)
            return x;
    }
    return 0;
}
"#;
    check_clean("r18c67-pos-flag-truthy", src);
}
