//! r15 card 19: a function pointer field typed with an enum tag that is
//! completed after the enclosing struct definition. lib/rhashtable.c and
//! drivers/misc/mei/* declare `enum ... (*fn)(...)` inside a struct before
//! the enum body; lowering the field access after completion produced a
//! fresh IR enum TypeId that no longer matched the struct field's stored
//! type (`E-IR-TYPE: FieldPtr output pointer target does not match field
//! type`).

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
fn enum_completed_after_struct_keeps_funcptr_field_ir_type() {
    let src = "\
struct dev;
struct ops {
    enum state (*get)(struct dev *d);
};
struct dev {
    const struct ops *ops;
};
enum state { OFF = 0, ON = 1 };
static inline enum state dev_state(struct dev *d)
{
    return d->ops->get(d);
}
int main(void) { return 0; }
";
    check_clean("enum-forward-funcptr", src);
}
