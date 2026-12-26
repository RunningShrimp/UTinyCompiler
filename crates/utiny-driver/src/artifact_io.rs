use crate::cache::Reuse;
use crate::workspace::ProjectInput;
use crate::{
    CompileFailure, CompiledProgram, Session, analyze_any_with_session,
    compile_any_with_session_extern,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::Manifest;
use utiny_frontends::registry::ensure_builtin_registered;

mod publish_build_fn;
mod temp_sequence;

pub(crate) use publish_build_fn::publish;
pub use publish_build_fn::read_project;
pub use temp_sequence::{
    CommandError, DiagnosticReport, NativeArtifactIdentity, NativeBuildRequest, NativeBuildResult,
};
