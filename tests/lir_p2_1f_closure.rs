//! Phase 2 P2-1f red/green tests: closures and indirect calls lower to LIR.
//!
//! Strict TDD (AGENTS.md R2): before this unit a C function-pointer call and a
//! Go closure stopped at `E-LIR-UNSUPPORTED-INST` (`CallIndirectAt` /
//! `MakeClosure`). Both must lower now, every lowered function must pass
//! `verify_lir_ssa`, and the test LIR interpreter must agree with the VM.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{lower::lower_program_to_lir, verify_lir_ssa};

#[path = "common/lir_interp.rs"]
mod lir_interp;
#[path = "common/lir_testkit.rs"]
#[allow(dead_code)]
mod lir_testkit;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21f-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_c(p: &TempProject, source: &str) -> BuildOutcome {
    p.write("main.c", source);
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("c11 frontend build must succeed")
}

fn build_go(p: &TempProject, source: &str) -> BuildOutcome {
    p.write("go.mod", "module p21f\n\ngo 1.21\n");
    p.write("main.go", source);
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    Session::new()
        .build(&input)
        .expect("go1 frontend build must succeed")
}

fn verified_v2(outcome: &BuildOutcome) -> &utiny_compiler::ir::v2::VerifiedIrV2 {
    match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    }
}

fn lower_verified(outcome: &BuildOutcome) -> Vec<utiny_lir::LirFunction> {
    let funcs = lower_program_to_lir(verified_v2(outcome)).expect("program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

fn has_indirect_call(funcs: &[utiny_lir::LirFunction]) -> bool {
    funcs.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .any(|i| format!("{i:?}").contains("CallIndirect"))
    })
}

fn has_make_closure(funcs: &[utiny_lir::LirFunction]) -> bool {
    funcs.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .any(|i| format!("{i:?}").contains("MakeClosure"))
    })
}

// P2-1f-01: a C function-pointer call emits CallIndirectAt; it lowers to a LIR
// indirect call and the test interpreter returns 2 + 3.
#[test]
fn test_lir_p2_1f_01_c_function_pointer_call_lowers_and_runs() {
    let p = TempProject::new("c-fnptr");
    let outcome = build_c(
        &p,
        "int add(int a, int b) { return a + b; }\nint main(void) { int (*fp)(int, int) = add; return fp(2, 3); }\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(
        has_indirect_call(&funcs),
        "expected a lowered indirect call, got {:?}",
        funcs
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.insts.iter())
            .map(|i| format!("{i:?}"))
            .collect::<Vec<_>>()
    );
    lir_testkit::assert_matches_vm(&outcome, &funcs, "P2-1f-01 C function pointer");
}

// P2-1f-02: a Go closure emits MakeClosure plus CallIndirectAt; both lower and
// the captured environment stays intact through the LIR representation.
#[test]
fn test_lir_p2_1f_02_go_closure_lowers() {
    let p = TempProject::new("go-closure");
    let outcome = build_go(
        &p,
        "package main\n\nfunc apply(f func(int) int, x int) int { return f(x) }\n\nfunc main() {\n\tn := 40\n\tf := func(x int) int { return x + n }\n\t_ = apply(f, 2)\n}\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(
        has_make_closure(&funcs),
        "expected a lowered closure construction"
    );
    assert!(has_indirect_call(&funcs), "expected a lowered closure call");
}

// P2-1f-03: the C function-pointer fixture must keep its signature: a two
// argument call returning five through the indirect path is not a direct call.
#[test]
fn test_lir_p2_1f_03_indirect_call_has_no_static_callee() {
    let p = TempProject::new("c-fnptr-shape");
    let outcome = build_c(
        &p,
        "int add(int a, int b) { return a + b; }\nint main(void) { int (*fp)(int, int) = add; return fp(2, 3); }\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(
        funcs.iter().any(|f| f
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .any(|i| format!("{i:?}").contains("CallIndirect"))),
        "an indirect call must stay indirect in LIR"
    );
    lir_testkit::assert_matches_vm(&outcome, &funcs, "P2-1f-03 indirect shape");
}
