//! End-to-end native artifact build pipeline (`SPEC-NATIVE-001` AC-NATIVE-03/05/08).
//!
//! The downstream `llvm-ir` backend reads verified IR v2:
//! verified IR → `.ll` → `.o` (via `ToolchainDriver`) → on-demand runtime
//! archives → final linked native artifact. Builds are deterministic, publish
//! atomically, and **never invoke the toolchain for pure text emission**
//! (`--emit llvm-ir`).

use crate::codegen;
use crate::driver::{ToolchainDriver, ToolchainOptions};
use crate::registry::BackendRegistry;
use crate::runtime::required_components;
use crate::spi::{CodegenBackend, CodegenOptions, EmitKind, native_codegen_error};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedIrV2;

mod native_build_options;
mod offline_info_fn;
mod toolchain_forms_fn;

pub use native_build_options::{
    DEFAULT_BACKEND, NativeBuildInfo, NativeBuildOptions, build_native_artifact,
    build_native_artifact_with_backend, build_native_executable,
};
pub use offline_info_fn::build_native_modular;
use offline_info_fn::offline_info;
