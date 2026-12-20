//! r15 card 1: a file-scope object is in scope in its own initializer
//! (C11 6.2.1p7), so `LIST_HEAD(name)` expands to
//! `struct list_head name = { &(name), &(name) };` and `DEFINE_SPINLOCK`,
//! `DEFINE_SRCU`, `DECLARE_WORK` and friends must resolve `name` while the
//! synthetic module initializer is lowered.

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
fn file_scope_list_head_self_referential_initializer() {
    let src = "\
struct list_head { struct list_head *next; struct list_head *prev; };
#define LIST_HEAD_INIT(name) { &(name), &(name) }
#define LIST_HEAD(name) struct list_head name = LIST_HEAD_INIT(name)
LIST_HEAD(bdi_list);
static LIST_HEAD(static_list);
static int is_self(const struct list_head *l) {
    return l->next == l && l->prev == l;
}
int main(void) {
    return is_self(&bdi_list) && is_self(&static_list) ? 0 : 1;
}
";
    check_clean("global-self-list-head", src);
}

#[test]
fn file_scope_designated_self_pointer_initializer() {
    let src = "\
struct node { int value; struct node *self; };
struct node global_node = { .value = 7, .self = &global_node };
static struct node static_node = { .value = 9, .self = &static_node };
int main(void) {
    return global_node.self == &global_node && static_node.self == &static_node ? 0 : 1;
}
";
    check_clean("global-self-node", src);
}
