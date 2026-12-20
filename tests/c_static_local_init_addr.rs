//! r17 card 4: block-scope static locals must accept constant initializers
//! that take their own address (`DECLARE_WORK`, `register_nmi_handler`,
//! `x86_add_quirk`) or store a function designator (`.func = fn`).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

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
fn static_local_self_address_initializer_is_constant() {
    let src = "\
struct link { struct link *next; struct link *prev; };
struct work { struct link entry; int x; };
int f(void)
{
    static struct work w = { .entry = { &w.entry, &w.entry }, .x = 3 };
    return w.entry.next == &w.entry && w.entry.prev == &w.entry && w.x == 3;
}
int main(void) { return f() ? 0 : 1; }
";
    check_clean("static-self-addr", src);
}

#[test]
fn static_local_function_designator_initializer_is_constant() {
    let src = "\
struct cb { void (*fn)(void); int prio; };
static void handler(void) {}
int f(void)
{
    static struct cb c = { .fn = handler, .prio = 1 };
    return c.fn == handler && c.prio == 1;
}
int main(void) { return f() ? 0 : 1; }
";
    check_clean("static-fn-designator", src);
}

#[test]
fn static_local_self_reference_runs_once_in_the_vm() {
    let p = TempProject::new("static-self-vm");
    p.write(
        "main.c",
        "\
struct link { struct link *next; };
int f(int v)
{
    static struct link l = { &l };
    static int n = 5;
    n += v;
    return (l.next == &l ? 0 : 100) + n;
}
int main(void) { return f(1) == 6 && f(2) == 8 ? 0 : 1; }
",
    );
    let outcome = Session::new().build(&manifest_in(&p)).expect("must build");
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let ret = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(
        ret, 0,
        "VM return marks a failed static-local self-reference"
    );
}
