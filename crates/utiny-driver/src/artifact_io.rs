use crate::cache::Reuse;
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
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{Manifest, ProjectInput};
use utiny_core::source::digest_bytes;
use utiny_frontends::registry::ensure_builtin_registered;

mod publish_build_fn;
mod temp_sequence;

pub(crate) use publish_build_fn::publish;
pub use publish_build_fn::read_project;
pub use temp_sequence::{
    CommandError, DiagnosticReport, NativeArtifactIdentity, NativeBuildRequest, NativeBuildResult,
};
