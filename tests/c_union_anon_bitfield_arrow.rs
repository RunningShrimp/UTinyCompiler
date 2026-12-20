//! r17 card 3: kernel performance-event unions declare anonymous structs of
//! bit-fields (`union perf_mem_data_src { __u64 val; struct { __u64 mem_op:5,
//! mem_lvl:14; }; };`). Reading or assigning `ptr->mem_op` through a union
//! pointer must take the bit-field read/write path instead of taking the
//! address of a bit-field.

mod common;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2_with_output};
use utiny_compiler::{CompiledProgram, ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

const PROGRAM: &str = r#"union perf_mem_data_src {
	unsigned long long val;
	struct {
		unsigned long long mem_op : 5;
		unsigned long long mem_lvl : 14;
	};
};
int f(union perf_mem_data_src *data_src)
{
	data_src->val = 0;
	data_src->mem_op = 2;
	data_src->mem_lvl = 3;
	if (data_src->mem_op != 2)
		return 1;
	if (data_src->mem_lvl != 3)
		return 2;
	if (data_src->val != (2ULL | (3ULL << 5)))
		return 3;
	return 0;
}
int main(void)
{
	union perf_mem_data_src d;
	return f(&d);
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
fn union_anon_bitfield_arrow_check_is_clean() {
    let p = TempProject::new("r17-union-bf-check");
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
fn union_anon_bitfield_arrow_runs_in_the_vm() {
    let p = TempProject::new("r17-union-bf-vm");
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
        "VM return marks the first wrong union bit-field operation"
    );
}
