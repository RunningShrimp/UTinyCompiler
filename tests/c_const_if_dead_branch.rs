//! r15 card 15: a constant-false `if` arm does not contribute runtime init
//! state or break snapshots. The kernel's `scoped_guard()` expands to
//! `for (guard; true; ({ goto out; })) if (0) { out: break; } else BODY`;
//! the unreachable `break` was snapshotted before BODY and made BODY's
//! initialized variables look uninitialized after the loop.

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
fn scoped_guard_constant_false_break_does_not_pollute_init_state() {
    let src = "\
static int f(int c)
{
    int val;
    for (int guard = 0; 1; ({ goto out; }))
        if (0) {
out:
            break;
        } else {
            val = c;
        }
    return val;
}
static int g(int c)
{
    int val;
    for (int guard = 0; 1; ({ goto out; }))
        if (0) {
out:
            break;
        } else
            val = c;
    return val;
}
int main(void) { return f(1) + g(2); }
";
    check_clean("const-if-dead-break", src);
}
