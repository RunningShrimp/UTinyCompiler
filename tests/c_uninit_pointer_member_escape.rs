//! r18 card 36: taking the address of a member through a pointer
//! (`&chan->lock`, `&chan->device->lock`) must not mark the pointer local as
//! address-escaped; the pointed-to member address does not expose the pointer
//! variable's own storage, so repeated pointer-member guards remain valid
//! (Linux `include/linux/dmaengine.h:1125`). Direct address-of forms and
//! addresses of local struct fields must stay conservatively escaped.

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
fn pointer_member_address_keeps_guard_reuse_clean() {
    let src = "\
struct dev { int fn; int lock; };
struct chan { struct dev *device; };
int prep(struct chan *chan)
{
    int flags;
    if (!chan->device->fn)
        flags = 7;
    int *q = &chan->device->lock;
    (void)q;
    if (!chan->device->fn)
        return flags;
    return 0;
}
int main(void) { return 0; }
";
    check_clean("pointer-member-address-nested", src);
}

#[test]
fn direct_pointer_member_address_keeps_guard_reuse_clean() {
    let src = "\
struct lock_chan { int lock; };
int lock_prep(struct lock_chan *chan)
{
    int flags;
    if (!chan->lock)
        flags = 3;
    int *q = &chan->lock;
    (void)q;
    if (!chan->lock)
        return flags;
    return 0;
}
int main(void) { return 0; }
";
    check_clean("pointer-member-address-direct", src);
}

#[test]
fn pure_pointer_member_guard_reuse_is_clean() {
    let src = "\
struct p { int fn; };
int ctl(struct p *p)
{
    int v;
    if (!p->fn)
        v = 1;
    if (!p->fn)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_clean("pointer-member-guard-control", src);
}

#[test]
fn parameter_address_escape_still_reports_uninit() {
    let src = "\
int bad(int c)
{
    int v;
    if (c)
        v = 1;
    int *q = &c;
    (void)q;
    if (c)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-param-address-escape", src);
}

#[test]
fn local_object_field_address_escape_still_reports_uninit() {
    let src = "\
struct S { int flag; };
int bad(void)
{
    struct S s = {0};
    int v;
    if (!s.flag)
        v = 1;
    int *q = &s.flag;
    *q = 1;
    if (!s.flag)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-local-struct-field-address-escape", src);
}

#[test]
fn cast_address_escape_still_reports_uninit() {
    let src = "\
int bad(int c)
{
    int v;
    int ok;
    if (c) {
        v = 1;
        ok = 1;
    } else {
        ok = 0;
    }
    int *q = (int *)&ok;
    *q = 1;
    if (ok)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-cast-address-escape", src);
    let direct = "\
int bad2(int c)
{
    int v;
    int ok;
    if (c) {
        v = 1;
        ok = 1;
    } else {
        ok = 0;
    }
    int *q = &ok;
    *q = 0;
    if (ok)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-direct-address-escape", direct);
}

#[test]
fn parenthesized_and_subscript_address_escapes_still_report_uninit() {
    let parenthesized = "\
int bad(int c)
{
    int v;
    int ok;
    if (c) {
        v = 1;
        ok = 1;
    } else {
        ok = 0;
    }
    int *q = &(ok);
    *q = 0;
    if (ok)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-parenthesized-address-escape", parenthesized);
    let subscript = "\
int bad(int *ok)
{
    int v;
    if (ok)
        v = 1;
    int *q = &ok[0];
    (void)q;
    if (ok)
        return v;
    return 0;
}
int main(void) { return 0; }
";
    check_has_uninit("negative-subscript-address-escape", subscript);
}

#[test]
fn alias_field_write_through_address_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    int *q = &p->flag;
    *q = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-field-write", src);
}

#[test]
fn negated_field_alias_flip_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (!p->flag)
        v = 1;
    int *q = &p->flag;
    *q = 0;
    if (!p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {1}; return bad(&s); }
";
    check_has_uninit("negated-field-alias-flip", src);
}

#[test]
fn dmaengine_guard_field_alias_flip_invalidates_guard() {
    let src = "\
struct dev { int fn; int lock; };
struct chan { struct dev *device; };
int prep(struct chan *chan)
{
    int flags;
    if (!chan->device->fn)
        flags = 7;
    int *q = &chan->device->fn;
    *q = 0;
    if (!chan->device->fn)
        return flags;
    return 0;
}
int main(void) { struct dev d = {1, 0}; struct chan c = {&d}; return prep(&c); }
";
    check_has_uninit("dmaengine-guard-field-alias-flip", src);
}

#[test]
fn deref_member_address_write_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    *(&p->flag) = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("deref-member-address-write", src);
}

#[test]
fn helper_field_alias_write_invalidates_guard() {
    let src = "\
struct S { int flag; };
void set1(int *x) { *x = 1; }
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    set1(&p->flag);
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("helper-field-alias-write", src);
}

#[test]
fn pointer_member_alias_write_invalidates_guard() {
    let src = "\
struct N { int x; };
struct S { struct N *a; };
int bad(struct S *p)
{
    int v;
    if (!p->a)
        v = 1;
    struct N **q = &p->a;
    *q = 0;
    if (!p->a)
        return v;
    return 0;
}
int main(void) { struct N n = {0}; struct S s = {&n}; return bad(&s); }
";
    check_has_uninit("pointer-member-alias-write", src);
    let paren = "\
struct N { int x; };
struct S { struct N *a; };
int bad(struct S *p)
{
    int v;
    if (!p->a)
        v = 1;
    struct N **q = &(p->a);
    *q = 0;
    if (!p->a)
        return v;
    return 0;
}
int main(void) { struct N n = {0}; struct S s = {&n}; return bad(&s); }
";
    check_has_uninit("parenthesized-pointer-member-alias-write", paren);
}

#[test]
fn nested_field_alias_write_invalidates_guard() {
    let src = "\
struct N { int flag; };
struct S { struct N *a; };
int bad(struct S *p)
{
    int v;
    if (p->a->flag)
        v = 1;
    int *q = &p->a->flag;
    *q = 1;
    if (p->a->flag)
        return v;
    return 0;
}
int main(void) { struct N n = {0}; struct S s = {&n}; return bad(&s); }
";
    check_has_uninit("nested-field-alias-write", src);
}

#[test]
fn parenthesized_field_address_alias_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    int *q = &(p->flag);
    *q = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("parenthesized-field-address-alias", src);
}

#[test]
fn direct_field_assignment_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    p->flag = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("direct-field-assignment", src);
}

#[test]
fn deref_paren_field_alias_invalidates_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    int *q = &(*p).flag;
    *q = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("deref-paren-field-alias", src);
}

