//! r17 card 9: a block-scope variable whose name shadows a typedef must be
//! parsed as an ordinary identifier in expressions (pat/memtype.c:
//! `u8 mtrr_type, uniform; ... mtrr_type = mtrr_type_lookup(...);` where
//! `mtrr_type` is also a typedef name).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"typedef unsigned char u8;
typedef u8 mtrr_type;
static u8 mtrr_type_lookup(int x) { return (u8)(x + 1); }
int f(int start)
{
	u8 mtrr_type, uniform;
	mtrr_type = mtrr_type_lookup(start);
	uniform = 2;
	if (mtrr_type == 4 && uniform == 2)
		return 0;
	return 1;
}
int main(void) { return f(3); }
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
fn local_shadowing_typedef_check_is_clean() {
    let p = TempProject::new("r17-shadow-typedef-check");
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
fn local_shadowing_typedef_runs_in_the_vm() {
    let p = TempProject::new("r17-shadow-typedef-vm");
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
    assert_eq!(
        ret, 0,
        "VM return marks a wrong shadowed typedef variable value"
    );
}
