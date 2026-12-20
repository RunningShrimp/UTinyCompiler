//! r15 card 4: a forward `goto` carries its definite-assignment state to the
//! label, merged with the label's fall-through path when one exists. The
//! kernel error paths (`goto out;` from several branches, then `return ret;`
//! after the label) were flagged as "may be uninitialized" because gotos
//! dropped their init-state snapshots.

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

/// r16 card 13: a plain label directly before a `case` label inside a switch
/// (arch/x86/kernel/cpu/bugs.c ibpb_on_vmexit:) targets the case body.
#[test]
fn label_directly_before_case_is_accepted() {
    let src = "\
int pick(int x) {
    switch (x) {
    case 1:
        goto fallback;
fallback:
    case 2:
        return 2;
    default:
        return 0;
    }
}
int main(void) { return pick(2) - 2; }
";
    let (ok, diags) = check_diags("label-before-case", src);
    assert!(ok, "label before case label must be accepted: {diags:?}");
}

#[test]
fn goto_path_initialization_reaches_error_label() {
    let src = "\
int one(int c) {
    int ret;
    if (c) {
        ret = 1;
        goto out;
    }
    return 3;
out:
    return ret;
}
int two(int a, int b) {
    int ret;
    if (a) {
        ret = 1;
        goto done;
    }
    if (b) {
        ret = 2;
        goto done;
    }
    return 4;
done:
    return ret;
}
int main(void) { return one(1) + two(0, 1); }
";
    let (ok, diags) = check_diags("goto-init-ok", src);
    assert!(
        ok,
        "goto paths initializing ret must satisfy the label: {diags:?}"
    );
}

#[test]
fn goto_path_with_uninitialized_variable_still_reports() {
    let src = "\
int bad(int a) {
    int ret;
    if (a)
        goto done;
    ret = 1;
done:
    return ret;
}
int main(void) { return bad(1); }
";
    let (ok, diags) = check_diags("goto-init-bad", src);
    assert!(!ok, "the uninitialized goto path must be diagnosed");
    assert!(
        diags.iter().any(|(code, _)| code == "E-CHECK-UNINIT-READ"),
        "expected E-CHECK-UNINIT-READ, got: {diags:?}"
    );
}
