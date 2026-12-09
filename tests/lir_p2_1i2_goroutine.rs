//! Phase 2 P2-1i2 red/green tests: the IR v2 goroutine spawn lowers onto one
//! effect instruction.
//!
//! Strict TDD (AGENTS.md R2): before this unit a Go program using `go f()`
//! stopped at `E-LIR-UNSUPPORTED-INST`; it must lower now, and every lowered
//! function must pass `verify_lir_ssa`. The test LIR interpreter cannot run a
//! second goroutine, so these tests assert the lowering shape only.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{
    LirFunction, LirInst, LirSpawnTarget, lower::lower_program_to_lir, verify_lir_ssa,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21i2-{tag}-{}", std::process::id()));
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
    p.write(
        "go.mod",
        "module p21i2
\ngo 1.21\n",
    );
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

fn spawns(funcs: &[LirFunction]) -> Vec<(LirSpawnTarget, usize)> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Spawn { target, args } => Some((target.clone(), args.len())),
            _ => None,
        })
        .collect()
}

// P2-1i2-01: `go worker()` used to stop at `E-LIR-UNSUPPORTED-INST
// SpawnGoroutineDirect`; it lowers to one direct spawn naming the function.
#[test]
fn test_lir_p2_1i2_01_direct_spawn_lowers() {
    let p = TempProject::new("direct");
    let outcome = build_go(
        &p,
        "package main\n\nfunc worker() {\n}\n\nfunc main() {\n\tgo worker()\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let found = spawns(&funcs);
    assert_eq!(found.len(), 1, "expected exactly one spawn, got {found:?}");
    match &found[0] {
        (LirSpawnTarget::Direct { callee }, argc) => {
            // Superseded by P3.2d: go1/0.3 now compiles under ModularV2, so the
            // linker prefixes module-local symbols with "__m{idx}_" while the
            // entry point keeps its plain name. The callee identity is still
            // carried by the suffix.
            assert!(
                callee.ends_with("worker"),
                "direct spawn names the callee, got {callee}"
            );
            assert_eq!(*argc, 0, "worker takes no arguments");
        }
        other => panic!("expected a direct spawn, got {other:?}"),
    }
}

// P2-1i2-02: `go f(1)` with `f` a closure used to stop at
// `E-LIR-UNSUPPORTED-INST SpawnGoroutineIndirect`; it lowers to one indirect
// spawn that reads the closure handle and passes the argument.
#[test]
fn test_lir_p2_1i2_02_indirect_spawn_lowers() {
    let p = TempProject::new("indirect");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tf := func(x int) {\n\t\t_ = x\n\t}\n\tgo f(1)\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let found = spawns(&funcs);
    assert_eq!(found.len(), 1, "expected exactly one spawn, got {found:?}");
    match &found[0] {
        (LirSpawnTarget::Indirect { is_closure, .. }, argc) => {
            assert!(*is_closure, "a function literal is a closure target");
            assert_eq!(*argc, 1, "the spawn passes the single argument");
        }
        other => panic!("expected an indirect spawn, got {other:?}"),
    }
}