#[test]
fn unrelated_field_alias_write_keeps_guard_clean() {
    let src = "\
struct S { int flag; int other; };
int bad(struct S *p)
{
    int v;
    if (p->flag)
        v = 1;
    int *q = &p->other;
    *q = 1;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_clean("unrelated-field-alias-write", src);
}

#[test]
fn alias_guard_same_alias_write_invalidates() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    int *q = &p->flag;
    if (*q)
        v = 1;
    *q = 1;
    if (*q)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-guard-same-alias-write", src);
}

#[test]
fn alias_guard_paren_write_invalidates() {
    let star_paren = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    int *q = &p->flag;
    if (*(q))
        v = 1;
    *(q) = 1;
    if (*(q))
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-guard-star-paren-write", star_paren);
    let paren_star = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    int *q = &p->flag;
    if ((*q))
        v = 1;
    (*q) = 1;
    if ((*q))
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-guard-paren-star-write", paren_star);
}

#[test]
fn alias_guard_direct_field_write_invalidates() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    int *q = &p->flag;
    if (*q)
        v = 1;
    p->flag = 1;
    if (*q)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-guard-direct-field-write", src);
}

#[test]
fn alias_guard_other_alias_write_invalidates() {
    let src = "\
struct S { int flag; };
int bad(struct S *p)
{
    int v;
    int *q = &p->flag;
    int *r = &p->flag;
    if (*q)
        v = 1;
    *r = 1;
    if (*q)
        return v;
    return 0;
}
int main(void) { struct S s = {0}; return bad(&s); }
";
    check_has_uninit("alias-guard-other-alias-write", src);
}

#[test]
fn local_struct_alias_guard_write_invalidates() {
    let src = "\
struct S { int flag; };
int bad(void)
{
    struct S s = {0};
    int v;
    int *q = &s.flag;
    if (*q)
        v = 1;
    *q = 1;
    if (*q)
        return v;
    return 0;
}
int main(void) { return bad(); }
";
    check_has_uninit("local-struct-alias-guard-write", src);
}

#[test]
fn whole_struct_deref_assign_invalidates_field_guard() {
    let src = "\
struct S { int flag; };
int bad(struct S *p, struct S *src)
{
    int v;
    if (p->flag)
        v = 1;
    *p = *src;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S a = {0}; struct S b = {1}; return bad(&a, &b); }
";
    check_has_uninit("whole-struct-deref-assign", src);
}

#[test]
fn whole_struct_paren_deref_assign_invalidates() {
    let paren = "\
struct S { int flag; };
int bad(struct S *p, struct S *src)
{
    int v;
    if (p->flag)
        v = 1;
    (*p) = *src;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S a = {0}; struct S b = {1}; return bad(&a, &b); }
";
    check_has_uninit("whole-struct-paren-deref-assign", paren);
    let star_paren = "\
struct S { int flag; };
int bad(struct S *p, struct S *src)
{
    int v;
    if (p->flag)
        v = 1;
    *(p) = *src;
    if (p->flag)
        return v;
    return 0;
}
int main(void) { struct S a = {0}; struct S b = {1}; return bad(&a, &b); }
";
    check_has_uninit("whole-struct-star-paren-assign", star_paren);
}
