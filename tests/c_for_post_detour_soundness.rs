//! r18-c74: soundness of dead `for` post expressions when a function-level
//! `goto`/`asm goto` can enter a real label defined inside the loop body.
//!
//! Body labels come from the parser's recorded label definitions, so ternary
//! `? x :`, bitfield `x :` and `case x:` tokens never count as labels, and an
//! `asm goto` only detours when its label table names a body label. Every
//! embedded C source is validated with `clang -fsyntax-only -std=gnu11`.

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

/// Asserts the TU is rejected with `E-CHECK-UNINIT-READ` on a read of `x`.
fn check_uninit_x(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok,
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {diags:?}"
    );
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains("`x`"))
        .unwrap_or_else(|| panic!("{tag}: missing E-CHECK-UNINIT-READ for `x`, got {diags:?}"));
    let primary = diag
        .primary
        .as_ref()
        .expect("E-CHECK-UNINIT-READ must carry a primary span");
    assert_eq!(
        &src[primary.start..primary.end],
        "x",
        "{tag}: uninit diagnostic span must cover `x`, got {diags:?}"
    );
}

#[test]
fn neg_fake_ternary_label_dead_post_pollute_verbatim() {
    let src = r#"int f(int c, int d, int foo)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        if (c ? 1 + foo : 2)
            return 1;
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-ternary", src);
}

#[test]
fn neg_fake_bitfield_label_dead_post_pollute_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        struct { int foo : 1; } s;
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-bitfield", src);
}

#[test]
fn neg_fake_case_label_dead_post_pollute_verbatim() {
    let src = r#"enum { foo = 2 };
int f(int c, int d)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        switch (c) {
        case 1 + foo:
            return 1;
        }
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-case", src);
}

#[test]
fn neg_fake_ternary_nested_expr_dead_post() {
    let src = r#"int f(int c, int d, int foo, int e)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        {
            if (c ? (e ? 1 + foo : 2) : 3)
                return 1;
        }
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-ternary-nested", src);
}

#[test]
fn neg_fake_bitfield_multi_declarator_dead_post() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        struct { unsigned foo : 1, bar : 3; } s;
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-bitfield-multi", src);
}

#[test]
fn neg_fake_case_nested_switch_dead_post() {
    let src = r#"enum { foo = 2 };
int f(int c, int d, int e)
{
    int x;
    if (d)
        goto foo;
    for (; c; x = 1) {
        return 0;
        switch (e) {
        case 1 + foo:
            return 1;
        default:
            break;
        }
    }
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-case-nested", src);
}

#[test]
fn neg_fake_ternary_goto_after_loop_dead_post() {
    let src = r#"int f(int c, int d, int foo)
{
    int x;
    for (; c; x = 1) {
        return 0;
        if (c ? 1 + foo : 2)
            return 1;
    }
    if (d)
        goto foo;
    return x;
foo:
    return 0;
}
"#;
    check_uninit_x("r18c74-neg-fake-ternary-goto-after", src);
}

#[test]
fn neg_real_goto_into_body_label_post_read_uninit() {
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
    check_uninit_x("r18c74-neg-real-goto-body", src);
}

#[test]
fn neg_real_asm_goto_into_body_label_post_read_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto("" :::: inside);
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_x("r18c74-neg-real-asm-goto-body", src);
}

#[test]
fn neg_real_asm_goto_with_sections_into_body_label_uninit() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto("nop" : : "r"(c) : "cc" : inside);
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
}
"#;
    check_uninit_x("r18c74-neg-real-asm-goto-sections", src);
}

#[test]
fn pos_fake_ternary_label_dead_read_verbatim() {
    let src = r#"int f(int c, int d, int foo)
{
    int x;
    int y = 0;
    if (d)
        goto foo;
    for (; c; x) {
        return 0;
        if (c ? 1 + foo : 2)
            return 1;
    }
foo:
    return y;
}
"#;
    check_clean("r18c74-pos-fake-ternary", src);
}

#[test]
fn pos_asm_goto_other_label_dead_read_verbatim() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto("" :::: outside);
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
outside:
    return 0;
}
"#;
    check_clean("r18c74-pos-asm-goto-other-label", src);
}

#[test]
fn pos_fake_bitfield_label_dead_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto foo;
    for (; c; x) {
        return 0;
        struct { int foo : 1; } s;
    }
    return y;
foo:
    return 0;
}
"#;
    check_clean("r18c74-pos-fake-bitfield", src);
}

#[test]
fn pos_fake_case_label_dead_read() {
    let src = r#"enum { foo = 2 };
int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        goto foo;
    for (; c; x) {
        return 0;
        switch (c) {
        case 1 + foo:
            return 1;
        }
    }
    return y;
foo:
    return 0;
}
"#;
    check_clean("r18c74-pos-fake-case", src);
}

#[test]
fn pos_asm_goto_other_label_with_sections_dead_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto("nop" : : "r"(c) : "cc" : outside);
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
outside:
    return 0;
}
"#;
    check_clean("r18c74-pos-asm-goto-sections", src);
}

#[test]
fn pos_asm_goto_other_label_qualifier_order_dead_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto volatile("" :::: outside);
    for (; c; x) {
        return 0;
    inside:
        ;
    }
    return y;
outside:
    return 0;
}
"#;
    check_clean("r18c74-pos-asm-goto-qualifier-order", src);
}

#[test]
fn pos_body_no_label_asm_goto_other_label_dead_read() {
    let src = r#"int f(int c, int d)
{
    int x;
    int y = 0;
    if (d)
        asm goto("" :::: outside);
    for (; c; x) {
        return 0;
    }
    return y;
outside:
    return 0;
}
"#;
    check_clean("r18c74-pos-body-no-label-asm-goto", src);
}

#[test]
fn pos_real_goto_body_label_post_init_safe() {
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
    check_clean("r18c74-pos-real-goto-init", src);
}

#[test]
fn pos_real_asm_goto_body_label_post_init_safe() {
    let src = r#"int f(int c, int d)
{
    int x;
    if (!c)
        return 0;
    if (d)
        asm goto("" :::: inside);
    for (; c; c = 0, x = 1) {
        return 0;
    inside:
        ;
    }
    return x;
}
"#;
    check_clean("r18c74-pos-real-asm-goto-init", src);
}
