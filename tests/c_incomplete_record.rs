//! r15 card 5: an empty record body is a complete GNU record, not an
//! incomplete forward declaration. The kernel defines `struct lock_class_key {}`
//! and other config-conditional empty structs; file-scope objects of those
//! types were rejected with E-TYPE-INCOMPLETE because the check tested
//! `fields.is_empty()` instead of the record's `complete` flag. A struct whose
//! body only holds an anonymous union (`arch_spinlock_t`) is also complete.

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

#[test]
fn empty_struct_definition_has_storage() {
    let src = "\
struct lock_class_key {};
struct empty {};
static struct lock_class_key key;
static struct empty value = {};
int main(void) {
    return (int)sizeof(struct lock_class_key) + (int)sizeof(struct empty);
}
";
    let (ok, diags) = check_diags("empty-struct-complete", src);
    assert!(ok, "empty struct definitions must be complete: {diags:?}");
}

#[test]
fn struct_with_only_anonymous_union_has_storage() {
    let src = "\
typedef struct qspinlock {
    union {
        int val;
        struct { unsigned char locked; unsigned char pending; };
    };
} arch_spinlock_t;
static arch_spinlock_t die_lock = { { .val = 0 } };
int main(void) { return (int)sizeof(arch_spinlock_t) == 4 ? 0 : 1; }
";
    let (ok, diags) = check_diags("anon-union-struct-complete", src);
    assert!(
        ok,
        "a struct whose body holds only an anonymous union is complete: {diags:?}"
    );
}

#[test]
fn real_incomplete_record_is_still_rejected() {
    let src = "\
struct later;
static struct later bad;
int main(void) { return 0; }
";
    let (ok, diags) = check_diags("incomplete-record-still-bad", src);
    assert!(
        !ok,
        "a forward-declared struct without a body has no storage"
    );
    assert!(
        diags.iter().any(|(code, _)| code == "E-TYPE-INCOMPLETE"),
        "expected E-TYPE-INCOMPLETE, got: {diags:?}"
    );
}
