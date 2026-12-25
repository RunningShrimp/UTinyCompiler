//! r18 card 44: null-flow facts across `||` short-circuit evaluation and
//! after an early-return null guard.
//!
//! Positive shapes follow Linux `mm/gup.c` (`if (!vma || start >= vma->vm_end)`)
//! and `mm/page_alloc.c` (`if (!pcp) return NULL;` before `pcp->free_count`);
//! negative cases keep reporting real null dereferences.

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

fn check_null_deref(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-NULL-DEREF"),
        "{tag}: check must reject the TU with E-CHECK-NULL-DEREF, got {diags:?}"
    );
}

#[test]
fn or_rhs_sees_left_truthy_fact_after_not_null_guard() {
    let src = "\
struct vm_area_struct { unsigned long vm_end; };
int gup_parameter(struct vm_area_struct *vma, unsigned long start)
{
    if (!vma || start >= vma->vm_end)
        return 0;
    return 1;
}
int gup_local_null(unsigned long start)
{
    struct vm_area_struct *vma = 0;
    if (!vma || start >= vma->vm_end)
        return 0;
    return 1;
}
int gup_reassigned(struct vm_area_struct *vma, unsigned long start)
{
    vma = 0;
    if (!vma || start >= vma->vm_end)
        return 0;
    return 1;
}
int main(void) { return gup_parameter(0, 0) + gup_local_null(0) + gup_reassigned(0, 0); }
";
    check_clean("or-rhs-not-null", src);
}

#[test]
fn and_rhs_sees_left_truthy_fact_and_negated_and_reports_null() {
    let src = "\
struct S { int x; };
int ok(struct S *p)
{
    p = 0;
    if (p && p->x > 0)
        return 0;
    return 1;
}
int main(void) { return ok(0); }
";
    check_clean("and-rhs-truthy", src);
    let bad = "\
struct S { int x; };
int bad(struct S *p)
{
    p = 0;
    if (!p && p->x > 0)
        return 0;
    return 1;
}
int main(void) { return bad(0); }
";
    check_null_deref("and-rhs-null", bad);
}

#[test]
fn or_rhs_still_dereferences_null_when_left_is_false() {
    let src = "\
struct S { int x; };
int f(struct S *p)
{
    p = 0;
    if (p || p->x)
        return 0;
    return 1;
}
int main(void) { return f(0); }
";
    check_null_deref("or-rhs-null-deref", src);
}

#[test]
fn early_null_return_clears_null_fact_on_continuation() {
    let src = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("early-return-null", src);
    let macro_src = "\
#define NULL ((void *)0)
#define TRY(x) NULL
struct S { int x; };
int f(void)
{
    struct S *p;
    p = TRY(0);
    if (!p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("early-return-null-macro", macro_src);
}

#[test]
fn non_terminating_guard_keeps_possibly_null_continuation() {
    let src = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p) {
    }
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("non-terminating-guard", src);
}

#[test]
fn reassignment_after_early_return_restores_null_fact() {
    let src = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        return 0;
    p = 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("reassigned-null-after-early-return", src);
}

#[test]
fn truthy_early_return_continues_with_possibly_null_pointer() {
    let src = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("truthy-early-return-null", src);
}

#[test]
fn plain_null_pointer_flow_positives_and_negatives() {
    let clean_src = "\
struct S { int x; };
struct S g;
int read_param(struct S *p) { return p->x; }
int read_addr(void)
{
    struct S s = { 0 };
    struct S *p = 0;
    p = &s;
    return p->x;
}
int main(void) { return read_param(&g) + read_addr(); }
";
    check_clean("plain-null-flow-clean", clean_src);
    let bad = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("plain-null-flow-deref", bad);
}

#[test]
fn condition_null_assignment_is_not_cleared_on_continuation() {
    let simple = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-simple", simple);
    let comma = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0, 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-comma", comma);
    let cast = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = (struct S *)0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-cast", cast);
    let macro_null = "\
#define NULL ((void *)0)
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = NULL))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-macro", macro_null);
}

