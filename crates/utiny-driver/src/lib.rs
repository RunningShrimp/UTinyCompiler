mod abi_header;
mod abi_manifest;
mod analyze;
pub mod artifact_io;
pub mod cache;
mod compile;
pub mod diagnostics;
pub mod graph;
mod outcomes;
mod parallel;
mod session;
mod session_graph_fn;
pub mod workspace;

pub use artifact_io::DiagnosticReport;
pub use cache::{
    BodyReuse, CacheMode, FileReuse, FunctionReuse, ModuleReuse, ModuleReuseEntry, Reuse,
};
pub use graph::DependencyGraph;
pub use outcomes::{BuildOutcome, CheckOutcome, CompiledProgram};
pub use session::Session;
pub use utiny_abi::SUPPORTED_TARGET_TRIPLES;
pub use utiny_frontends::registry::FrontendRegistry as RegisteredFrontends;
pub use utiny_frontends::spi::LanguageFrontend;
pub use workspace::ProjectInput;

pub(crate) use compile::{analyze_any_with_session, compile_any_with_session_extern};
pub(crate) use outcomes::{BUILD_ID, CompileFailure};
