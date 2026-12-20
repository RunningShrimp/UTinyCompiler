//! r15 card 23: a null-initialized local checked in the left side of `&&`
//! must not be reported as dereferenced through null on the right side.
//! mm/modedb.c passes `best = NULL` into `else if (... && best &&
//! mode->refresh > best->refresh)`.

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

#[test]
fn null_pointer_checked_in_logical_and_is_not_dereferenced_through_null() {
    let src = "\
struct vm { unsigned refresh; };
unsigned pick(const struct vm *a, int d)
{
    const struct vm *best = 0;
    if (d > 0)
        best = a;
    else if (d == 0 && best && a->refresh > best->refresh)
        return best->refresh;
    return 0;
}
int main(void) { return pick(0, 1) != 0; }
";
    check_clean("null-guard-and", src);
}

#[test]
fn null_pointer_checked_in_if_is_not_dereferenced_through_null() {
    let src = "\
struct node { int count; };
struct node cell;
int bump(int c)
{
    struct node *node = 0;
    if (c) {
        if (node)
            node->count++;
        node = &cell;
    }
    return 0;
}
int main(void) { return bump(1); }
";
    check_clean("null-guard-if", src);
}
