//! r18-c69: soundness regressions for shadow-scope state restoration.
//!
//! Restoring outer guards/facts after a shadowing scope ends must not
//! resurrect guards whose condition field, alias target, or condition local
//! was written, addressed, or escaped inside the scope. Every C source below
//! was checked with `clang -fsyntax-only -std=gnu11` before wiring it in.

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
fn shadow_alias_field_guard_modified_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-alias-field-guard-modified", src);
}

#[test]
fn shadow_alias_field_compare_guard_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x == 1)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (flag && q->x == 1)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-alias-field-compare-guard", src);
}

#[test]
fn shadow_alias_field_bitmask_guard_reports_uninit() {
    let src = r#"struct S { unsigned int flags; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->flags & 4)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.flags = 4;
    }
    if (flag && (q->flags & 4))
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-alias-field-bitmask-guard", src);
}

#[test]
fn shadow_alias_pointer_copy_modified_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c, struct S *p)
{
    struct S *q = p;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        p->x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-alias-pointer-copy-modified", src);
}

#[test]
fn shadow_exp_deref_alias_guard_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-exp-deref-alias-guard", src);
}

#[test]
fn shadow_exp_alias_q_shadow_modify_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-exp-alias-q-shadow-modify", src);
}

#[test]
fn shadow_function_pointer_field_guard_modified_reports_uninit() {
    let src = r#"struct S { int (*fn)(void); };
int f(int c)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (s.fn)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.fn = 0;
    }
    if (flag && s.fn)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-function-pointer-field-guard", src);
}

#[test]
fn shadow_deref_alias_field_write_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        (*q).x = 1;
    }
    if (flag && q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-deref-alias-field-write", src);
}

#[test]
fn shadow_q_flags_write_reports_uninit() {
    let src = r#"struct S { unsigned int flags; };
int f(int c, struct S *p)
{
    struct S *q = p;
    int x;
    int flag = 0;
    if (c) {
        if (q->flags & 4)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        q->flags = 4;
    }
    if (flag && (q->flags & 4))
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-q-flags-write", src);
}

#[test]
fn shadow_field_address_escape_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (s.x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        int *px = &s.x;
        *px = 1;
    }
    if (flag && s.x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-field-address-escape", src);
}

#[test]
fn shadow_field_address_only_blocks_restore_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (s.x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        int *px = &s.x;
        (void)px;
    }
    if (flag && s.x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-field-address-only", src);
}

#[test]
fn shadow_second_condition_field_toggle_reports_uninit() {
    let src = r#"struct S { int x; int armed; };
int f(int c)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (s.armed)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.armed = 0;
        s.armed = 1;
    }
    if (flag && s.armed)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-second-condition-field-toggle", src);
}

#[test]
fn shadow_second_condition_field_escape_reports_uninit() {
    let src = r#"struct S { int armed; };
int f(int c, struct S *p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p->armed)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        int *pa = &p->armed;
        *pa = 1;
    }
    if (flag && p->armed)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-second-condition-field-escape", src);
}

#[test]
fn shadow_second_condition_local_rewrite_reports_uninit() {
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
    {
        int flag = 2;
        p = 0;
        p = 1;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-second-condition-local-rewrite", src);
}

#[test]
fn shadow_restored_flow_fact_still_blocks_field_guard() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    struct S *q = &s;
    int x;
    int flag = 0;
    if (c) {
        if (q->x)
            x = 1;
        flag = 1;
    }
    if (!flag)
        return 0;
    {
        int flag = 2;
        int *px = &s.x;
        *px = 1;
    }
    if (q->x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-restored-flow-field-guard", src);
}

#[test]
fn shadow_goto_block_modified_field_guard_reports_uninit() {
    let src = r#"struct S { int x; };
int f(int c)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (s.x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
        goto out;
    }
out:
    if (flag && s.x)
        return x;
    return 0;
}
"#;
    check_uninit("r18c69-goto-block-modified-field", src);
}

#[test]
fn pos_shadow_inner_preserves_outer_guard() {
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
    {
        int flag = 2;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-inner-preserves-guard", src);
}

#[test]
fn pos_shadow_block_for_inside() {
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
    {
        int flag = 2;
        for (int i = 0; i < 1; i++) {
            flag++;
        }
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-block-for-inside", src);
}

#[test]
fn pos_shadow_block_switch_inside() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p, int k)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        switch (k) {
        case 0:
            flag = 3;
            break;
        default:
            break;
        }
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-block-switch-inside", src);
}

#[test]
fn pos_shadow_block_goto_independent() {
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
    {
        int flag = 2;
        if (flag)
            goto out;
        flag = 3;
    }
out:
    if (flag) {
        if (p)
            return x;
    }
    return 0;
}
"#;
    check_clean("r18c69-pos-block-goto", src);
}

#[test]
fn pos_shadow_nested_multi_level() {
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
    {
        int flag = 2;
        {
            int flag = 3;
            flag++;
        }
        flag = 4;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-nested-multi-level", src);
}

#[test]
fn pos_shadow_block_inner_flag_only() {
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
    {
        int flag = 2;
        flag = 3;
        flag++;
        if (flag)
            flag = 4;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-block-inner-flag-only", src);
}

#[test]
fn pos_shadow_outer_field_guard_no_field_write() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
struct S { int x; };
int f(int c, struct S *p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        int y = p->x;
        (void)y;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p->x)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-outer-field-guard-no-write", src);
}

#[test]
fn pos_shadow_unrelated_field_write_keeps_guard() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
struct S { int x; int other; };
int f(int c, struct S *p)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (p->x)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.other = 1;
        flag++;
    }
    if (!flag)
        panic("flag");
    if (p->x)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-unrelated-field-write", src);
}

#[test]
fn pos_shadow_plain_guard_with_field_write() {
    let src = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
struct S { int x; };
int f(int c, int p)
{
    struct S s = {0};
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        int flag = 2;
        s.x = 1;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-plain-guard-field-write", src);
}

#[test]
fn pos_shadow_ab_regression_shapes_clean() {
    let switch_dead = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
struct S { int x; };
int f(int k, struct S *p)
{
    int huge;
    if (!p)
        panic("null");
    switch (k) {
    case 0:
        break;
        p->x = 1;
    default:
        break;
    }
    if (p)
        huge = 1;
    return huge;
}
"#;
    check_clean("r18c69-pos-ab-switch-dead", switch_dead);
    let enum_shadow = r#"void panic(const char *fmt, ...) __attribute__((noreturn));
int f(int c, int p)
{
    int x;
    int flag = 0;
    if (c) {
        if (p)
            x = 1;
        flag = 1;
    }
    {
        enum { flag = 0 };
        if (flag)
            return 0;
    }
    if (!flag)
        panic("flag");
    if (p)
        return x;
    return 0;
}
"#;
    check_clean("r18c69-pos-ab-enum-shadow", enum_shadow);
}
