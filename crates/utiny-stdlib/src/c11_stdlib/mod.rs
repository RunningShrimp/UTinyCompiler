use std::collections::BTreeMap;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::workspace_model::TARGET_NATIVE;
const C11_V3_PROFILE: &str = "c11/0.3";
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{ExportFunc, ModuleIrV2};
use utiny_ir::v2::types::{Qualifiers, TypeKind, TypeTable};

mod build_libc_builtins_module_fn;
mod is_unsupported_host_c_header_fn;

pub use build_libc_builtins_module_fn::build_libc_builtins_module;
pub use is_unsupported_host_c_header_fn::{
    LIBC_CTYPE_SRC, LIBC_STDLIB_CORE_SRC, LIBC_STRING_SRC, is_unsupported_host_c_header,
    virtual_c11_headers,
};
