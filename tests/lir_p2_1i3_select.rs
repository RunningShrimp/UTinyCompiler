//! Phase 2 P2-1i3 red/green tests: the IR v2 select instruction lowers onto
//! one LIR select over channel handles.
//!
//! Strict TDD (AGENTS.md R2): before this unit a Go program using a select
//! stopped at `E-LIR-UNSUPPORTED-INST SelectAt`; it must lower now, and every
//! lowered function must pass `verify_lir_ssa`. The test LIR interpreter does
//! not model channels, so these tests assert the lowered shape only.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{LirFunction, LirInst, LirSelectCase, lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21i3-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21i3\n\ngo 1.21\n");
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

/// Every lowered select: its cases, whether it has a default, and its site id.
fn selects(funcs: &[LirFunction]) -> Vec<(Vec<LirSelectCase>, bool, u32)> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Select {
                cases,
                has_default,
                site_id,
                ..
            } => Some((cases.clone(), *has_default, *site_id)),
            _ => None,
        })
        .collect()
}

// P2-1i3-01: a receive select with a default used to stop at
// `E-LIR-UNSUPPORTED-INST SelectAt`. It lowers to one select whose receive
// case carries the address of the frame local that holds the value.
#[test]
fn test_lir_p2_1i3_01_go_recv_select_with_default_lowers() {
    let p = TempProject::new("recv-default");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tch := make(chan int, 1)\n\tselect {\n\tcase v := <-ch:\n\t\t_ = v\n\tdefault:\n\t\t_ = 0\n\t}\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let all = selects(&funcs);
    assert_eq!(all.len(), 1, "expected one select, got {all:?}");
    let (cases, has_default, _) = &all[0];
    assert_eq!(cases.len(), 1, "expected one case, got {cases:?}");
    assert!(*has_default, "the default clause must be recorded");
    assert!(
        matches!(
            &cases[0],
            LirSelectCase::Recv {
                dst: Some(_),
                value_ty: utiny_lir::LirType::I64,
                ..
            }
        ),
        "expected a receive case with a destination local of type I64, got {cases:?}"
    );
}

// P2-1i3-02: a send case and a receive case stay in clause order, and a select
// without a default reports no default.
#[test]
fn test_lir_p2_1i3_02_go_send_recv_select_lowers() {
    let p = TempProject::new("send-recv");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tch1 := make(chan int, 1)\n\tch2 := make(chan int, 1)\n\tselect {\n\tcase ch1 <- 1:\n\t\t_ = 0\n\tcase v := <-ch2:\n\t\t_ = v\n\t}\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let all = selects(&funcs);
    assert_eq!(all.len(), 1, "expected one select, got {all:?}");
    let (cases, has_default, _) = &all[0];
    assert_eq!(cases.len(), 2, "expected two cases, got {cases:?}");
    assert!(!*has_default, "this select has no default clause");
    assert!(
        matches!(
            &cases[0],
            LirSelectCase::Send {
                value_ty: utiny_lir::LirType::I64,
                ..
            }
        ),
        "expected the send case first, got {cases:?}"
    );
    assert!(
        matches!(&cases[1], LirSelectCase::Recv { .. }),
        "expected the receive case second, got {cases:?}"
    );
}
