//! Deterministic virtual C++20/23 core STL headers and `.utlib` runtime archive (`SPEC-CPP-001`).

use std::collections::BTreeMap;
use std::sync::OnceLock;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{CPP20_PROFILE, TARGET_VM64_V2};
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{
    ExportFunc, LibraryArchive, ModuleIrV2, VerifiedLibraryArchive, verify_module_ir_v2,
};
use utiny_ir::v2::types::{Qualifiers, TypeId, TypeKind, TypeTable};

mod build_cpp20_builtins_module_fn;
mod cpp20_stdlib_archive_fn;
mod is_unsupported_host_cpp_header_fn;
mod virtual_cpp20_headers_fn;

use build_cpp20_builtins_module_fn::build_cpp20_builtins_module;
pub use cpp20_stdlib_archive_fn::cpp20_stdlib_archive;
pub use is_unsupported_host_cpp_header_fn::is_unsupported_host_cpp_header;
pub use virtual_cpp20_headers_fn::virtual_cpp20_headers;
