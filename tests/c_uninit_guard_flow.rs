//! r18 card 19: path-sensitive uninitialized-read analysis must keep the
//! correlation between a guard condition/pointer and initialization across
//! branches, and flag implications must survive branch snapshot/restore.
//!
//! Positive shapes follow Linux `fs/proc/array.c` (`whole`/`min_flt`),
//! `block/blk-mq.c` (`old_hctx`/`old_node`), `fs/dcache.c` (`dir`/`n`) and
//! `kernel/time/timekeeping.c` (`do_interp`/`cs_was_changed_seq`); the
//! negative cases keep reporting real uninitialized reads.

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
fn same_condition_guard_reuse_keeps_initialization_after_merge() {
    let src = "\
int report(int whole, int n)
{
    int min_flt;
    if (whole)
        min_flt = 1;
    if (whole) {
        n = n + 1;
    } else {
        min_flt = 2;
    }
    return min_flt + n;
}
int main(void) { return report(0, 0); }
";
    check_clean("same-condition-reuse", src);
}

#[test]
fn pointer_associated_guard_allows_read_in_nonnull_branch() {
    let src = "\
struct node { int x; };
int read_v(int c)
{
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    }
    if (p)
        return v;
    return 0;
}
int main(void) { return read_v(0); }
";
    check_clean("pointer-guard-then", src);
}

#[test]
fn pointer_associated_guard_allows_read_after_early_null_return() {
    let src = "\
struct node { int x; };
int read_v_early(int c)
{
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    }
    if (!p)
        return 0;
    return v;
}
int main(void) { return read_v_early(0); }
";
    check_clean("pointer-guard-early-return", src);
}

#[test]
fn flag_implication_survives_else_branch_zero_assignment() {
    let src = "\
int flag_impl(int c)
{
    int v;
    int ok;
    if (c) {
        v = 7;
        ok = 1;
    } else {
        ok = 0;
    }
    if (ok)
        return v;
    return 0;
}
int main(void) { return flag_impl(0); }
";
    check_clean("flag-implication-across-branches", src);
}

#[test]
fn flag_implication_survives_do_while_branch_merge() {
    let src = "\
int flag_loop(int c, int n)
{
    int seq_val;
    _Bool do_interp;
    do {
        if (c) {
            seq_val = n;
            do_interp = 1;
        } else {
            do_interp = 0;
        }
    } while (n > 0);
    if (do_interp)
        return seq_val;
    return 0;
}
int main(void) { return flag_loop(0, 0); }
";
    check_clean("flag-implication-do-while", src);
}

#[test]
fn pointer_guard_invalidated_by_null_assignment_still_reports() {
    let src = "\
struct node { int x; };
int bad_p_null(int c)
{
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    }
    p = 0;
    if (p)
        return v;
    return 0;
}
int main(void) { return bad_p_null(0); }
";
    check_has_uninit("negative-p-null-assigned", src);
}

#[test]
fn unguarded_branch_read_still_reports() {
    let src = "\
int bad_no_guard(int c)
{
    int v;
    if (c)
        v = 1;
    if (!c)
        return v;
    return 0;
}
int main(void) { return bad_no_guard(0); }
";
    check_has_uninit("negative-no-guard", src);
}

#[test]
fn loop_partial_initialization_still_reports() {
    let src = "\
int bad_loop(int n)
{
    int v;
    for (int i = 0; i < n; i++) {
        if (i == 0)
            v = 1;
    }
    return v;
}
int main(void) { return bad_loop(0); }
";
    check_has_uninit("negative-loop", src);
}

#[test]
fn flag_implication_removed_by_later_zero_still_reports() {
    let src = "\
int bad_flag_cleared(int c)
{
    int v;
    int ok;
    if (c) {
        v = 1;
        ok = 1;
    } else {
        ok = 0;
    }
    ok = 0;
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad_flag_cleared(0); }
";
    check_has_uninit("negative-flag-cleared", src);
}

#[test]
fn flag_truthy_in_else_without_initialization_still_reports() {
    let src = "\
int bad_flag_other_else(int c)
{
    int v;
    int ok;
    if (c) {
        v = 1;
        ok = 1;
    } else {
        ok = 1;
    }
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad_flag_other_else(0); }
";
    check_has_uninit("negative-flag-other-else", src);
}

#[test]
fn flag_implication_does_not_leak_when_flag_is_assigned_unknown() {
    let src = "\
int set_ok(int x);
int bad_flag_unknown(int c, int x)
{
    int v;
    int ok = 0;
    if (c) {
        v = 1;
        ok = 1;
    }
    ok = set_ok(x);
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad_flag_unknown(1, 0); }
";
    check_has_uninit("negative-flag-unknown-assign", src);
}

