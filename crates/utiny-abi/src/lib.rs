//! Pure zero-IO target specification, calling-convention classification, and
//! C ABI header rendering crate (`utiny-abi`).

pub mod classify;
pub mod header;
pub mod target;

pub use classify::{
    AbiClass, AbiError, AbiPlan, ArgPassMode, FieldLayout, ScalarAbiKind, TypeLayout,
    classify_aggregate,
};
pub use header::{
    AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, AbiHeaderType, emit_c_header,
    type_reaches_handle,
};
pub use target::{
    ABI_ID, ABI_VERSION, AbiCodegenProfile, AbiTarget, CcId, MAX_SYMBOL_LEN,
    SUPPORTED_TARGET_TRIPLES, TargetSpec, abi_codegen_profile, abi_target, is_valid_c_symbol,
    reserved_export_prefix,
};
