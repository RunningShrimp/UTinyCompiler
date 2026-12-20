//! r17 card 7: bit-field members of an anonymous struct inside a union
//! accessed through `.` on a union object (arch/x86/events/intel/ds.c
//! `omr.omr_source`, cacheinfo.c `l2.assoc`).

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"union omr_encoding {
	unsigned long long omr_full;
	struct {
		unsigned long long omr_source : 5;
		unsigned long long omr_remote : 1;
	};
};
unsigned long long f(union omr_encoding *op)
{
	union omr_encoding omr;
	omr.omr_full = 0;
	omr.omr_source = 3;
	omr.omr_remote = 1;
	if (op->omr_source != 3)
		return 1;
	if (omr.omr_remote != 1)
		return 2;
	return op->omr_source + omr.omr_source;
}
int main(void)
{
	union omr_encoding o;
	o.omr_full = 0;
	o.omr_source = 3;
	return f(&o) == 6 ? 0 : 1;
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
fn union_dot_bitfield_check_is_clean() {
    let p = TempProject::new("r17-union-dot-check");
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
fn union_dot_bitfield_runs_in_the_vm() {
    let p = TempProject::new("r17-union-dot-vm");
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
        "VM return marks the first wrong dot bit-field operation"
    );
}
