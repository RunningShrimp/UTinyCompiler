use super::publish_build_fn::load_artifact;
use super::*;

/// P5.1b bounded concurrency exploration entry: replays alternative
/// goroutine schedules of an IR v2 artifact within a bounded budget and
/// returns the aggregate report. IR v1 artifacts are rejected with
/// E-EXPL-UNSUPPORTED; plain runs are untouched.
pub fn run_any_explore(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
    limits: RunLimits,
    max_frames: usize,
    config: ExploreConfig,
) -> Result<(ArtifactIdentity, ExploreReport), CommandError> {
    let (identity, artifact) = load_artifact(path, expected_snapshot, expected_digest)?;
    let report = match artifact {
        AnyVerifiedArtifact::V1(_) => {
            return Err(CommandError::Invalid(Diagnostic::project_config(
                "E-EXPL-UNSUPPORTED",
                "explore-concurrency requires an IR v2 artifact: IR v1 runs cannot attribute blocked goroutines to source spans",
                "rebuild the project with an IR v2 language profile before using explore-concurrency",
            )));
        }
        AnyVerifiedArtifact::V2(v2) => {
            let limits_v2 = RunLimitsV2 {
                max_steps: limits.max_steps,
                max_frames,
                ..RunLimitsV2::default()
            };
            explore_concurrency_v2(v2.verified(), 0, &[], limits_v2, config)
        }
    };
    Ok((identity, report))
}
