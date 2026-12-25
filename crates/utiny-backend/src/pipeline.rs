//! End-to-end native artifact build pipeline (`SPEC-NATIVE-001` AC-NATIVE-03/05/08).
//!
//! Two downstream backends share this pipeline. `llvm-ir` reads verified IR v2:
//! verified IR → `.ll` → `.o` (via `ToolchainDriver`) → on-demand runtime
//! archives → final linked native artifact. `c11-emit` reads the SSA LIR:
//! verified IR → LIR → middle-end passes → `.c` → `.o` → link. Both routes are
//! deterministic, publish atomically, and **never invoke the toolchain for the
//! pure text forms** (`--emit llvm-ir`, `--emit c11`).

use crate::codegen;
use crate::driver::{ToolchainDriver, ToolchainOptions};
use crate::registry::BackendRegistry;
use crate::runtime::required_components;
use crate::spi::{CodegenBackend, CodegenOptions, EmitKind, PipelineInput, native_codegen_error};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedIrV2;
use utiny_lir::{LirFunction, verify_lir_ssa};

pub mod global_defs_fn;
mod module_object_cache_fn;
mod native_build_options;
mod object_cache_dir_fn;
mod offline_info_fn;
mod toolchain_forms_fn;
mod unlinked_module_fn;
mod unlinked_options_fn;

pub use global_defs_fn::{GlobalConst, GlobalDefIR, GlobalDefs, render_c_def, resolve_global_defs};
pub use native_build_options::{
    DEFAULT_BACKEND, NativeBuildInfo, NativeBuildOptions, build_native_artifact,
    build_native_artifact_with_backend, build_native_executable,
};
pub use offline_info_fn::build_native_modular;
use offline_info_fn::offline_info;
pub use unlinked_module_fn::build_native_unlinked_modules;
