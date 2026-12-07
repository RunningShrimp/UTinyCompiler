//! Phase 2 P2-1i red/green tests: the IR v2 channel family lowers onto the
//! opaque LIR channel handle.
//!
//! Strict TDD (AGENTS.md R2): before this unit a Go program using
//! `make(chan T, n)`, send, receive, len, cap and close stopped at
//! `E-LIR-UNSUPPORTED-INST`; it must lower now, and every lowered function
//! must pass `verify_lir_ssa`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{LirChanOp, LirFunction, LirInst, lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21i-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21i\n\ngo 1.21\n");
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

fn chan_ops(funcs: &[LirFunction]) -> Vec<LirChanOp> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Chan { op, .. } => Some(*op),
            _ => None,
        })
        .collect()
}

// P2-1i-01: make, send, unchecked receive, len, cap and close used to stop at
// `E-LIR-UNSUPPORTED-INST ChanMakeAt`. They lower to opaque channel ops.
#[test]
fn test_lir_p2_1i_01_go_chan_ops_lower() {
    let p = TempProject::new("chan-ops");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tch := make(chan int, 2)\n\tch <- 1\n\tch <- 2\n\tv := <-ch\n\t_ = v\n\t_ = len(ch)\n\t_ = cap(ch)\n\tclose(ch)\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = chan_ops(&funcs);
    for (name, found) in [
        (
            "make",
            ops.iter().any(|op| matches!(op, LirChanOp::Make { .. })),
        ),
        (
            "send",
            ops.iter().any(|op| matches!(op, LirChanOp::Send { .. })),
        ),
        (
            "recv",
            ops.iter().any(|op| matches!(op, LirChanOp::Recv { .. })),
        ),
        ("len", ops.iter().any(|op| matches!(op, LirChanOp::Len))),
        ("cap", ops.iter().any(|op| matches!(op, LirChanOp::Cap))),
        ("close", ops.iter().any(|op| matches!(op, LirChanOp::Close))),
    ] {
        assert!(found, "expected a chan {name}, got {ops:?}");
    }
}

// P2-1i-02: a two-value receive (`v, ok := <-ch`) lowers to a receive and a
// neighbouring `RecvOk` peek; LIR has one definition per instruction.
#[test]
fn test_lir_p2_1i_02_go_checked_recv_lowers() {
    let p = TempProject::new("checked-recv");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tch := make(chan int, 1)\n\tch <- 7\n\tclose(ch)\n\tv, ok := <-ch\n\t_ = v\n\t_ = ok\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = chan_ops(&funcs);
    let recv = ops
        .iter()
        .position(|op| matches!(op, LirChanOp::Recv { .. }));
    let recv_ok = ops
        .iter()
        .position(|op| matches!(op, LirChanOp::RecvOk { .. }));
    assert!(recv.is_some(), "expected a chan recv, got {ops:?}");
    assert!(
        recv_ok.is_some(),
        "expected a chan RecvOk peek, got {ops:?}"
    );
    assert!(
        recv_ok < recv,
        "RecvOk must be emitted before Recv so the peek sees the pre-receive state; got {ops:?}"
    );
}
