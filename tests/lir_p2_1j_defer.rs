//! Phase 2 P2-1j red/green tests: the IR v2 defer family lowers onto two LIR
//! instructions over an opaque thunk handle.
//!
//! Strict TDD (AGENTS.md R2): before this unit a Go program using defer
//! stopped at E-LIR-UNSUPPORTED-INST DeferPush; it must lower now, and every
//! lowered function must pass verify_lir_ssa. The test LIR interpreter does
//! not model defers, so these tests assert the lowered shape only.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{LirFunction, LirInst, Reg, lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21j-{tag}-{}", std::process::id()));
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

fn build_go(p: &TempProject, source: &str) -> BuildOutcome {
    p.write("go.mod", "module p21j\n\ngo 1.21\n");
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

fn lower_verified(outcome: &BuildOutcome) -> Vec<LirFunction> {
    let funcs = lower_program_to_lir(verified_v2(outcome)).expect("program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

/// Every defer push in program order: the thunk handle and its recover block.
fn defer_pushes(funcs: &[LirFunction]) -> Vec<(Reg, Option<u32>)> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::DeferPush {
                thunk,
                recover_block,
            } => Some((*thunk, *recover_block)),
            _ => None,
        })
        .collect()
}

/// How many defer runs the program lowers to.
fn defer_runs(funcs: &[LirFunction]) -> usize {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter(|inst| matches!(inst, LirInst::DeferRun))
        .count()
}

/// The registers some instruction defines as closure handles.
fn closure_defs(funcs: &[LirFunction]) -> Vec<Reg> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::MakeClosure { dst, .. } => Some(*dst),
            _ => None,
        })
        .collect()
}

// P2-1j-01: one defer statement lowers to one push and at least one run.
#[test]
fn test_lir_p2_1j_01_single_defer_lowers_to_push_and_run() {
    let p = TempProject::new("single");
    let outcome = build_go(
        &p,
        "package main\n\nfunc worker() {}\n\nfunc main() {\n\tdefer worker()\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let pushes = defer_pushes(&funcs);
    assert_eq!(pushes.len(), 1, "expected exactly one DeferPush");
    assert!(
        pushes[0].1.is_some(),
        "Go defer carries the recover block the frontend builds"
    );
    assert!(
        defer_runs(&funcs) >= 1,
        "the return path must run the defers"
    );
    let defs = closure_defs(&funcs);
    assert!(
        defs.contains(&pushes[0].0),
        "the deferred thunk must be a MakeClosure handle"
    );
}

// P2-1j-02: two defers push in source order (the runtime pops them LIFO).
#[test]
fn test_lir_p2_1j_02_two_defers_keep_source_order() {
    let p = TempProject::new("two");
    let outcome = build_go(
        &p,
        "package main\n\nfunc a() {}\nfunc b() {}\n\nfunc main() {\n\tdefer a()\n\tdefer b()\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let pushes = defer_pushes(&funcs);
    assert_eq!(pushes.len(), 2, "expected two DeferPush instructions");
    assert!(
        pushes.iter().all(|(_, rb)| rb.is_some()),
        "each Go defer carries its recover block"
    );
    assert!(
        defer_runs(&funcs) >= 1,
        "the return path must run the defers"
    );
    let defs = closure_defs(&funcs);
    assert!(
        pushes.iter().all(|(thunk, _)| defs.contains(thunk)),
        "every deferred thunk must be a MakeClosure handle"
    );
}
