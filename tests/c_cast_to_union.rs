//! r17 card 8: GNU cast-to-union extension (arch/x86/events/amd/ibs.c:
//! `union ibs_fetch_ctl fetch_ctl = (union ibs_fetch_ctl)config;`).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"union ibs_fetch_ctl {
	unsigned long long val;
	struct {
		unsigned int lo : 16;
		unsigned int hi : 16;
	};
};
static unsigned long long unpack(unsigned long long config)
{
	union ibs_fetch_ctl fetch_ctl = (union ibs_fetch_ctl)config;
	return fetch_ctl.val;
}
int main(void)
{
	unsigned long long x = 0x12345678ULL;
	return unpack(x) == x ? 0 : 1;
}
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
fn cast_to_union_check_is_clean() {
    let p = TempProject::new("r17-cast-union-check");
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
fn cast_to_union_runs_in_the_vm() {
    let p = TempProject::new("r17-cast-union-vm");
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
    assert_eq!(ret, 0, "VM return marks a wrong cast-to-union value");
}
