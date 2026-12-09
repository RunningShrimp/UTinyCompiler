mod abi_header;
mod abi_manifest;
mod analyze;
pub mod artifact_io;
pub mod cache;
mod compile;
pub mod diagnostics;
pub mod graph;
mod lower_to_lir;
mod outcomes;
mod parallel;
mod query_layers;
mod session;

pub use cache::{
    BodyReuse, CacheMode, FileReuse, FunctionReuse, ModuleReuse, ModuleReuseEntry, Reuse,
};
pub use graph::DependencyGraph;
pub use lower_to_lir::{lower_compiled_program_to_lir, lower_to_lir};
pub use outcomes::{BuildOutcome, CheckOutcome, CompiledProgram};
pub use query_layers::{LayerState, QueryDep, QueryLayer, QueryLayers, QueryStats, QueryValue};
pub use session::Session;
pub use utiny_core::abi::SUPPORTED_TARGET_TRIPLES;
pub use utiny_core::project::ProjectInput;
pub use utiny_frontends::registry::FrontendRegistry as RegisteredFrontends;
pub use utiny_frontends::spi::LanguageFrontend;

pub(crate) use compile::{
    analyze_any_with_session, compile_any_with_session, compile_any_with_session_extern,
};
pub(crate) use outcomes::{BUILD_ID, CompileFailure};
