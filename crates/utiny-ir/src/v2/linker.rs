use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticResult};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};

use super::inst::{
    BlockIrV2, FunctionIrV2, ITableDef, InstructionV2, ProgramIrV2, SelectCaseOp, VerifiedIrV2,
};
use super::module::{
    ImportFunc, ModuleIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2, format_canonical_type,
};
use super::types::{
    InterfaceMethodSig, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
    UnionFieldDef,
};
use super::verify::verify_ir_v2;

mod abi_boundary;
mod entry;
mod flex_compat;
mod imports;
mod layout_compat;
mod libraries;
mod merge;
mod relocate;
mod relocate_call;
mod relocate_concurrency;
mod relocate_inst;
mod relocate_memory;
mod relocate_numeric;
mod relocate_runtime;
mod relocate_value;
mod symbols;
mod type_compat;

pub use entry::{link_modules_v2, link_modules_v2_bag, link_modules_v2_bag_extern};
