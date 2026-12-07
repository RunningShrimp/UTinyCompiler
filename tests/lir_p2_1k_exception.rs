//! Phase 2 P2-1k red/green tests: the IR v2 exception family lowers onto
//! LIR exception instructions.
//!
//! Strict TDD (AGENTS.md R2): before this unit a py3 program stopped at
//! E-LIR-UNSUPPORTED-INST "instruction ThrowAt is not yet lowerable to LIR"
//! because the injected Python runtime defines __ut_throw with a ThrowAt, and
//! a user try/except stops at TryPush.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{PY3_PROFILE, TARGET_VM64_V2};
use utiny_lir::lower::lower_program_to_lir;
use utiny_lir::{LirExceptionOp, LirFunction, LirInst, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-lir-p21k-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent");
        }
        fs::write(path, contents).expect("write project file");
    }

    fn build(&self) -> BuildOutcome {
        let session = Session::new();
        let input = ProjectInput::from_manifest_file(self.0.join("project.json"))
            .expect("project manifest must load");
        session.build(&input).expect("frontend build must succeed")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_py(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("main.py", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{PY3_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"files\":[\"main.py\"],\"stdlib\":true}}"
        ),
    );
    let outcome = p.build();
    (p, outcome)
}

fn lower_verified(outcome: &BuildOutcome) -> Vec<LirFunction> {
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        CompiledProgram::V1(_) => panic!("expected an IR v2 program"),
    };
    let funcs = lower_program_to_lir(verified).expect("program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

fn exception_ops(funcs: &[LirFunction]) -> Vec<LirExceptionOp> {
    funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i {
            LirInst::Exception { op, .. } => Some(*op),
            _ => None,
        })
        .collect()
}

fn count_ops(ops: &[LirExceptionOp], want: fn(&LirExceptionOp) -> bool) -> usize {
    ops.iter().filter(|op| want(op)).count()
}

#[test]
fn test_lir_p2_1k_01_py_runtime_throw_lowers() {
    let (_p, outcome) = build_py("01", "x = 6\nprint(x)\n");
    let funcs = lower_verified(&outcome);
    let ops = exception_ops(&funcs);
    let throws = count_ops(&ops, |op| matches!(op, LirExceptionOp::Throw { .. }));
    assert!(
        throws >= 1,
        "the injected runtime must contribute a Throw, got {:?}",
        ops
    );
}

#[test]
fn test_lir_p2_1k_02_py_try_except_lowers() {
    let (_p, outcome) = build_py("02", "try:\n    x = 1\nexcept:\n    x = 2\nprint(x)\n");
    let funcs = lower_verified(&outcome);
    let ops = exception_ops(&funcs);
    assert!(
        count_ops(&ops, |op| matches!(op, LirExceptionOp::TryPush { .. })) >= 1,
        "a try region must push a handler, got {:?}",
        ops
    );
    assert!(
        count_ops(&ops, |op| matches!(op, LirExceptionOp::TryPop)) >= 1,
        "the body must leave the try region, got {:?}",
        ops
    );
    assert!(
        count_ops(&ops, |op| matches!(op, LirExceptionOp::Catch { .. })) >= 1,
        "the handler must catch a value, got {:?}",
        ops
    );
    assert!(
        count_ops(&ops, |op| matches!(op, LirExceptionOp::Rethrow)) >= 1,
        "an unmatched exception must rethrow, got {:?}",
        ops
    );
}
