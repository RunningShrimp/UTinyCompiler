//! P2.2b bridge: IR v1 programs reach SSA LIR through the documented lifter.
//!
//! The bridge is deliberately one-way. `CompiledProgram` keeps the v1 program,
//! so the 0.1 artifact format and the v1 VM execution keep their compatibility
//! contract; only the lowering path sees a verified IR v2 program.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::driver::lower_compiled_program_to_lir;
use utiny_compiler::ir::v2::lift_v1::lift_v1_program_to_v2;
use utiny_compiler::ir::v2::types::IntWidth;
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2};
use utiny_compiler::project::{
    C0_PROFILE, C11_PROFILE, GO0_PROFILE, GO1_PROFILE, TARGET, TARGET_VM64_V2,
};
use utiny_compiler::vm::{RunLimits, RunOutcome, execute};
use utiny_compiler::{BuildOutcome, CompiledProgram, DiagnosticReport, ProjectInput, Session};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(tag: &str, profile: &str, target: &str, filename: &str, source: &str) -> Self {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "utiny-lift-v1-{tag}-{}-{sequence}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root).expect("clean stale temp project");
        }
        fs::create_dir_all(&root).expect("create temp project");
        fs::write(root.join(filename), source).expect("write source");
        let manifest = serde_json::json!({
            "language_profile": profile,
            "target": target,
            "files": [filename],
        });
        fs::write(root.join("project.json"), manifest.to_string()).expect("write manifest");
        Self { root }
    }

    fn build(&self) -> Result<BuildOutcome, DiagnosticReport> {
        let input = ProjectInput::from_manifest_file(self.root.join("project.json"))
            .expect("manifest must load");
        Session::new().build(&input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn verify_lowered(functions: &[utiny_lir::LirFunction], what: &str) {
    assert!(
        !functions.is_empty(),
        "{what}: lowering produced no LIR functions"
    );
    for function in functions {
        utiny_lir::verify_lir_ssa(function).unwrap_or_else(|diagnostic| {
            panic!(
                "{what}: verify_lir_ssa rejected {}: {} [{}]",
                function.name, diagnostic.message, diagnostic.code
            )
        });
    }
}

#[test]
fn c0_v1_program_lowers_through_the_lift_bridge() {
    let project = TempProject::new(
        "c0",
        C0_PROFILE,
        TARGET,
        "main.c0",
        "int main(void) {\n    return 6;\n}\n",
    );
    let outcome = project.build().expect("c0 build must succeed");
    assert_eq!(outcome.artifact_format, "utiny.ir.v1");
    let v1 = match &outcome.program {
        CompiledProgram::V1(verified) => verified,
        CompiledProgram::V2(_) => panic!("c0 must keep producing the 0.1 IR v1 artifact"),
    };
    let functions = lower_compiled_program_to_lir(&outcome.program, C0_PROFILE)
        .expect("c0 must lower to LIR through the bridge");
    verify_lowered(&functions, "c0 return 6");
    assert!(
        functions.iter().any(|function| function.name == "main"),
        "c0 lowering must keep the main function"
    );

    assert_eq!(
        execute(v1, RunLimits::default()).expect("v1 VM must run c0 main"),
        RunOutcome::I32(6)
    );
    let lifted = lift_v1_program_to_v2(v1.program().clone()).expect("c0 v1 must lift to v2");
    let verified = verify_ir_v2(lifted, C11_PROFILE).expect("lifted c0 must verify as c11/0.2");
    assert_eq!(
        execute_v2(&verified, RunLimitsV2::default()).expect("v2 VM must run lifted c0 main"),
        vec![VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: 6,
        }]
    );
}

#[test]
fn go0_v1_program_lowers_through_the_same_bridge() {
    let project = TempProject::new(
        "go0",
        GO0_PROFILE,
        TARGET,
        "main.go",
        "package main\n\nfunc main() {\n}\n",
    );
    let outcome = project.build().expect("go0 build must succeed");
    assert_eq!(outcome.artifact_format, "utiny.ir.v1");
    let v1 = match &outcome.program {
        CompiledProgram::V1(verified) => verified,
        CompiledProgram::V2(_) => panic!("go0 must keep producing the 0.1 IR v1 artifact"),
    };
    let functions = lower_compiled_program_to_lir(&outcome.program, GO0_PROFILE)
        .expect("go0 must lower to LIR through the bridge");
    verify_lowered(&functions, "go0 empty main");

    assert_eq!(
        execute(v1, RunLimits::default()).expect("v1 VM must run go0 main"),
        RunOutcome::Unit
    );
    let lifted = lift_v1_program_to_v2(v1.program().clone()).expect("go0 v1 must lift to v2");
    let verified = verify_ir_v2(lifted, GO1_PROFILE).expect("lifted go0 must verify as go1/0.2");
    assert!(
        execute_v2(&verified, RunLimitsV2::default())
            .expect("v2 VM must run lifted go0 main")
            .is_empty()
    );
}

#[test]
fn v2_program_lowers_through_the_same_entry() {
    let project = TempProject::new(
        "c11",
        C11_PROFILE,
        TARGET_VM64_V2,
        "main.c",
        "int main(void) {\n    return 4;\n}\n",
    );
    let outcome = project.build().expect("c11 build must succeed");
    assert!(
        matches!(outcome.program, CompiledProgram::V2(_)),
        "c11/0.2 must keep producing IR v2"
    );
    let functions = lower_compiled_program_to_lir(&outcome.program, C11_PROFILE)
        .expect("c11 must lower to LIR through the same entry");
    verify_lowered(&functions, "c11 return 4");
}
