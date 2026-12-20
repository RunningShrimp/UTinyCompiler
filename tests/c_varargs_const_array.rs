//! r14 card 14: a const-qualified array member reached through a const
//! pointer (`dev->name` on `const struct net_device *dev`, WARN_ONCE in
//! netdevice.h:5744 -> no_printk/_printk) passed as a variadic tail
//! argument must decay to `const char *`, not lose constness. lower_tail_arg
//! used expr_static_ty (which has no const array qualifiers) and
//! tail_operand_ty (decays arrays with default qualifiers), producing
//! `char *` and failing E-TYPE-QUALIFIER-DISCARD.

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
fn const_struct_array_member_as_variadic_tail() {
    let src = "\
static inline int _printk(const char *s, ...) { return 0; }
#define no_printk(fmt, ...) ({ if (0) _printk(fmt, ##__VA_ARGS__); 0; })
#define WARN(condition, format...) \\
    ({ int __ret_warn_on = !!(condition); no_printk(format); __ret_warn_on; })
struct dev { char name[16]; };
static void f(const struct dev *d, int reg) {
    if (0)
        WARN(1, \"%s: x %d\\n\", d->name, reg);
}
int main(void) { return 0; }
";
    check_clean("varargs-const-array", src);
}
