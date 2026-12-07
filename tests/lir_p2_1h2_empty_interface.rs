//! Phase 2 P2-1h2 red/green tests: wrapping a value whose type implements no
//! registered interface into the empty interface (`any`) lowers.
//!
//! Strict TDD (AGENTS.md R2): before this unit `var a any = 7` stopped at
//! E-IR-ITABLE "the concrete type implements no interface registered in this
//! program" because the interface lowering demanded a non-empty method set.
//! An empty method set is correct for `any`: the handle still carries the
//! concrete type id, so a later type assertion to the concrete type works.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{GO1_V3_PROFILE, TARGET_VM64_V2};
use utiny_lir::lower::lower_program_to_lir;
use utiny_lir::{LirFunction, LirIfaceTarget, LirInst, LirInterfaceOp, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-lir-p21h2-{tag}-{}-{}",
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

fn build_go(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("main.go", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{GO1_V3_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"stdlib\":false,\"modules\":[{{\"id\":\"main\",\"files\":[\"main.go\"]}}]}}"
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

fn interface_ops(funcs: &[LirFunction]) -> Vec<LirInterfaceOp> {
    funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i {
            LirInst::Interface { op, .. } => Some(op.clone()),
            _ => None,
        })
        .collect()
}

fn empty_makes(ops: &[LirInterfaceOp]) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            LirInterfaceOp::Make {
                concrete_ty,
                methods,
            } if methods.is_empty() => Some(*concrete_ty),
            _ => None,
        })
        .collect()
}

fn concrete_asserts(ops: &[LirInterfaceOp]) -> usize {
    ops.iter()
        .filter(|op| {
            matches!(
                op,
                LirInterfaceOp::Assert {
                    target: LirIfaceTarget::Concrete(_),
                    checked: true,
                    ..
                }
            )
        })
        .count()
}

// P2-1h2-01: an int stored into `any` has no interface methods at all. The
// handle must still be built (empty method set) and the assertion back to the
// concrete int type must be visible in the lowered program.
#[test]
fn test_lir_p2_1h2_01_any_int_make_and_concrete_assert_lower() {
    let src = r#"
package main

func main() {
	var a any = 7
	v, ok := a.(int)
	_ = v
	_ = ok
}
"#;
    let (_p, outcome) = build_go("any-int", src);
    let funcs = lower_verified(&outcome);
    let ops = interface_ops(&funcs);
    let makes = empty_makes(&ops);
    assert_eq!(
        makes.len(),
        1,
        "expected exactly one empty-method Make, ops: {ops:?}"
    );
    assert_ne!(makes[0], 0, "the handle must carry the concrete type id");
    assert_eq!(
        concrete_asserts(&ops),
        1,
        "expected one checked assertion to the concrete type, ops: {ops:?}"
    );
}

// P2-1h2-02: the same shape for a string payload, whose type has no methods
// and no registered itable either.
#[test]
fn test_lir_p2_1h2_02_any_string_make_lowers() {
    let src = r#"
package main

func main() {
	var s any = "utiny"
	t, ok := s.(string)
	_ = t
	_ = ok
}
"#;
    let (_p, outcome) = build_go("any-string", src);
    let funcs = lower_verified(&outcome);
    let ops = interface_ops(&funcs);
    assert_eq!(
        empty_makes(&ops).len(),
        1,
        "expected exactly one empty-method Make, ops: {ops:?}"
    );
    assert_eq!(concrete_asserts(&ops), 1, "expected one checked assertion");
}
