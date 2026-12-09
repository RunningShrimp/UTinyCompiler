//! Phase 2 P2-1d red/green tests: the IR v2 `FieldPtr` pointer-to-field
//! instruction lowers onto LIR pointer arithmetic.
//!
//! Strict TDD (AGENTS.md R2): before this unit the aggregate-chain Go program
//! failed with `E-LIR-UNSUPPORTED-INST FieldPtr` (docs/acceptance/evidence/
//! p2.1b-go-slice-probe.md); it must lower now, and every lowered function must
//! pass `verify_lir_ssa`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21d-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21d\n\ngo 1.21\n");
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

// P2-1d-01: writing a struct field through a struct pointer (`q.X = 7`) and
// reading another field through the same pointer (`q.Y`) used to fail at
// FieldPtr. Both now lower to pointer arithmetic plus load/store.
#[test]
fn test_lir_p2_1d_01_go_struct_pointer_field_lowers() {
    let p = TempProject::new("field-ptr");
    let outcome = build_go(
        &p,
        "package main\n\ntype Point struct {\n\tX int\n\tY int\n}\n\nfunc main() {\n\tp := Point{X: 5, Y: 6}\n\tq := &p\n\tq.X = 7\n\t_ = q.Y\n}\n",
    );
    let funcs = lower_verified(&outcome);
    assert!(
        funcs.iter().any(|f| f.name == "main"),
        "expected a lowered main, got {:?}",
        funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
}

// P2-1d-02: the aggregate-chain program from the P2.1b probe (struct field
// projection, FieldPtr chains and a fixed array) lowers as one program and
// every function verifies.
#[test]
fn test_lir_p2_1d_02_go_aggregate_chain_lowers() {
    let p = TempProject::new("aggregate-chain");
    let outcome = build_go(
        &p,
        "package main\n\ntype Point struct { X int; Y int }\ntype Box struct { P Point; N int }\n\nfunc structFields() int {\n\tp := Point{X: 1, Y: 2}\n\tp.X = p.X + 10\n\tb := Box{P: p, N: 3}\n\tb.P.Y = b.P.Y + 4\n\treturn b.P.X + b.P.Y + b.N\n}\n\nfunc fieldPtrs() int {\n\tp := Point{X: 5, Y: 6}\n\tq := &p\n\tq.X = 7\n\treturn p.X + q.Y\n}\n\nfunc arrayAggregate() int {\n\tvar a [3]int\n\ta[0] = 1\n\ta[1] = a[0] + 1\n\treturn a[0] + a[1] + a[2]\n}\n\nfunc main() {\n\tt := 0\n\tif t == 1 { t = structFields() }\n\tif t == 2 { t = fieldPtrs() }\n\tif t == 3 { t = arrayAggregate() }\n\t_ = t\n}\n",
    );
    let funcs = lower_verified(&outcome);
    // Name note (superseded by P3.2d): go1/0.3 now compiles through ModularV2,
    // so the linker prefixes module-local symbols (__m0_fieldPtrs) while the
    // entry fn keeps its plain "main" symbol; the lowered function is the same
    // aggregate-chain body as before.
    assert!(
        funcs.iter().any(|f| f.name.ends_with("fieldPtrs")),
        "expected a lowered fieldPtrs, got {:?}",
        funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
}