#[test]
fn condition_null_assignment_with_else_arm_reports() {
    let else_deref = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0))
        return 0;
    else
        return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-else-deref", else_deref);
    let no_deref = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0))
        return 0;
    return 0;
}
int main(void) { return 0; }
";
    check_clean("cond-assign-null-no-deref", no_deref);
}

#[test]
fn non_terminating_condition_assignment_reports_null_deref() {
    let src = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0)) {
    }
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-assign-null-empty-then", src);
}

#[test]
fn condition_writes_other_locals_keep_unrelated_clear() {
    let other = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    int q = 0;
    if (!p || (q = 0))
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-write-other-local", other);
    let field = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p || p->x++)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-field-inc-not-pointer-write", field);
    let inc = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p || p++)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-pointer-inc", inc);
}

#[test]
fn condition_compound_and_escape_writes_preserve_null_fact() {
    let compound = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p || (p += 0))
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-compound-null", compound);
    let escape_then_assign = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (&p, p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-addr-then-null", escape_then_assign);
    let call_escape_then_assign = "\
struct S { int x; };
int reset(struct S **pp) { *pp = 0; return 0; }
int f(struct S *p)
{
    if (!p || (reset(&p), p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-call-escape-then-null", call_escape_then_assign);
}

#[test]
fn early_null_guard_regressions_and_goto_merge() {
    let clean_guard = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-plain-guard-clean", clean_guard);
    let reassigned = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        return 0;
    p = 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-reassigned-after-guard", reassigned);
    let truthy_guard = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-truthy-guard", truthy_guard);
    let goto_merge = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        goto L;
    return 0;
L:  return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-goto-merge-null", goto_merge);
}

#[test]
fn statement_expression_condition_direct_null_write_reports() {
    let direct = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || ({ p = 0; 0; }))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-direct-assign-null", direct);
    let nested_outer_null = "struct S { int x; };
int f(struct S *p)
{
    int q = 0;
    if (!p || ({ p = 0; ({ q = 1; 0; }); 0; }))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-nested-outer-null", nested_outer_null);
    let nested_stmt_expr = "\
struct S { int x; };
int f(struct S *p)
{
    int q = 0;
    if (!p || ({ q = 1; ({ p = 0; 0; }); 0; }))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref(
        "cond-stmtexpr-nested-stmtexpr-assign-null",
        nested_stmt_expr,
    );
    let prefix_dec_comma = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || ({ --p, p = 0; 0; }))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-prefix-dec-comma-null", prefix_dec_comma);
}

#[test]
fn statement_expression_condition_compound_write_reports() {
    let compound = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p || ({ p += 0; 0; }))
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-stmtexpr-compound-null", compound);
}

#[test]
fn statement_expression_condition_clean_decl_and_other_writes() {
    let decl_local_clean = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || ({ int q = 1; q; }))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_clean("cond-stmtexpr-decl-local-clean", decl_local_clean);
    let other_write_clean = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    int q = 0;
    if (!p || ({ q = 1; 0; }))
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-stmtexpr-other-write-clean", other_write_clean);
}

#[test]
fn statement_expression_condition_regressions_preserved() {
    let simple = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-regress-simple", simple);
    let comma = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p = 0, 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-regress-comma", comma);
    let compound_then_null = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (p += 0, p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-regress-compound", compound_then_null);
    let prefix_dec_then_null = "\
struct S { int x; };
int f(struct S *p)
{
    if (!p || (--p, p = 0))
        return 0;
    return p->x;
}
int main(void) { return 0; }
";
    check_null_deref("cond-stmtexpr-regress-prefix-dec", prefix_dec_then_null);
    let clean_after_early_guard = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    p = 0;
    if (!p)
        return 0;
    return p->x;
}
int main(void) { return f(); }
";
    check_clean("cond-stmtexpr-regress-clean", clean_after_early_guard);
    let goto_merge = "\
struct S { int x; };
int f(void)
{
    struct S *p = 0;
    if (!p)
        goto L;
    return 0;
L:  return p->x;
}
int main(void) { return f(); }
";
    check_null_deref("cond-stmtexpr-regress-goto-merge", goto_merge);
}
