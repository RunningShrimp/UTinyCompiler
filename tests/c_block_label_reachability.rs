//! r18 card 42: labels reached by a live `goto` inside nested blocks must
//! clear inherited unreachable-code (`const_dead`) suppression from the
//! labeled statement onward, and a block that falls through from such a label
//! restores outer sequential reachability. Genuinely dead code stays
//! suppressed.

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

fn check_uninit(tag: &str, src: &str, var: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let diags = diags_of(&out);
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ" && d.message.contains(var)),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ for `{var}`, got {diags:?}"
    );
}

#[test]
fn nested_block_goto_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
L:
        return x;
    }
}
int main(void) { return f(); }
"#;
    check_uninit("nested-goto-label-return", src, "x");
}

#[test]
fn nested_block_label_fallthrough_restores_outer_flow() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
L:
        ;
    }
    return x;
}
int main(void) { return f(); }
"#;
    check_uninit("nested-goto-label-fallthrough", src, "x");
}

#[test]
fn multi_level_nested_block_goto_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
        {
L:
            return x;
        }
    }
}
int main(void) { return f(); }
"#;
    check_uninit("multi-level-nested-goto-label", src, "x");
}

#[test]
fn goto_chain_through_block_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    goto A;
    {
A:
        goto B;
    }
B:
    return x;
}
int main(void) { return f(); }
"#;
    check_uninit("goto-chain-through-block", src, "x");
}

#[test]
fn fallthrough_to_label_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    if (0)
        goto L;
L:
    return x;
}
int main(void) { return f(); }
"#;
    check_uninit("const-false-goto-fallthrough-to-label", src, "x");
}

#[test]
fn const_true_goto_into_block_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    if (1)
        goto L;
    {
L:
        return x;
    }
}
int main(void) { return f(); }
"#;
    check_uninit("const-true-goto-into-block-label", src, "x");
}

#[test]
fn dead_code_stays_suppressed() {
    let const_true_return = r#"
int f(void) {
    if (1) {
        return 0;
    }
    int x;
    return x;
}
int main(void) { return f(); }
"#;
    check_clean("dead-after-const-true-return", const_true_return);

    let label_no_read = r#"
int f(void) {
    goto L;
    {
        int y;
L:
        return 0;
    }
}
int main(void) { return f(); }
"#;
    check_clean("dead-decl-before-goto-label", label_no_read);

    let dead_use_before_label = r#"
static int use(int v) { return v; }
int f(void) {
    goto L;
    {
        int y;
        use(y);
L:
        return 0;
    }
}
int main(void) { return f(); }
"#;
    check_clean("dead-use-before-goto-label", dead_use_before_label);
}

#[test]
fn dead_block_label_not_targeted_keeps_suppression() {
    let src = r#"
int f(void) {
    int x;
    goto A;
    {
L:
        return x;
    }
A:
    return 0;
}
int main(void) { return f(); }
"#;
    check_clean("dead-block-untargeted-label", src);
}

#[test]
fn constant_branch_uninit_regressions() {
    let dead = r#"
int f(void) {
    if (0) {
        int y;
        return y;
    }
    return 0;
}
int main(void) { return f(); }
"#;
    check_clean("dead-branch-uninit-suppressed", dead);

    let live = r#"
int f(void) {
    if (1) {
        int y;
        return y;
    }
    return 0;
}
int main(void) { return f(); }
"#;
    check_uninit("live-branch-uninit-reported", live, "y");
}

#[test]
fn ordinary_goto_initialization_remains_clean() {
    let src = r#"
int f(int c) {
    int x;
    if (c) {
        x = 1;
        goto out;
    }
    return -1;
out:
    return x;
}
int main(void) { return f(0); }
"#;
    check_clean("ordinary-goto-label-merges-init", src);
}
#[test]
fn label_inside_nested_const_dead_if_reports_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
        if (0) {
L:
            return x;
        }
    }
}
int main(void) { return f(); }
"#;
    check_uninit("label-inside-nested-const-dead-if", src, "x");
}

#[test]
fn chained_labels_in_block_report_uninit_read() {
    let src = r#"
int f(void) {
    int x;
    goto L2;
    {
L1:
L2:
        return x;
    }
}
int main(void) { return f(); }
"#;
    check_uninit("chained-labels-in-block", src, "x");
}

#[test]
fn label_after_return_tail_fallthrough_restores_outer_flow() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
        return 0;
L:
        ;
    }
    return x;
}
int main(void) { return f(); }
"#;
    check_uninit("label-after-return-tail-fallthrough", src, "x");
}

#[test]
fn nested_const_dead_branch_label_fallthrough_restores_outer_flow() {
    let src = r#"
int f(void) {
    int x;
    goto L;
    {
        if (0) {
L:
            ;
        }
    }
    return x;
}
int main(void) { return f(); }
"#;
    check_uninit("nested-const-dead-label-fallthrough", src, "x");
}
