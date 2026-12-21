//! r18 card 26: a const-qualified pointer tail argument must keep its
//! qualifiers (mm/debug.c:115 `pr_warn("%sflags: %pGp%s\n", type,
//! &folio->flags, ...)`). `expr_static_ty` does not model lvalue qualifiers
//! (`&folio->flags` through `const struct folio *`, `&x` for a const local),
//! so `lower_tail_arg` used a non-const expected type and raised a false
//! E-TYPE-QUALIFIER-DISCARD. The const-discard check itself must stay.

mod common;

use common::lir_testkit::TempProject;
use utiny_compiler::{ProjectInput, Session};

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

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

fn check_rejects(tag: &str, src: &str, code: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(!out.ok, "{tag}: check must reject the TU (got {codes:?})");
    assert!(
        codes.contains(&code),
        "{tag}: expected {code}, got {codes:?}"
    );
}

/// mm/debug.c:115: `&folio->flags` on `const struct folio *` is
/// `const unsigned long *`; passing it as a variadic tail must check.
#[test]
fn const_struct_member_address_as_variadic_tail() {
    let src = r#"struct folio { unsigned long flags; };
static void pr(const char *fmt, ...) { (void)fmt; }
static void f(const struct folio *folio) { pr("%p", &folio->flags); }
int main(void) { return 0; }
"#;
    check_clean("varargs-const-field-addr", src);
}

/// A const struct member array still decays to a qualified element pointer
/// in a variadic tail.
#[test]
fn const_struct_array_member_decays_in_variadic_tail() {
    let src = r#"struct dev { char name[16]; };
static void pr(const char *fmt, ...) { (void)fmt; }
static void f(const struct dev *d) { pr("%s", d->name); }
int main(void) { return 0; }
"#;
    check_clean("varargs-const-member-array", src);
}

/// Const pointer variables, pointer arithmetic, casts and the address of a
/// const local keep their qualifiers in a variadic tail.
#[test]
fn const_pointer_expressions_as_variadic_tail() {
    let src = r#"static void pr(const char *fmt, ...) { (void)fmt; }
static void g(const unsigned long *p, const int *q) {
    pr("%p", p);
    pr("%p", q + 1);
    pr("%p", (const void *)p);
}
static void f(void) {
    const int x = 0;
    pr("%p", &x);
}
int main(void) { return 0; }
"#;
    check_clean("varargs-const-pointer-expr", src);
}

/// Negative: passing `&folio->flags` to a fixed non-const parameter must
/// still report the const discard (the check was not relaxed).
#[test]
fn const_pointer_to_nonconst_fixed_parameter_is_still_rejected() {
    let src = r#"struct folio { unsigned long flags; };
static void take(unsigned long *p) { (void)p; }
static void f(const struct folio *folio) { take(&folio->flags); }
int main(void) { return 0; }
"#;
    check_rejects("varargs-const-fixed-param", src, "E-TYPE-QUALIFIER-DISCARD");
}

/// Negative: initializing a non-const pointer from `&folio->flags` still
/// reports the const discard.
#[test]
fn const_pointer_to_nonconst_local_is_still_rejected() {
    let src = r#"struct folio { unsigned long flags; };
static void f(const struct folio *folio) {
    unsigned long *p = &folio->flags;
    (void)p;
}
int main(void) { return 0; }
"#;
    check_rejects("varargs-const-local-init", src, "E-TYPE-QUALIFIER-DISCARD");
}
