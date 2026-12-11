use crate::cache::Reuse;
use crate::{
    BUILD_ID, CompileFailure, CompiledProgram, Session, analyze_any_with_session,
    compile_any_with_session, compile_any_with_session_extern,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{Manifest, ProjectInput};
use utiny_core::source::digest_bytes;
use utiny_frontends::registry::ensure_builtin_registered;
use utiny_ir::artifact::{Artifact, MAX_ARTIFACT_BYTES};
use utiny_ir::v2::artifact::{AnyVerifiedArtifact, ArtifactV2};
pub use utiny_ir::v2::{ExploreConfig, ExploreReport};
use utiny_ir::v2::{RunLimitsV2, VmExecResult, execute_v2_with_output, explore_concurrency_v2};
use utiny_ir::vm::execute_with_frame_limit;
pub use utiny_ir::vm::{
    DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET, RunLimits, RunOutcome,
};

mod explore_run;
mod miri_run;
mod publish_build_fn;
mod side_table_fn;
mod temp_sequence;

pub use explore_run::run_any_explore;
pub use miri_run::run_any_miri;
pub(crate) use publish_build_fn::publish;
use publish_build_fn::publish_build;
pub use publish_build_fn::{read_project, run, run_any_with_frame_limit, run_with_frame_limit};
use temp_sequence::TEMP_SEQUENCE;
pub use temp_sequence::{
    ArtifactIdentity, BuildArtifactResult, CommandError, DiagnosticReport, NativeBuildRequest,
    RunOutput, build, check,
};
