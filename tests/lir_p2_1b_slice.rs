//! Phase 2 P2-1b red/green tests: the IR v2 slice family lowers onto the LIR
//! slice handle.
//!
//! Strict TDD (AGENTS.md R2): these tests failed with
//! `E-LIR-UNSUPPORTED-INST SliceMakeAt` before the slice family existed and must
//! pass after. Every lowered function is checked by `verify_lir_ssa`, and the
//! lowered `LirInst::Slice` ops must cover make/len/get/append/sub.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{LirInst, LirSliceOp, lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21b-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21b\n\ngo 1.21\n");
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

fn slice_ops(funcs: &[utiny_lir::LirFunction]) -> Vec<&LirSliceOp> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Slice { op, .. } => Some(op),
            _ => None,
        })
        .collect()
}

// P2-1b-01: building a slice, reading its length and indexing it lower to the
// LIR slice handle, and every result is typed Slice/I64/element.
#[test]
fn test_lir_p2_1b_01_go_slice_make_len_get_lower() {
    let p = TempProject::new("make-len-get");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\ts := []int{1, 2, 3}\n\t_ = len(s)\n\t_ = s[1]\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = slice_ops(&funcs);
    assert!(
        ops.iter().any(|op| matches!(op, LirSliceOp::Make { .. })),
        "expected a slice make, got {ops:?}"
    );
    assert!(
        ops.iter().any(|op| matches!(op, LirSliceOp::Len)),
        "expected a slice len, got {ops:?}"
    );
    assert!(
        ops.iter().any(|op| matches!(op, LirSliceOp::Get { .. })),
        "expected a slice get, got {ops:?}"
    );
}

// P2-1b-02: sub-slicing, append and copy lower to their own ops.
#[test]
fn test_lir_p2_1b_02_go_slice_sub_append_copy_lower() {
    let p = TempProject::new("sub-append-copy");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\ts := []int{1, 2, 3}\n\tt := s[1:]\n\tt = append(t, 4)\n\td := []int{9, 9, 9}\n\t_ = copy(d, t)\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = slice_ops(&funcs);
    for (name, found) in [
        (
            "sub",
            ops.iter().any(|op| matches!(op, LirSliceOp::Sub { .. })),
        ),
        (
            "append",
            ops.iter().any(|op| matches!(op, LirSliceOp::Append { .. })),
        ),
        ("copy", ops.iter().any(|op| matches!(op, LirSliceOp::Copy))),
    ] {
        assert!(found, "expected a slice {name}, got {ops:?}");
    }
}
fn build_manifest(
    p: &TempProject,
    profile: &str,
    filename: &str,
    source: &str,
    stdlib: bool,
) -> BuildOutcome {
    p.write(filename, source);
    let manifest = if stdlib {
        format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{filename}\"],\"stdlib\":true}}"
        )
    } else {
        format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"{filename}\"]}}"
        )
    };
    p.write("project.json", &manifest);
    // The frontend crates register the non-core descriptors (cpp20, py3,
    // rust2024, minilang); the manifest loader needs them before parsing.
    let _ = utiny_compiler::FrontendRegistry::builtin();
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new()
        .build(&input)
        .expect("frontend build must succeed")
}

// P2-1b-03: the same Go slice program lowers for every Go v2 profile, not just
// the go.mod-discovered go1/0.3.
#[test]
fn test_lir_p2_1b_03_go_slice_lowers_for_every_go_profile() {
    let source = "package main\n\nfunc main() {\n\ts := []int{1, 2, 3}\n\t_ = s\n}\n";
    for (profile, stdlib) in [("go1/0.2", false), ("go1/0.3", true), ("go1.27/0.4", true)] {
        let p = TempProject::new(&format!("profile-{}", profile.replace('/', "-")));
        let outcome = build_manifest(&p, profile, "main.go", source, stdlib);
        let funcs = lower_verified(&outcome);
        let ops = slice_ops(&funcs);
        assert!(
            ops.iter().any(|op| matches!(op, LirSliceOp::Make { .. }))
                && ops.iter().any(|op| matches!(op, LirSliceOp::Set { .. })),
            "{profile} must lower the slice make/set, got {ops:?}"
        );
    }
}

// P2-1b-05: a nil slice lowers to a zero-length slice descriptor, so a
// slice-typed ConstNull never becomes a bare Ptr register.
#[test]
fn test_lir_p2_1b_05_go_nil_slice_lowers() {
    let p = TempProject::new("nil-slice");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\tvar s []int = nil\n\t_ = len(s)\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = slice_ops(&funcs);
    assert!(
        ops.iter().any(|op| matches!(op, LirSliceOp::Make { .. }))
            && ops.iter().any(|op| matches!(op, LirSliceOp::Len)),
        "a nil slice must lower to a zero-length make plus len, got {ops:?}"
    );
}

// P2-1b-04: a C++20 std::vector<int> literal lowers through the slice family.
// It still fails on MakeClosure (the vector's RAII destructor), which is a
// P2.2 frontend-lowering gap, not a slice-family gap.
#[test]
#[ignore = "cpp20 std::vector also needs MakeClosure lowering (P2.2)"]
fn test_lir_p2_1b_04_cpp20_vector_lowers() {
    let p = TempProject::new("cpp20-vector");
    let source = "#include <vector>\n\nint main() {\n    std::vector<int> v{1, 2, 3};\n    return v[0];\n}\n";
    let outcome = build_manifest(&p, "cpp20/0.1", "main.cpp", source, true);
    let funcs = lower_verified(&outcome);
    let ops = slice_ops(&funcs);
    assert!(
        ops.iter().any(|op| matches!(op, LirSliceOp::Make { .. })),
        "cpp20 std::vector must lower a slice make, got {ops:?}"
    );
}
