//! Phase 2 P2-1g red/green tests: the IR v2 tagged-enum family lowers.
//!
//! Strict TDD (AGENTS.md R2): before this unit a program that builds an
//! Option-like value stopped at E-LIR-UNSUPPORTED-INST for MakeTaggedEnum.
//! The tag plus its payload fields lower onto stack memory, the lowered
//! program must pass verify_lir_ssa, and an engaged/empty std::optional must
//! agree with the VM oracle when executed by the test LIR interpreter.
//!
//! Rust match reaches this family through a synthetic non-exhaustive fallback
//! panic that needs MakeInterface, so the tag/payload extraction cases use the
//! C++ std::optional frontend; Rust covers construction here and joins the
//! match cases in the interface unit.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};
use utiny_core::project::{CPP20_PROFILE, RUST2024_PROFILE, TARGET_VM64_V2};
use utiny_lir::lower::lower_program_to_lir;
use utiny_lir::{LirFunction, LirInst, LirTerminator, LirType, verify_lir_ssa};

#[path = "common/lir_interp.rs"]
mod lir_interp;
#[path = "common/lir_testkit.rs"]
#[allow(dead_code)]
mod lir_testkit;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-lir-p21g-{tag}-{}-{}",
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
        // The registry must be initialized before the manifest is validated:
        // frontends register their descriptors (and the workspace-manifest
        // capability) on first use, and load_manifest_file consults those
        // descriptors to decide whether v3 workspace fields are allowed.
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

fn build_rust(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("src/main.rs", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{RUST2024_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"stdlib\":false,\"modules\":[{{\"id\":\"main\",\"files\":[\"src/main.rs\"]}}]}}"
        ),
    );
    let outcome = p.build();
    (p, outcome)
}

fn build_cpp(tag: &str, src: &str) -> (TempProject, BuildOutcome) {
    let p = TempProject::new(tag);
    p.write("main.cpp", src);
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{CPP20_PROFILE}\",\"target\":\"{TARGET_VM64_V2}\",\"files\":[\"main.cpp\"],\"stdlib\":true}}"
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

/// The tag occupies offset 0 and the payload follows; the mismatch guard is a
/// trap block carrying the VM fault code. This is the observable footprint of
/// the tagged-enum representation in LIR.
fn assert_tagged_enum_shape(funcs: &[LirFunction], with_payload_guard: bool) {
    let mut stores_u32 = 0usize;
    let mut guards = 0usize;
    for f in funcs {
        for block in &f.blocks {
            for inst in &block.insts {
                if let LirInst::Store { ty, .. } = inst {
                    if *ty == LirType::U32 {
                        stores_u32 += 1;
                    }
                }
            }
            if matches!(&block.terminator, LirTerminator::Trap { code } if code == "E-VM-ENUM-TAG")
            {
                guards += 1;
            }
        }
    }
    assert!(
        stores_u32 > 0,
        "expected a u32 tag store in the lowered program"
    );
    if with_payload_guard {
        assert!(guards > 0, "expected the E-VM-ENUM-TAG guard block");
    } else {
        assert_eq!(
            guards, 0,
            "construction alone must not emit a payload guard"
        );
    }
}

// P2-1g-01: Rust builds Some and None values (construction only; extraction
// needs the interface fallback panic). MakeTaggedEnum used to be unsupported.
#[test]
fn test_lir_p2_1g_01_rust_some_none_construction_lowers() {
    let src = r#"
fn main() {
    let x: Option<i32> = Some(7);
    let y: Option<i32> = None;
    let _ = x;
    let _ = y;
}
"#;
    let (_p, outcome) = build_rust("construct", src);
    let funcs = lower_verified(&outcome);
    assert_tagged_enum_shape(&funcs, false);
}

// P2-1g-02: an engaged std::optional stores the payload after the tag and
// extracts it again through TaggedEnumPayloadAt; the interpreter must agree
// with the VM (exit 8).
#[test]
fn test_lir_p2_1g_02_cpp_optional_engaged_matches_vm() {
    let src = r#"
#include <optional>

int main() {
    std::optional<int> x = 7;
    int y = x.has_value() ? (*x + 1) : 0;
    return y;
}
"#;
    let (_p, outcome) = build_cpp("cpp-engaged", src);
    let funcs = lower_verified(&outcome);
    assert_tagged_enum_shape(&funcs, true);
    lir_testkit::assert_matches_vm(&outcome, &funcs, "cpp-engaged");
}

// P2-1g-03: the empty variant has no payload; its tag still extracts and
// branches, and the lowered program matches the VM (exit 0).
#[test]
fn test_lir_p2_1g_03_cpp_optional_empty_matches_vm() {
    let src = r#"
#include <optional>

int main() {
    std::optional<int> x;
    int y = x.has_value() ? (*x + 1) : 0;
    return y;
}
"#;
    let (_p, outcome) = build_cpp("cpp-empty", src);
    let funcs = lower_verified(&outcome);
    assert_tagged_enum_shape(&funcs, true);
    lir_testkit::assert_matches_vm(&outcome, &funcs, "cpp-empty");
}
