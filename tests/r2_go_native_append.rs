//! R2-05 red test (decision 27 stopgap follow-up): Go `append` on the native
//! backend must follow Go copy-on-grow. The VM allocates a fresh backing array
//! when len >= cap (step_slice.rs), but the native emitter reallocs the shared
//! backing in place, so a second append through a stale header either traps
//! ("pointer being freed was not allocated") or silently clobbers the first
//! appended value. Strict TDD: the aliasing case must FAIL on native before the
//! emitter matches the VM and PASS after.

mod common;

use common::lir_testkit::TempProject;
use common::native_testkit::{LLVM_IR_BACKEND, expect_run, native_for};
use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

const GO_MANIFEST: &str = "{\"language_profile\":\"go1/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.go\"],\"stdlib\":true}";

fn vm_stdout(tag: &str, src: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write("project.json", GO_MANIFEST);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let outcome: BuildOutcome = Session::new()
        .build(&input)
        .expect("go1 VM build must succeed");
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    String::from_utf8(exec.stdout).expect("VM stdout must be utf-8")
}

fn native_stdout(tag: &str, src: &str) -> String {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write("project.json", GO_MANIFEST);
    let run = expect_run(native_for(&p, LLVM_IR_BACKEND, 0, true, tag), tag);
    assert_eq!(run.exit_code, 0, "native run must not trap: {}", run.stderr);
    String::from_utf8(run.stdout).expect("native stdout must be utf-8")
}

const GROW_SRC: &str = r#"package main

import "fmt"

func main() {
	xs := []int{}
	for i := 0; i < 6; i++ {
		xs = append(xs, i*i)
	}
	fmt.Println(xs[0], xs[5], len(xs))
	fmt.Println(xs[1], xs[4])
}
"#;

/// Single live header: every append reassigns xs, so growth parity is the
/// baseline that already holds.
#[test]
fn go_append_growth_matches_vm_on_native_backend() {
    let vm = vm_stdout("r205-vm-grow", GROW_SRC);
    assert_eq!(vm, "0 25 6\n1 16\n");
    assert_eq!(native_stdout("r205-grow", GROW_SRC), vm);
}

const ALIAS_SRC: &str = r#"package main

import "fmt"

func main() {
	a := []int{1, 2}
	// len(a) == cap(a): both appends must allocate a fresh backing array;
	// a must keep [1 2] and b/c must stay independent ([1 2 3] / [1 2 4]).
	b := append(a, 3)
	c := append(a, 4)
	fmt.Println(a[0], a[1], b[2], c[2])
	fmt.Println(len(b), len(c))
}
"#;

/// Two live headers over one exhausted backing: the native emitter must copy
/// on grow like the VM instead of reallocating the shared backing.
#[test]
fn go_append_copy_on_grow_matches_vm_on_native_backend() {
    let vm = vm_stdout("r205-vm-alias", ALIAS_SRC);
    assert_eq!(vm, "1 2 3 4\n3 3\n", "VM oracle must copy on grow");
    assert_eq!(native_stdout("r205-alias", ALIAS_SRC), vm);
}
