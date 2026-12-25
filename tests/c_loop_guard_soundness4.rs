//! r18-c65: fourth round of loop-guard soundness regressions.
//!
//! Fixes the stale `for`-init scope leak that left a loop-local object in
//! `env.local_type_scopes` after the loop ended, making a visible typedef
//! look shadowed to the token scanner (missed target-shadow declarations) and
//! to the zero-constant cast proof (false positives on `(T)0`).  Also covers
//! paired `switch`-body scoping and zero casts of abstract function-pointer
//! types such as `(void (*)(void))0`.
//!
//! Every C11 source below was checked with
//! `clang -fsyntax-only -std=gnu11` on 2026-12-22.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject, profile: &str) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_clean(tag: &str, src: &str) {
    check_clean_profile(tag, NATIVE, src);
}

fn check_has_uninit_profile(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, profile));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got: {msgs:?}"
    );
}

fn check_has_uninit(tag: &str, src: &str) {
    check_has_uninit_profile(tag, NATIVE, src);
}

fn check_has_uninit_without_parse_or_type_error(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p, NATIVE));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got: {msgs:?}"
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E-C11-SYNTAX" || d.code == "E-C11-TYPE"),
        "{tag}: scope handling must not leave parse/type errors: {msgs:?}"
    );
}

const NEG_STALE_FOR_TYPEDEF_PAREN_DECL: &str = r#"extern int sink;
typedef int U;
void f(int c, int p)
{
    int g = 0;
    int x;
    for (int U = 0; U < 1; U = U + 1) { }
    while (c) {
        if (g) sink += x;
        U (x);
        g = p;
        x = 1;
    }
}
"#;

const NEG_STALE_FOR_LOCAL_TYPEDEF_PAREN_DECL: &str = r#"extern int sink;
void f(int c, int p)
{
    typedef int U;
    int g = 0;
    int x;
    for (int U = 0; U < 1; U = U + 1) { }
    while (c) {
        if (g) sink += x;
        U (x);
        g = p;
        x = 1;
    }
}
"#;

const NEG_STALE_FOR_SAME_TYPEDEF_PAREN_DECL: &str = r#"extern int sink;
typedef int T;
void f(int c, int p)
{
    int g = 0;
    int x;
    for (int T = 0; T < 1; T = T + 1) { }
    while (c) {
        if (g) sink += x;
        T (x);
        g = p;
        x = 1;
    }
}
"#;

const NEG_FOR_SHADOW_NESTED_BLOCK: &str = r#"extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    {
        typedef int U;
        for (int U = 0; U < 1; U = U + 1) { }
        while (c) {
            if (g) sink += x;
            U (x);
            g = p;
            x = 1;
        }
    }
}
"#;

const NEG_FOR_SHADOW_MULTI_DECL: &str = r#"typedef int U;
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    for (int U = 0, V = 1; U < V; U = U + 1) { }
    while (c) {
        if (g) sink += x;
        U (x);
        g = p;
        x = 1;
    }
}
"#;

const NEG_FOR_SHADOW_TARGET_PLAIN_DECL: &str = r#"typedef int T;
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    for (int T = 0; T < 1; T = T + 1) { }
    while (c) {
        if (g) sink += x;
        T x;
        g = p;
        x = 1;
    }
}
"#;

const NEG_SWITCH_VAR_SHADOW_TYPEDEF: &str = r#"typedef int T;
extern int sink;
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        switch (c) {
        case 0:
            sink += 1;
            int T = p;
            sink += T;
            break;
        default:
            break;
        }
        T (x);
        g = p;
        x = 1;
    }
}
"#;

const NEG_SWITCH_TYPEDEF_SHADOW_FUNCTION: &str = r#"extern int sink;
int U(int v) { return v; }
void f(int c, int p)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        switch (c) {
        case 0:
            sink += 1;
            typedef int U;
            U v = 0;
            sink += v;
            break;
        default:
            break;
        }
        U (x);
        g = p;
        x = 1;
    }
}
"#;

const POS_CAST_AFTER_FOR_TYPEDEF_SHADOW: &str = r#"typedef int T;
extern int sink;
typedef int U;
void f(int c)
{
    int g = 0;
    unsigned int x;
    for (int T = 0; T < 1; T = T + 1) { }
    while (c) {
        if (g) sink += (int)x;
        g = (T)0;
    }
}
"#;

const POS_FOR_BODY_LOCAL_TYPEDEF_SHADOW: &str = r#"typedef int T;
extern int sink;
void f(int c)
{
    int g = 0;
    unsigned int x;
    for (int T = 0; T < 2; T = T + 1) {
        sink += T;
    }
    while (c) {
        if (g) sink += (int)x;
        g = (T)0;
    }
}
"#;

const POS_TYPEDEF_DECL_AND_CAST_AFTER_FOR: &str = r#"typedef int T;
extern int sink;
void f(int c)
{
    int g = 0;
    unsigned int x;
    for (int T = 0; T < 1; T = T + 1) { }
    T y = 3;
    while (c) {
        if (g) sink += (int)x + y;
        g = (T)0;
    }
}
"#;

const POS_FNPTR_ABSTRACT_CAST: &str = r#"extern int sink;
void f(int c)
{
    void (*g)(void) = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (void (*)(void))0;
    }
}
"#;

const POS_FNPTR_PARAM_ABSTRACT_CAST: &str = r#"typedef int (*cb_t)(int, void *);
extern int sink;
void f(int c)
{
    cb_t g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (int (*)(int, void *))0;
    }
}
"#;

