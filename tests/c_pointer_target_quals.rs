//! r15 card 12: `const T *p` qualifies the pointee, not the pointer object.
//! File-scope declarations passed the specifier's `const` into the variable
//! qualifier slot instead of the pointer stars' outer qualifiers, so
//! assigning `panic_later = "init"` / `raw_pci_ops = &ops` failed with
//! E-TYPE-CONST-WRITE and an array of `const T *` decaying to `const T **`
//! failed with E-TYPE-QUALIFIER-DISCARD.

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
fn const_in_pointer_declarations_qualifies_the_pointee() {
    let src = "\
struct attr_group { int x; };
struct device { const struct attr_group **groups; };
static const struct attr_group *common_groups[] = { 0 };
static const struct attr_group *raw_ops;
static const char *panic_later, *panic_param;
static const struct attr_group *const const_ops = 0;
int setup(struct device *dev, const struct attr_group *g)
{
    dev->groups = common_groups;
    raw_ops = g;
    panic_later = \"init\";
    panic_param = 0;
    return const_ops != 0;
}
int local_pointer(const int *p)
{
    const int c = 3;
    const int *q = p;
    q = &c;
    return *q;
}
int main(void) { struct device d; return setup(&d, 0) + local_pointer(0); }
";
    check_clean("pointer-target-quals", src);
}
