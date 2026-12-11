use super::publish_build_fn::load_artifact;
use super::*;

/// P5.1a miri-mode oracle entry: classifies undefined-behavior traps into
/// E-MIRI-UB, rejects IR v1 artifacts with E-MIRI-UNSUPPORTED, and passes
/// language-panic or budget diagnostics through untouched.
pub fn run_any_miri(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
    limits: RunLimits,
    max_frames: usize,
) -> Result<(ArtifactIdentity, RunOutput), CommandError> {
    let (identity, artifact) = load_artifact(path, expected_snapshot, expected_digest)?;
    let output = match artifact {
        AnyVerifiedArtifact::V1(_) => {
            return Err(CommandError::Invalid(Diagnostic::project_config(
                "E-MIRI-UNSUPPORTED",
                "miri mode requires an IR v2 artifact: IR v1 runs cannot attribute traps to instruction spans",
                "rebuild the project with an IR v2 language profile before using miri mode",
            )));
        }
        AnyVerifiedArtifact::V2(v2) => {
            let limits_v2 = RunLimitsV2 {
                max_steps: limits.max_steps,
                max_frames,
                ..RunLimitsV2::default()
            };
            RunOutput::V2(
                match execute_v2_with_output(&materialized_v2(&v2)?, limits_v2) {
                    Ok(values) => values,
                    Err(trap) => return Err(CommandError::Failed(classify_miri_trap(trap))),
                },
            )
        }
    };
    Ok((identity, output))
}

/// Traps that only fire under checked signed arithmetic or the managed
/// pointer discipline: on any language profile, hitting one of them means the
/// program exhibited undefined behavior (P5.1a, ADR-018 Phase 5).
const MIRI_UB_TRAPS: [&str; 10] = [
    "E-VM-CONST-WRITE",
    "E-VM-DANGLING-PTR",
    "E-VM-DOUBLE-FREE",
    "E-VM-FLOAT-TO-INT",
    "E-VM-NEGATIVE-SHIFT",
    "E-VM-OVERFLOW",
    "E-VM-PTR-ALIGN",
    "E-VM-PTR-BOUNDS",
    "E-VM-PTR-PROVENANCE",
    "E-VM-SHIFT-OVERFLOW",
];

fn classify_miri_trap(trap: Box<Diagnostic>) -> Box<Diagnostic> {
    if !MIRI_UB_TRAPS.contains(&trap.code.as_str()) {
        return trap;
    }
    let mut miri = Diagnostic::runtime_fault(
        "E-MIRI-UB",
        format!("undefined behavior under miri mode: {}", trap.message),
        "miri mode rejects programs whose evaluation exhibits undefined behavior; fix the source before shipping",
        trap.primary.as_deref(),
    );
    miri.note.push(format!("underlying trap: {}", trap.code));
    miri.note
        .push(format!("underlying message: {}", trap.message));
    miri
}

/// Route C (design 2026-12-11): swap lazy side-table bodies into the main
/// table and re-verify before handing the program to the VM.
fn materialized_v2(
    v2: &utiny_ir::v2::artifact::VerifiedArtifactV2,
) -> Result<utiny_ir::v2::VerifiedIrV2, CommandError> {
    utiny_ir::v2::materialize_lazy_functions(v2.verified().clone()).map_err(CommandError::Failed)
}
