//! r18 card 53: repeated bit-mask and comparison conditions guard locals
//! initialized on one side of an earlier `if`.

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
    assert!(
        !out.ok
            && out
                .diagnostics
                .iter()
                .any(|d| d.code == "E-CHECK-UNINIT-READ"),
        "{tag}: check must reject the TU with E-CHECK-UNINIT-READ, got {:?}",
        out.diagnostics
            .iter()
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect::<Vec<_>>()
    );
}

#[test]
fn repeated_bitmask_condition_guards_initialized_local() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 7;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-same", src);
}

#[test]
fn commutative_bitmask_condition_reuses_guard() {
    let src = r#"
int f(int flags) {
    int y;
    if (4 & flags) y = 7;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-commutative", src);
}

#[test]
fn different_bitmask_does_not_guard_initialized_local() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 7;
    if (flags & 8) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-different-mask", src);
}

#[test]
fn direct_write_between_bitmask_conditions_invalidates_guard() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 7;
    flags = 0;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-direct-write", src);
}

#[test]
fn compound_write_between_bitmask_conditions_invalidates_guard() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 7;
    flags += 1;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-compound-write", src);
}

#[test]
fn address_escape_between_bitmask_conditions_invalidates_guard() {
    let src = r#"
static void touch(int *p) { *p = 0; }
int f(int flags) {
    int y;
    if (flags & 4) y = 7;
    touch(&flags);
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-address-escape", src);
}

#[test]
fn repeated_arrow_field_bitmask_condition_guards_initialized_local() {
    let src = r#"
struct C { int ki_flags; int other; };
int f(struct C *iocb) {
    int y;
    if (iocb->ki_flags & 4) y = 1;
    if (iocb->ki_flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("field-bitmask-same", src);
}

#[test]
fn direct_field_write_between_bitmask_conditions_invalidates_guard() {
    let src = r#"
struct C { int ki_flags; int other; };
int f(struct C *iocb) {
    int y;
    if (iocb->ki_flags & 4) y = 1;
    iocb->ki_flags = 0;
    if (iocb->ki_flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("field-bitmask-direct-write", src);
}

#[test]
fn alias_write_between_bitmask_conditions_invalidates_guard() {
    let src = r#"
struct C { int ki_flags; int other; };
int f(struct C *iocb) {
    int y;
    int *q;
    if (iocb->ki_flags & 4) y = 1;
    q = &iocb->ki_flags;
    *q = 0;
    if (iocb->ki_flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("field-bitmask-alias-write", src);
}

#[test]
fn unrelated_field_write_preserves_bitmask_guard() {
    let src = r#"
struct C { int ki_flags; int other; };
int f(struct C *iocb) {
    int y;
    if (iocb->ki_flags & 4) y = 1;
    iocb->other = 1;
    if (iocb->ki_flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("field-bitmask-unrelated-write", src);
}

#[test]
fn negated_bitmask_polarity_matches_else_initialized_local() {
    let src = r#"
int f(int flags) {
    int y;
    if (!(flags & 4)) { } else y = 1;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-negated-else", src);
}

#[test]
fn negated_bitmask_condition_matches_else_initialized_local() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) { } else y = 1;
    if (!(flags & 4)) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-else-negated", src);
}

#[test]
fn opposite_bitmask_polarity_does_not_guard() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 1;
    if (!(flags & 4)) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-opposite-polarity", src);
}

#[test]
fn both_bitmask_branches_initialize_local() {
    let src = r#"
int f(int flags) {
    int y;
    if (flags & 4) y = 1; else y = 2;
    if (flags & 4) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-both-branches", src);
}

#[test]
fn second_different_bitmask_does_not_reuse_first_guard() {
    let src = r#"
int f(int flags) {
    int z;
    if (flags & 4) z = 1;
    if (flags & 8) return z;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("bitmask-second-different", src);
}

#[test]
fn repeated_comparison_condition_guards_initialized_local() {
    let src = r#"
int f(int v) {
    int y;
    if (v == 1) y = 3;
    if (v == 1) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("compare-eq-same", src);
}

#[test]
fn commutative_comparison_condition_reuses_guard() {
    let src = r#"
int f(int v) {
    int y;
    if (v < 5) y = 1;
    if (5 > v) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("compare-ordered-commutative", src);
}

#[test]
fn write_between_comparison_conditions_invalidates_guard() {
    let src = r#"
int f(int v) {
    int y;
    if (v == 1) y = 3;
    v = 2;
    if (v == 1) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("compare-eq-write", src);
}

#[test]
fn ne_comparison_does_not_match_eq_guard() {
    let src = r#"
int f(int v) {
    int y;
    if (v == 1) y = 3;
    if (v != 1) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("compare-ne-mismatch", src);
}

#[test]
fn call_comparison_condition_is_not_keyed() {
    let src = r#"
static int get(void) { return 1; }
int f(void) {
    int y;
    if (get() == 1) y = 1;
    if (get() == 1) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_has_uninit("compare-call-not-keyed", src);
}

#[test]
fn repeated_bitmask_comparison_condition_guards_initialized_local() {
    let src = r#"
int f(int flags) {
    int y;
    if ((flags & 4) != 0) y = 1;
    if ((flags & 4) != 0) return y;
    return 0;
}
int main(void) { return 0; }
"#;
    check_clean("bitmask-compare-same", src);
}