#[test]
fn mutated_condition_branch_still_reports_uninit() {
    let src = "\
int bad(int c) {
    int v;
    if (c)
        v = 1;
    if (!c)
        c = 1;
    if (c)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-cond-mutated", src);
}

#[test]
fn mutated_condition_compound_assign_still_reports_uninit() {
    let src = "\
int bad(int c) {
    int v;
    if (c)
        v = 1;
    if (!c)
        c += 1;
    if (c)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-cond-compound-mutated", src);
}

#[test]
fn flag_condition_mutated_in_branch_still_reports_uninit() {
    let src = "\
int bad(int x) {
    int v;
    int ok = 0;
    if (x) {
        v = 1;
        ok = 1;
    }
    if (!ok) {
        ok = 1;
    }
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-flag-cond-mutated", src);
}

#[test]
fn flag_condition_mutated_in_both_branches_still_reports_uninit() {
    let src = "\
int bad(int x) {
    int v;
    int ok = 0;
    if (x) {
        v = 1;
        ok = 1;
    }
    if (ok) {
        ok = 1;
    } else {
        ok = 1;
    }
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-flag-cond-both-branches-mutated", src);
}

#[test]
fn pointer_guard_invalidated_by_address_escape_still_reports_uninit() {
    let src = "\
struct node { int x; };
static void setp(struct node **pp, struct node *v) { *pp = v; }
int bad(int c) {
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    } else {
        p = 0;
    }
    setp(&p, &n);
    if (p)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-pointer-alias-escape", src);
}

#[test]
fn pointer_guard_invalidated_by_early_address_escape_still_reports_uninit() {
    let src = "\
struct node { int x; };
static void setp(struct node **pp, struct node *v) { *pp = v; }
int bad(int c) {
    struct node n = {0};
    struct node *p = 0;
    struct node **pp = &p;
    int v;
    if (c) {
        p = &n;
        v = 5;
    } else {
        p = 0;
    }
    setp(pp, &n);
    if (p)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-pointer-early-alias-escape", src);
}

#[test]
fn flag_guard_invalidated_by_address_escape_still_reports_uninit() {
    let src = "\
static void setflag(int *f) { *f = 1; }
int bad(int c) {
    int v;
    int ok = 0;
    if (c) {
        v = 5;
        ok = 1;
    } else {
        ok = 0;
    }
    setflag(&ok);
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-flag-alias-escape", src);
}

#[test]
fn cast_address_escape_flag() {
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
int main(void) { return bad(0); }
";
    check_has_uninit("negative-cast-flag-alias", src);
    let decl_init = "\
int bad(int c) {
    int v;
    int ok = 0;
    if (c) { v = 1; ok = 1; }
    int *q = (int *)&ok;
    *q = 1;
    if (ok) return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-cast-flag-decl-init", decl_init);
}

#[test]
fn double_cast_address_escape_flag() {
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
    int *q = (int *)(void *)&ok;
    *q = 1;
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-double-cast-flag-alias", src);
}

#[test]
fn cast_address_escape_pointer() {
    let src = "\
struct node { int x; };
void setp(struct node **pp, struct node *n) { *pp = n; }
int bad(int c)
{
    struct node n = {0};
    struct node *p = 0;
    int v;
    if (c) {
        p = &n;
        v = 5;
    }
    struct node **q = (struct node **)&p;
    setp(q, &n);
    if (p)
        return v;
    return 0;
}
int main(void) { return bad(0); }
";
    check_has_uninit("negative-cast-pointer-alias", src);
}

#[test]
fn return_address_escape_shapes() {
    let casted = "\
static int *bad(int c)
{
    int n = 0;
    int *v;
    int ok;
    if (c) {
        v = &n;
        ok = 1;
    } else {
        ok = 0;
    }
    if (c == 9)
        return (int *)&ok;
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0) != 0; }
";
    check_has_uninit("negative-return-cast-address-alias", casted);
    let double_casted = "\
static int *bad(int c)
{
    int n = 0;
    int *v;
    int ok;
    if (c) {
        v = &n;
        ok = 1;
    } else {
        ok = 0;
    }
    if (c == 9)
        return (int *)(void *)&ok;
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0) != 0; }
";
    check_has_uninit("negative-return-double-cast-address-alias", double_casted);
    let direct = "\
static int *bad(int c)
{
    int n = 0;
    int *v;
    int ok;
    if (c) {
        v = &n;
        ok = 1;
    } else {
        ok = 0;
    }
    if (c == 9)
        return &ok;
    if (ok)
        return v;
    return 0;
}
int main(void) { return bad(0) != 0; }
";
    check_has_uninit("negative-return-direct-address-alias", direct);
}
