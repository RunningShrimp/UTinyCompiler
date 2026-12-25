//! r18 card 22: path-sensitive loop-carried / first-iteration-guarded
//! uninitialized-read analysis.
//!
//! Positive shapes follow Linux `include/net/flow_offload.h` (`last_hw_stats`
//! guarded by `i` in `flow_action_for_each`), `arch/x86/kernel/cpu/rdrand.c`
//! (`prev` guarded by `i` in a `&&` short-circuit), `mm/mremap.c`
//! (`last_end` guarded by `seen_vma` in a ternary), and a `do { ... } while`
//! carried loop. Negative cases keep reporting real uninitialized reads when
//! no first-iteration guard holds or the carried assignment is not definite.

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

fn check_has_uninit(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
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

#[test]
fn flow_offload_loop_carried_guard_reads_clean() {
    let src = "\
int f(int *a, int n)
{
    int i;
    int last;
    int changed = 0;
    for (i = 0; i < n; i++) {
        if (i && a[i] != last)
            changed++;
        last = a[i];
    }
    return changed;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_clean("flow-offload-carried", src);
}

#[test]
fn rdrand_short_circuit_loop_carried_reads_clean() {
    let src = "\
int f(int *a, int n)
{
    int prev;
    int i;
    int changed = 0;
    for (i = 0; i < n; i++) {
        changed += i && a[i] != prev;
        prev = a[i];
    }
    return changed;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_clean("rdrand-carried", src);
}

#[test]
fn mremap_seen_flag_ternary_carried_reads_clean() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int seen = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        int off = seen ? a[i] - last : 0;
        last = a[i];
        seen = 1;
        sum += off;
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_clean("mremap-seen-carried", src);
}

#[test]
fn do_while_loop_carried_guard_reads_clean() {
    let src = "\
int f(int n)
{
    int prev;
    int i = 0;
    int sum = 0;
    do {
        if (i)
            sum += prev;
        prev = i;
        i++;
    } while (i < n);
    return sum;
}
int main(void) { return f(3); }
";
    check_clean("do-while-carried", src);
}

#[test]
fn unguarded_loop_carried_read_still_reports() {
    let src = "\
int f(int n)
{
    int prev;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        sum += prev;
        prev = i;
    }
    return sum;
}
int main(void) { return f(3); }
";
    check_has_uninit("unguarded-carried", src);
}

#[test]
fn guarded_never_assigned_loop_read_still_reports() {
    let src = "\
int f(int n)
{
    int last;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        if (i)
            sum += last;
    }
    return sum;
}
int main(void) { return f(3); }
";
    check_has_uninit("guarded-never-assigned", src);
}

#[test]
fn guarded_conditional_assignment_loop_read_still_reports() {
    let src = "\
int f(int n, int x)
{
    int last;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        if (x)
            last = i;
        if (i)
            sum += last;
    }
    return sum;
}
int main(void) { return f(3, 1); }
";
    check_has_uninit("guarded-conditional-assign", src);
}

#[test]
fn guard_reassigned_before_read_in_loop_still_reports() {
    let src = "\
int f(int n)
{
    int last;
    int seen = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        seen = 1;
        if (seen)
            sum += last;
        last = i;
    }
    return sum;
}
int main(void) { return f(3); }
";
    check_has_uninit("guard-reassigned-before-read", src);
}

#[test]
fn guard_with_escaped_address_in_loop_still_reports() {
    let src = "\
int f(int n)
{
    int last;
    int seen = 0;
    int *p = &seen;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        if (seen)
            sum += last;
        last = i;
        *p = 1;
    }
    return sum;
}
int main(void) { return f(3); }
";
    check_has_uninit("guard-address-escaped", src);
}

#[test]
fn nested_zero_iteration_outer_pass_still_reports() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int seen = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < i; j++) {
            if (seen)
                sum += last;
            last = a[j];
        }
        seen = 1;
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_has_uninit("nested-zero-iter-outer-pass", src);
}

#[test]
fn nested_unbraced_inner_loop_no_outer_ctx_fallback() {
    let src = "\
int f(int *a, int n, int m)
{
    int last;
    int seen = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < m; j++)
            seen ? (sum += last) : 0, seen = 1;
        last = a[i];
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2, 2); }
";
    check_has_uninit("nested-unbraced-inner-no-fallback", src);
}

#[test]
fn nested_unbraced_inner_summary_none_never_borrows_outer_ctx() {
    // The outer body definitely assigns `last` before its back-edge, so the
    // old outer-ctx fallback accepted this file even though the trailing
    // unbraced inner loop has no summary.  The conservative fix rejects it.
    let src = "\
int f(int *a, int n, int m)
{
    int last;
    int seen = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < m; j++)
            if (seen) sum += last;
        last = a[i];
        seen = 1;
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2, 2); }
";
    check_has_uninit("nested-summary-none-no-outer-fallback", src);
}

#[test]
fn guard_nonzero_at_loop_entry_still_reports() {
    let src = "\
int f(int n)
{
    int last;
    int seen = 1;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        if (seen)
            sum += last;
        last = i;
    }
    return sum;
}
int main(void) { return f(3); }
";
    check_has_uninit("guard-nonzero-entry", src);
}

#[test]
fn nested_inner_for_condition_self_mutating_guard_reports() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int g = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < (g ? (sum += last, 1) : (g = 1)); j++) {
        }
        last = a[i];
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_has_uninit("nested-inner-for-cond-self-mutate", src);
}

#[test]
fn nested_inner_while_condition_self_mutating_guard_reports() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int g = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        while (g ? (sum += last, 0) : (g = 1, 1)) {
        }
        last = a[i];
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_has_uninit("nested-inner-while-cond-self-mutate", src);
}

#[test]
fn nested_inner_for_post_self_mutating_guard_reports() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int g = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < 2; j++, (g ? (sum += last, 0) : (g = 1, 0))) {
        }
        last = a[i];
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_has_uninit("nested-inner-for-post-self-mutate", src);
}

#[test]
fn nested_inner_for_condition_guard_mutated_in_post_reports() {
    let src = "\
int f(int *a, int n)
{
    int last;
    int g = 0;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < (g ? (sum += last, 1) : 1); (g = 1)) {
        }
        last = a[i];
    }
    return sum;
}
int main(void) { int a[2] = {0, 1}; return f(a, 2); }
";
    check_has_uninit("nested-inner-for-cond-guard-post-mutate", src);
}
