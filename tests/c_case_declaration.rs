//! r17 card 10: a declaration inside a non-braced switch case (and after a
//! statement in that case) is accepted like clang, including a decl attribute
//! between the base type and `*` (keyboard.c `char __free(kfree) *kbs`).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"static int capable(int c) { return c == 26; }
static char *strndup_user(const char *s, long n) { (void)s; (void)n; static char buf[8]; return buf; }
static void release(void *p) { (void)p; }
int f(int perm, const char *s)
{
	switch (perm) {
	case 1:
		if (!perm || !capable(26))
			return -1;
		char __attribute__((__cleanup__(release))) *kbs = strndup_user(s, 8);
		if (!kbs)
			return -2;
		return 0;
	}
	return 1;
}
int main(void) { return f(1, "x") == 0 ? 0 : 1; }
"#;

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

#[test]
fn case_declaration_check_is_clean() {
    let p = TempProject::new("r17-case-decl-check");
    p.write("main.c", PROGRAM);
    let res = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = res
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(res.ok, "check must accept the TU, got: {msgs:?}");
}

#[test]
fn case_declaration_runs_in_the_vm() {
    let p = TempProject::new("r17-case-decl-vm");
    p.write("main.c", PROGRAM);
    let outcome = Session::new().build(&manifest_in(&p)).expect("must build");
    let CompiledProgram::V2(v) = &outcome.program else {
        panic!("expected a V2 program");
    };
    let exec = execute_v2_with_output(v, RunLimitsV2::default()).expect("VM must run");
    let ret = match exec.values.first() {
        Some(VmValue::Int { bits, .. }) => *bits as i64 as i32,
        _ => -1,
    };
    assert_eq!(ret, 0, "VM return marks a failed switch-case declaration");
}
