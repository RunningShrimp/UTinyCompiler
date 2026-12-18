//! ISO C++20/23 lowering: `CheckedUnit` → `ModuleIrV2` (`SPEC-CPP-001`).
//!
//! - Classes → v2 structs; polymorphic classes get an interface-valued `__vptr` field
//! - Virtual dispatch: vptr interface + `CallInterfaceAt` (deterministic static itables)
//! - RAII: `CleanupPush`/`ScopeExit` with strict LIFO destruction on every exit path
//! - Exceptions: uniform exception-box struct + `TryPush`/`ThrowAt`/`CatchValue`/`RethrowAt`
//! - Virtual STL: string=String, vector=Slice, map=Map, optional=TaggedEnum,
//!   shared_ptr={ptr,ctrl(Rc-like manual block)}, unique_ptr=raw owning pointer

use super::sema::check_unit;
use super::types::{
    CheckedExpr, CheckedExprKind, CheckedFunc, CheckedLambda, CheckedStmt, CheckedUnit,
    CheckedVarInit, CppType, StlCallOp, StlKind, ValueCat,
};
use super::{lexer, parser};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::DiagnosticLimits;
use utiny_core::diagnostic::SourceSpan;
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, ITableDef, InstructionV2, IntOp, OverflowMode,
    TerminatorV2,
};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::InterfaceMethodSig;
use utiny_ir::v2::types::{
    NominalId, Qualifiers, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
};

mod class_ty;
mod compile_tu_module_bag_fn;
mod drop_expr_result;
mod emit_exc_obj;
mod emit_format_value;
mod emit_iter_struct;
mod emit_shared_ctrl_load;
mod emit_vptr_setup_with;
mod exc_box_ty;
mod expr_has_control_flow;
mod fn_builder;
mod gen_binary_search_fn;
mod gen_copy_fn;
mod gen_sort_fn;
mod iter_parts_ty;
mod lambda_env_ptr_ty;
mod layout_fields;
mod lower_assign;
mod lower_expr;
mod lower_function;
mod lower_globals;
mod lower_stl_op;
mod lower_stmt;
mod lower_store;
mod lower_unary;
mod lower_var_read;
mod lower_virtual_call;
mod lowerer;
mod lowerer_state_types;
mod map_zip_helper;
mod stl_dtor_thunk;
mod vtable_thunk;

pub use compile_tu_module_bag_fn::compile_tu_module_bag;
use compile_tu_module_bag_fn::{CLASS_PREFIX, ClassLayout, FnSig, Lowerer};
use fn_builder::FnBuilder;
use lowerer::{CallTarget, LoopCtx};
use vtable_thunk::sanitize;
