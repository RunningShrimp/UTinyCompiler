//! Phase 2 P2-1c red/green tests: the IR v2 string family lowers onto the
//! LIR string handle.
//!
//! Strict TDD (AGENTS.md R2): before the string family existed these programs
//! failed with `E-LIR-UNSUPPORTED-INST ConstString`. Every lowered function is
//! checked by `verify_lir_ssa`.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_lir::{LirInst, LirStrOp, lower::lower_program_to_lir, verify_lir_ssa};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-lir-p21c-{tag}-{}", std::process::id()));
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
    p.write("go.mod", "module p21c\n\ngo 1.21\n");
    p.write("main.go", source);
    let input = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover go.mod");
    Session::new()
        .build(&input)
        .expect("go1 frontend build must succeed")
}

fn lower_verified(outcome: &BuildOutcome) -> Vec<utiny_lir::LirFunction> {
    let program = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let funcs = lower_program_to_lir(program).expect("program must lower to LIR");
    assert!(!funcs.is_empty(), "lowering produced no functions");
    for f in &funcs {
        verify_lir_ssa(f)
            .unwrap_or_else(|e| panic!("lowered function {} must be valid SSA: {e:?}", f.name));
    }
    funcs
}

fn str_ops(funcs: &[utiny_lir::LirFunction]) -> Vec<&LirStrOp> {
    funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Str { op, .. } => Some(op),
            _ => None,
        })
        .collect()
}

// P2-1c-01: a Go string constant, length, index, sub-slice and concatenation
// lower to the LIR string family.
#[test]
fn test_lir_p2_1c_01_go_string_ops_lower() {
    let p = TempProject::new("ops");
    let outcome = build_go(
        &p,
        "package main\n\nfunc main() {\n\ts := \"hello\"\n\t_ = len(s)\n\t_ = s[0]\n\t_ = s[1:3]\n\t_ = s + \"!\"\n}\n",
    );
    let funcs = lower_verified(&outcome);
    let ops = str_ops(&funcs);
    for (name, found) in [
        ("len", ops.iter().any(|op| matches!(op, LirStrOp::Len))),
        ("index", ops.iter().any(|op| matches!(op, LirStrOp::Index))),
        ("slice", ops.iter().any(|op| matches!(op, LirStrOp::Slice))),
        (
            "concat",
            ops.iter().any(|op| matches!(op, LirStrOp::Concat)),
        ),
    ] {
        assert!(found, "expected a string {name}, got {ops:?}");
    }
}

// P2-1c-02: the same string source lowers for every Go v2 profile, not just
// the go.mod-discovered go1/0.3.
#[test]
fn test_lir_p2_1c_02_go_string_lowers_for_every_go_profile() {
    let source = "package main\n\nfunc main() {\n\ts := \"hello\"\n\t_ = len(s)\n\t_ = s[1:]\n}\n";
    for (profile, stdlib) in [("go1/0.2", false), ("go1/0.3", true), ("go1.27/0.4", true)] {
        let p = TempProject::new(&format!("profile-{}", profile.replace('/', "-")));
        p.write("main.go", source);
        let manifest = if stdlib {
            format!(
                "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.go\"],\"stdlib\":true}}"
            )
        } else {
            format!(
                "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.go\"]}}"
            )
        };
        p.write("project.json", &manifest);
        let _ = utiny_compiler::FrontendRegistry::builtin();
        let input =
            ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
        let outcome = Session::new()
            .build(&input)
            .expect("frontend build must succeed");
        let funcs = lower_verified(&outcome);
        let ops = str_ops(&funcs);
        assert!(
            ops.iter().any(|op| matches!(op, LirStrOp::Len)),
            "{profile} must lower string len, got {ops:?}"
        );
    }
}
