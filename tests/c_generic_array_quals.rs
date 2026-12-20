//! r15 card 17: `_Generic` array-to-pointer conversion preserves a
//! const-qualified pointer element type. `ATTRIBUTE_GROUPS(name)` in
//! include/linux/sysfs.h selects an association for `const struct attribute
//! *const *` based on `_name_attrs` declared as
//! `static const struct attribute *const _name_attrs[]`; inferring the
//! decayed pointer without the variable's qualifiers selected no arm and
//! reported E-C11-GENERIC-NO-MATCH.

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
fn generic_array_control_keeps_const_pointer_element() {
    let src = "\
struct attribute { int x; };
struct attribute_group {
    const struct attribute **attrs;
};
static const struct attribute *const devlink_attrs[] = { 0 };
#define ATTRIBUTE_GROUPS(name) \
    static const struct attribute_group name##_group = { \
        .attrs = _Generic(name##_attrs, \
                          struct attribute **: name##_attrs, \
                          const struct attribute *const *: (void *)name##_attrs), \
    };
ATTRIBUTE_GROUPS(devlink);
int main(void) { return devlink_group.attrs == 0; }
";
    check_clean("generic-array-quals", src);
}
