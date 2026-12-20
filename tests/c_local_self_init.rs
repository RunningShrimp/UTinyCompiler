//! r14 card 6: C11 6.2.1p7 puts a declarator in scope from the end of its
//! own declarator, so an evaluated self-reference in its initializer (the
//! kernel's `LIST_HEAD(sync_list)` expands to
//! `struct list_head sync_list = { &(sync_list), &(sync_list) };`) must
//! resolve to the local being declared, not fail with "unknown local".

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;
use common::native_testkit::{C11_BACKEND, expect_run, native_for};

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

fn native_exit(tag: &str, src: &str) -> i32 {
    let p = TempProject::new(tag);
    manifest_in(&p);
    p.write("main.c", src);
    let run = expect_run(native_for(&p, C11_BACKEND, 0, false, tag), tag);
    assert_eq!(
        run.stderr, "",
        "{tag}: emitted C must compile and run cleanly"
    );
    run.exit_code
}

#[test]
fn local_list_head_self_referential_initializer() {
    let src = "\
struct list_head { struct list_head *next; struct list_head *prev; };
#define LIST_HEAD_INIT(name) { &(name), &(name) }
#define LIST_HEAD(name) struct list_head name = LIST_HEAD_INIT(name)
static int is_self(const struct list_head *l) {
    return l->next == l && l->prev == l;
}
int main(void) {
    LIST_HEAD(sync_list);
    if (!is_self(&sync_list)) return 1;
    return 0;
}
";
    check_clean("self-init-list-head", src);
    assert_eq!(native_exit("self-init-list-head", src), 0);
}

#[test]
fn local_self_sizeof_and_self_pointer_initializer() {
    let src = "\
struct node { int value; struct node *self; };
static int use(void) {
    int n = (int)sizeof(n);
    struct node v = { .value = (int)sizeof(v), .self = &v };
    if (v.self != &v) return -1;
    return n + v.value;
}
int main(void) {
    if (use() != 20) return 1;
    return 0;
}
";
    check_clean("self-init-misc", src);
    assert_eq!(native_exit("self-init-misc", src), 0);
}
