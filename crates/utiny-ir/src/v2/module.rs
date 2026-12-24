use super::inst::{FunctionIrV2, ITableDef};
use super::types::{TypeId, TypeKind, TypeTable};
use super::verify::{check_module_abi_lifetimes, verify_functions_with_imports};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{IrVersion, TARGET_VM64_V2, lookup_profile};
use utiny_core::source::digest_bytes;

mod canonical_type;
#[cfg(test)]
mod canonical_type_budget_test;
mod library_artifact;
mod module_artifact;
mod module_format_v1;
mod verified_module_ir_v2;
#[cfg(test)]
mod verified_module_ir_v2_test;
mod verify_exports;

pub(crate) use canonical_type::format_canonical_type;
pub use library_artifact::{LibraryArchive, VerifiedLibraryArchive};
pub use module_artifact::ModuleArtifact;
pub use module_format_v1::{
    ExportFunc, ImportFunc, LIBRARY_FORMAT_V1, MODULE_FORMAT_V1, ModuleIrV2,
};
pub use verified_module_ir_v2::{VerifiedModuleIrV2, verify_module_ir_v2};
