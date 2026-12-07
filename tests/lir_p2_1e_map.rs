//! Phase 2 P2-1e red/green tests: the IR v2 Go map family lowers onto LIR.
//!
//! Strict TDD (AGENTS.md R2): before this unit a Go program using
//! `make(map[K]V)`, index read/write, `len`, `delete` and `range` stopped at
//! `E-LIR-UNSUPPORTED-INST`; it must lower now, and every lowered function
//! must pass `verify_lir_ssa`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21e-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21e\n\ngo 1.21\n");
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

// P2-1e-01: make, index write, two-value index read, len and delete used to
// stop at MapMake/MapSetAt/MapGetAt. They lower to opaque map instructions.
#[test]
fn test_lir_p2_1e_01_go_map_ops_lower() {
    let p = TempProject::new("map-ops");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tm := make(map[string]int)\n\tm[\"a\"] = 1\n\tm[\"b\"] = 2\n\tv, ok := m[\"a\"]\n\t_ = v\n\t_ = ok\n\t_ = len(m)\n\tdelete(m, \"a\")\n}\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(
        funcs.iter().any(|f| f.name == "main"),
        "expected a lowered main, got {:?}",
        funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
}

// P2-1e-02: ranging over a map emits MapEntriesAt, which pushes a key slice and
// a value slice; both slices and the loop lowers and verifies.
#[test]
fn test_lir_p2_1e_02_go_map_range_lowers() {
    let p = TempProject::new("map-range");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tm := make(map[string]int)\n\tm[\"x\"] = 7\n\ttotal := 0\n\tfor k := range m {\n\t\t_ = k\n\t\ttotal = total + 1\n\t}\n\t_ = total\n}\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(funcs.iter().any(|f| f.name == "main"));
}
