//! r15 card 2: the `for (...; ...; post)` increment expression runs after the
//! body (or after a `continue`), never on entry before the first iteration.
//! Lowering the post expression before the body made the definite-assignment
//! checker report a body-initialized variable as uninitialized at the loop
//! header (`ident_map.c`, `char_dev.c`, `proc_sysctl.c`, ...).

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

fn check_src(tag: &str, src: &str) -> Vec<(String, String)> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    out.diagnostics
        .iter()
        .map(|d| (d.code.clone(), d.message.clone()))
        .collect()
}

#[test]
fn for_post_expression_reads_body_initialized_variable() {
    let src = "\
int ident_like(int n) {
    int next;
    for (int i = 0; i < n; i = next) {
        next = i + 1;
    }
    return 0;
}
int continue_like(int n) {
    int next;
    for (int i = 0; i < n; i = next) {
        next = i + 1;
        if (next > n)
            continue;
    }
    return 0;
}
int main(void) { return ident_like(3) + continue_like(3); }
";
    let diags = check_src("for-post-init", src);
    assert!(
        diags.is_empty(),
        "for post-expression must see variables initialized by the body or a continue path: {diags:?}"
    );
}

#[test]
fn for_post_expression_still_reports_uninitialized_continue_path() {
    let src = "\
int bad(int n) {
    int next;
    for (int i = 0; i < n; i = next) {
        if (i & 1)
            continue;
        next = i + 1;
    }
    return 0;
}
int main(void) { return bad(3); }
";
    let diags = check_src("for-post-bad", src);
    assert!(
        diags.iter().any(|(code, _)| code == "E-CHECK-UNINIT-READ"),
        "a continue path that skips the initialization must still report E-CHECK-UNINIT-READ: {diags:?}"
    );
}
