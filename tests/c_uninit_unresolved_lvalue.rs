//! r18 card 40: unresolved assignment lvalues (typedef-pointer casts,
//! compound cast operands, conditional/comma lvalues), unresolved inc/dec
//! operands, and resolved address-of operands must conservatively invalidate
//! field guards instead of allowing an uninitialized read.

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

fn reject_field_write(tag: &str, body: &str) {
    let src = format!(
        "\
struct S {{ int flag; }};
typedef struct S *SP;
void set1(int *x) {{ *x = 1; }}
int bad(struct S *p)
{{
    int v;
    if (p->flag) v = 1;
    {body}
    if (p->flag) return v;
    return 0;
}}
int main(void) {{ struct S s = {{0}}; return bad(&s); }}
"
    );
    check_has_uninit(tag, &src);
}

fn reject_whole_write(tag: &str, body: &str) {
    let src = format!(
        "\
struct S {{ int flag; }};
typedef struct S *SP;
int bad(struct S *p, struct S *src)
{{
    int v;
    if (p->flag) v = 1;
    {body}
    if (p->flag) return v;
    return 0;
}}
int main(void) {{ struct S a = {{0}}; struct S b = {{1}}; return bad(&a, &b); }}
"
    );
    check_has_uninit(tag, &src);
}

#[test]
fn typedef_ptr_cast_lvalue_writes_invalidate_guard() {
    for (tag, body) in [
        ("c40-typedef-cast-field", "((SP)p)->flag = 1;"),
        ("c40-typedef-cast-paren-operand", "((SP)(p))->flag = 1;"),
        ("c40-typedef-cast-compound", "((SP)p)->flag += 1;"),
        ("c40-typedef-cast-nested-parens", "(((SP)p))->flag = 1;"),
        ("c40-typedef-cast-nested-operand", "((SP)((p)))->flag = 1;"),
    ] {
        reject_field_write(tag, body);
    }
    reject_whole_write("c40-typedef-cast-whole-struct", "*((SP)p) = *src;");
}

#[test]
fn complex_cast_operands_invalidate_guard() {
    for (tag, body) in [
        ("c40-cast-add0", "((struct S *)(p + 0))->flag = 1;"),
        ("c40-cast-sub0", "((struct S *)(p - 0))->flag = 1;"),
        (
            "c40-cast-nested-add0",
            "((struct S *)((p) + (0)))->flag = 1;",
        ),
        ("c40-cast-outer-add0", "((struct S *)p + 0)->flag = 1;"),
        ("c40-cast-comma0", "((struct S *)(0, p))->flag = 1;"),
        ("c40-cast-comma2", "((struct S *)(p, p))->flag = 1;"),
        ("c40-cast-cond", "((struct S *)(1 ? p : p))->flag = 1;"),
        ("c40-cast-multi-paren", "(((struct S *)p + 0))->flag = 1;"),
    ] {
        reject_field_write(tag, body);
    }
}

#[test]
fn conditional_and_comma_lvalues_invalidate_guard() {
    reject_field_write("c40-conditional-field", "(1 ? p : p)->flag = 1;");
    reject_field_write("c40-comma-field", "(p, p)->flag = 1;");
}

#[test]
fn inc_dec_and_address_of_unresolved_lvalues_invalidate_guard() {
    reject_field_write("c40-postinc-cast-field", "((SP)p)->flag++;");
    reject_field_write("c40-preinc-cast-field", "++((SP)(p))->flag;");
    reject_field_write("c40-amp-cast-field", "set1(&((SP)p)->flag);");
    reject_field_write("c40-amp-add0-field", "set1(&(p + 0)->flag);");
}

#[test]
fn unresolved_whole_object_assigns_invalidate_guard() {
    reject_whole_write("c40-star-add0-whole", "*(p + 0) = *src;");
    reject_whole_write("c40-star-conditional-whole", "*(1 ? p : p) = *src;");
    let p = TempProject::new("c40-ternary-nonlvalue-whole");
    p.write(
        "main.c",
        "\
struct S { int flag; };
int bad(struct S *p, struct S *src)
{
    int v;
    if (p->flag) v = 1;
    (1 ? p : p) = *src;
    if (p->flag) return v;
    return 0;
}
int main(void) { struct S a = {0}; struct S b = {1}; return bad(&a, &b); }
",
    );
    let out = Session::new().check(&manifest_in(&p));
    assert!(
        !out.ok,
        "c40-ternary-nonlvalue-whole: non-lvalue ternary assignment must be rejected"
    );
}

#[test]
fn positive_shapes_remain_clean() {
    let other_field = "\
struct S { int flag; int other; };
int bad(struct S *p)
{
    int v;
    if (p->flag) v = 1;
    p->other = 1;
    if (p->flag) return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_clean("c40-pos-other-field", other_field);
    let cast_reads = "\
struct S { int flag; };
typedef struct S *SP;
int bad(struct S *p)
{
    int v;
    if (p->flag) v = 1;
    int x = ((struct S *)(p + 0))->flag;
    int y = ((SP)p)->flag;
    int z = p->flag & 1;
    (void)x;
    (void)y;
    (void)z;
    struct S *q = p;
    (void)q;
    if (p->flag) return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_clean("c40-pos-cast-reads", cast_reads);
}
