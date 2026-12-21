//! r18 card 54: goto label init-state merging in normal and diagnostic-only
//! passes, plus constant-dead suppression of array bounds checks.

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

fn check_diags(tag: &str, src: &str) -> (bool, Vec<(String, String)>) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    (
        out.ok,
        out.diagnostics
            .iter()
            .map(|d| (d.code.clone(), d.message.clone()))
            .collect(),
    )
}

fn check_clean(tag: &str, src: &str) {
    let (ok, diags) = check_diags(tag, src);
    assert!(ok, "{tag}: check must accept the TU, got: {diags:?}");
}

fn check_has_code(tag: &str, src: &str, code: &str) {
    let (ok, diags) = check_diags(tag, src);
    assert!(!ok, "{tag}: check must reject the TU");
    assert!(
        diags.iter().any(|(c, _)| c == code),
        "{tag}: expected {code}, got: {diags:?}"
    );
}

#[test]
fn scheduler_shape_goto_initializes_err_clean() {
    let src = r#"
struct T { int x; };
int cond(struct T *p);
int g(void);
int h(void);
int f(struct T *p) {
    int err;
    if (cond(p)) { err = -1; goto out; }
    if (!g()) { err = -2; goto out; }
    return h();
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_clean("goto-scheduler-shape", src);
}

#[test]
fn goto_uninitialized_directly_reports() {
    let src = r#"
int f(void) {
    int err;
    goto out;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_code("goto-uninit-direct", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn goto_partial_uninit_path_reports() {
    let src = r#"
int f(int c) {
    int err;
    if (c) { err = 1; goto out; }
    goto out;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_code("goto-partial-path", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn goto_fallthrough_uninit_reports() {
    let src = r#"
int f(int c) {
    int err;
    if (c) { err = 1; goto out; }
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_code("goto-fallthrough-uninit", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn goto_nested_partial_path_reports() {
    let src = r#"
int f(int c) {
    int err;
    if (c) {
        {
            err = 1;
            goto out;
        }
    }
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_code("goto-nested-partial", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn goto_after_unreachable_assignment_still_reports() {
    let src = r#"
int f(void) {
    int err;
    goto out;
    err = 5;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_has_code("goto-unreachable-assign", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn dead_const_goto_does_not_pollute_label_merge() {
    let src = r#"
int f(void) {
    int err;
    if (0)
        goto out;
    err = 5;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_clean("goto-dead-const-edge", src);
}

#[test]
fn goto_and_fallthrough_both_initialize_clean() {
    let src = r#"
int f(int c) {
    int err;
    if (c) { err = 1; goto out; }
    err = 2;
out:
    return err;
}
int main(void) { return 0; }
"#;
    check_clean("goto-fallthrough-init", src);
}

#[test]
fn multi_label_order_clean() {
    let src = r#"
int f(int c) {
    int x;
    if (c) { x = 1; goto second; }
first:
    x = 2;
second:
    return x;
}
int main(void) { return 0; }
"#;
    check_clean("goto-multi-label", src);
}

#[test]
fn goto_inside_loop_and_switch_clean() {
    let src = r#"
int loop_case(int c) {
    int r = 0;
    for (int i = 0; i < c; i++) {
        if (i == 2) { r = i; goto out; }
    }
    r = 1;
out:
    return r;
}
int switch_case(int x) {
    int r;
    switch (x) {
    case 1: r = 1; goto out;
    default: r = 2; goto out;
    }
out:
    return r;
}
int main(void) { return loop_case(1) + switch_case(1); }
"#;
    check_clean("goto-loop-switch", src);
}

#[test]
fn earlier_error_keeps_goto_flow_analysis() {
    let src = r#"
struct T { int v; };
int cond(struct T *p);
int g(void);
int h(void);
int bad(void) {
    int a[3];
    return a[5];
}
int f(struct T *p) {
    int err;
    if (cond(p)) { err = -1; goto out; }
    if (!g()) { err = -2; goto out; }
    return h();
out:
    return err;
}
int main(void) { return 0; }
"#;
    let (ok, diags) = check_diags("goto-degraded-after-error", src);
    assert!(!ok, "the live array bounds error must be reported");
    assert!(
        diags.iter().any(|(c, _)| c == "E-CHECK-ARRAY-BOUNDS"),
        "expected E-CHECK-ARRAY-BOUNDS, got: {diags:?}"
    );
    assert!(
        !diags.iter().any(|(c, _)| c == "E-CHECK-UNINIT-READ"),
        "goto label merge must still run after an earlier TU error: {diags:?}"
    );
}

#[test]
fn earlier_error_keeps_sched_feat_guard_analysis() {
    let src = r#"
#define sched_feat(x) (sysctl_sched_features & (1UL << __SCHED_FEAT_##x))
extern unsigned int sysctl_sched_features;
enum { __SCHED_FEAT_LATENCY_WARN = 2, __SCHED_FEAT_HRTICK = 3 };
static unsigned long sample_latency(void) { return 5; }
int bad(void) {
    int a[3];
    return a[5];
}
int f(void) {
    unsigned long resched_latency;
    if (sched_feat(LATENCY_WARN))
        resched_latency = sample_latency();
    if (sched_feat(LATENCY_WARN) && resched_latency)
        return (int)resched_latency;
    return 0;
}
int main(void) { return 0; }
"#;
    let (ok, diags) = check_diags("sched-feat-degraded-after-error", src);
    assert!(!ok, "the live array bounds error must be reported");
    assert!(
        diags.iter().any(|(c, _)| c == "E-CHECK-ARRAY-BOUNDS"),
        "expected E-CHECK-ARRAY-BOUNDS, got: {diags:?}"
    );
    assert!(
        !diags.iter().any(|(c, _)| c == "E-CHECK-UNINIT-READ"),
        "condition guard must still run after an earlier TU error: {diags:?}"
    );
}

#[test]
fn array_bounds_direct_reports() {
    let src = r#"
int f(void) {
    int a[3];
    return a[5];
}
int main(void) { return 0; }
"#;
    check_has_code("bounds-direct", src, "E-CHECK-ARRAY-BOUNDS");
}

#[test]
fn array_bounds_live_const_true_branch_reports() {
    let src = r#"
int f(void) {
    int a[3];
    if (1)
        return a[5];
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_code("bounds-live-if-one", src, "E-CHECK-ARRAY-BOUNDS");
}

#[test]
fn array_bounds_runtime_ternary_reports() {
    let src = r#"
int f(int c) {
    int a[3];
    return c ? a[5] : 0;
}
int main(void) { return 0; }
"#;
    check_has_code("bounds-runtime-ternary", src, "E-CHECK-ARRAY-BOUNDS");
}

#[test]
fn array_bounds_unselected_const_ternary_clean() {
    let src = r#"
int f(void) {
    int a[3];
    return 0 ? a[-1] : 1;
}
int main(void) { return 0; }
"#;
    check_clean("bounds-dead-ternary", src);
}

#[test]
fn array_bounds_dead_if_zero_clean() {
    let src = r#"
int f(void) {
    int a[3];
    if (0)
        return a[-1];
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bounds-dead-if-zero", src);
}

#[test]
fn array_bounds_live_if_one_negative_reports() {
    let src = r#"
int f(void) {
    int a[3];
    if (1)
        return a[-1];
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_code("bounds-live-if-one-neg", src, "E-CHECK-ARRAY-BOUNDS");
}

#[test]
fn sched_feat_bitmask_repeated_condition_clean() {
    let src = r#"
#define sched_feat(x) (sysctl_sched_features & (1UL << __SCHED_FEAT_##x))
extern unsigned int sysctl_sched_features;
enum { __SCHED_FEAT_LATENCY_WARN = 2, __SCHED_FEAT_HRTICK = 3 };
static unsigned long sample_latency(void) { return 5; }
static void tick_aux(void) { }
int f(void) {
    unsigned long resched_latency;
    if (sched_feat(LATENCY_WARN))
        resched_latency = sample_latency();
    tick_aux();
    if (sched_feat(LATENCY_WARN) && resched_latency)
        return (int)resched_latency;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("sched-feat-bitmask", src);
}

#[test]
fn sched_feat_different_mask_reports() {
    let src = r#"
#define sched_feat(x) (sysctl_sched_features & (1UL << __SCHED_FEAT_##x))
extern unsigned int sysctl_sched_features;
enum { __SCHED_FEAT_LATENCY_WARN = 2, __SCHED_FEAT_HRTICK = 3 };
static unsigned long sample_latency(void) { return 5; }
int f(void) {
    unsigned long resched_latency;
    if (sched_feat(LATENCY_WARN))
        resched_latency = sample_latency();
    if (sched_feat(HRTICK) && resched_latency)
        return (int)resched_latency;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_code("sched-feat-different", src, "E-CHECK-UNINIT-READ");
}

#[test]
fn sched_feat_global_write_invalidates_guard() {
    let src = r#"
#define sched_feat(x) (sysctl_sched_features & (1UL << __SCHED_FEAT_##x))
extern unsigned int sysctl_sched_features;
enum { __SCHED_FEAT_LATENCY_WARN = 2, __SCHED_FEAT_HRTICK = 3 };
static unsigned long sample_latency(void) { return 5; }
int f(void) {
    unsigned long resched_latency;
    if (sched_feat(LATENCY_WARN))
        resched_latency = sample_latency();
    sysctl_sched_features = 0;
    if (sched_feat(LATENCY_WARN) && resched_latency)
        return (int)resched_latency;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_code("sched-feat-global-write", src, "E-CHECK-UNINIT-READ");
}
