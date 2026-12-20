//! r15 card 20: a self-referential union completes its placeholder in place
//! in the IR type table. `union nested_table { union nested_table *table;
//! struct rhash_lock_head *bucket; }` (lib/rhashtable.c) created a
//! placeholder while parsing the field, then replaced it with a fresh
//! TypeId on completion; `n->table` lowering then mismatched the struct
//! field's stored type (`E-IR-TYPE: FieldPtr output pointer target does not
//! match field type`).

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
fn self_referential_union_field_access_uses_completed_type() {
    let src = "\
struct entry { int x; };
union node {
    union node *table;
    struct entry *bucket;
};
static union node *table_of(union node *n) { return n->table; }
static struct entry *bucket_of(union node *n) { return n->bucket; }
int main(void) { return 0; }
";
    check_clean("union-forward-fieldptr", src);
}