const POS_SWITCH_TYPEDEF_SCOPE_ENDS: &str = r#"extern int sink;
int U(void) { return 1; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        switch (c) {
        case 0:
            sink += 1;
            typedef int U;
            U v = 0;
            sink += v;
            break;
        default:
            break;
        }
        U ();
        g = 0;
        x = 1;
    }
}
"#;

const POS_VOID_PTR_CAST: &str = r#"extern int sink;
static void use2(void *p, unsigned int v) { sink += (p != 0) + (int)v; }
void f(int c)
{
    void *g = (void *)0;
    unsigned int x;
    while (c) {
        if (g) use2(g, x);
        g = (void *)0;
    }
}
"#;

const POS_TYPEDEF_CAST: &str = r#"typedef int T;
extern int sink;
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (T)0;
    }
}
"#;

const POS_INT_LITERAL: &str = r#"extern int sink;
void f(int c)
{
    int g = 0;
    int x;
    while (c) {
        if (g) sink += x;
        g = 0;
    }
}
"#;

const NEG_ZERO_FUNC_CALL_PAREN_INT: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    while (c) {
        if (g) sink += (int)x;
        g = (nonzero)(0);
    }
}
"#;

const NEG_ZERO_FP_VARIABLE_CALL: &str = r#"extern int sink;
int nonzero(int v) { return v + 5; }
void f(int c)
{
    int g = 0;
    unsigned int x;
    int (*fp)(int) = nonzero;
    while (c) {
        if (g) sink += (int)x;
        g = (fp)(0);
    }
}
"#;

#[test]
fn stale_for_typedef_paren_decl_reports_uninit() {
    check_has_uninit(
        "r18c65-for-typedef-paren-decl",
        NEG_STALE_FOR_TYPEDEF_PAREN_DECL,
    );
}

#[test]
fn stale_for_local_typedef_paren_decl_reports_uninit() {
    check_has_uninit(
        "r18c65-for-local-typedef-paren-decl",
        NEG_STALE_FOR_LOCAL_TYPEDEF_PAREN_DECL,
    );
}

#[test]
fn stale_for_same_typedef_paren_decl_reports_uninit() {
    check_has_uninit(
        "r18c65-for-same-typedef-paren-decl",
        NEG_STALE_FOR_SAME_TYPEDEF_PAREN_DECL,
    );
}

#[test]
fn for_shadow_typedef_inside_nested_block_does_not_leak() {
    check_has_uninit("r18c65-for-nested-block", NEG_FOR_SHADOW_NESTED_BLOCK);
}

#[test]
fn for_shadow_typedef_multi_declarator_does_not_leak() {
    check_has_uninit("r18c65-for-multi-decl", NEG_FOR_SHADOW_MULTI_DECL);
}

#[test]
fn for_shadow_typedef_plain_decl_shadows_target() {
    check_has_uninit("r18c65-for-plain-decl", NEG_FOR_SHADOW_TARGET_PLAIN_DECL);
}

#[test]
fn switch_var_shadow_typedef_scope_ends_after_switch() {
    check_has_uninit_without_parse_or_type_error(
        "r18c65-switch-var-scope",
        NEG_SWITCH_VAR_SHADOW_TYPEDEF,
    );
}

#[test]
fn switch_typedef_shadow_function_does_not_leak_after_switch() {
    check_has_uninit_without_parse_or_type_error(
        "r18c65-switch-typedef-scope",
        NEG_SWITCH_TYPEDEF_SHADOW_FUNCTION,
    );
}

#[test]
fn cast_after_for_typedef_shadow_checks_clean() {
    check_clean(
        "r18c65-pos-cast-after-for-shadow",
        POS_CAST_AFTER_FOR_TYPEDEF_SHADOW,
    );
}

#[test]
fn for_body_local_typedef_shadow_checks_clean() {
    check_clean(
        "r18c65-pos-body-local-shadow",
        POS_FOR_BODY_LOCAL_TYPEDEF_SHADOW,
    );
}

#[test]
fn typedef_decl_and_cast_after_for_check_clean() {
    check_clean(
        "r18c65-pos-typedef-decl-after-for",
        POS_TYPEDEF_DECL_AND_CAST_AFTER_FOR,
    );
}

#[test]
fn abstract_fnptr_zero_cast_checks_clean() {
    check_clean("r18c65-pos-fnptr-abstract", POS_FNPTR_ABSTRACT_CAST);
    check_clean(
        "r18c65-pos-fnptr-param-abstract",
        POS_FNPTR_PARAM_ABSTRACT_CAST,
    );
}

#[test]
fn switch_typedef_scope_ends_after_switch_checks_clean() {
    check_clean(
        "r18c65-pos-switch-typedef-scope",
        POS_SWITCH_TYPEDEF_SCOPE_ENDS,
    );
}

#[test]
fn baseline_zero_cast_positives_remain_clean() {
    check_clean("r18c65-pos-base-void-ptr", POS_VOID_PTR_CAST);
    check_clean("r18c65-pos-base-typedef", POS_TYPEDEF_CAST);
    check_clean("r18c65-pos-base-int-literal", POS_INT_LITERAL);
}

#[test]
fn baseline_zero_cast_negatives_remain_rejected() {
    check_has_uninit("r18c65-neg-base-nonzero-call", NEG_ZERO_FUNC_CALL_PAREN_INT);
    check_has_uninit(
        "r18c65-neg-base-fp-variable-call",
        NEG_ZERO_FP_VARIABLE_CALL,
    );
}
