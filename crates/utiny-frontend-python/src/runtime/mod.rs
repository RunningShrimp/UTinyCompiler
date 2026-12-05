//! Low-level IR v2 runtime builder, built-in class IDs, and atomic compiler intrinsics (`__ut_*`)
//! for `py3/0.1` (`SPEC-PY-001`, `ADR-017 §2.2-2.3`).

use std::collections::BTreeMap;
use utiny_core::diagnostic::SourceSpan;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynBinaryOp, DynContainerOp, DynLiteral,
    DynUnaryOp, FunctionIrV2, InstructionV2, IntOp, NominalId, OverflowMode, StdlibBuiltinOp,
    StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable,
};

mod cid_object;
mod emit_all_intrinsics_fn;
mod emit_class_allocator_fn;
mod py_ir_types;

pub use cid_object::{
    BUILTIN_CLASSES, CID_ARITHMETIC_ERROR, CID_ASSERTION_ERROR, CID_ATTR_ERROR, CID_BASE_EXCEPTION,
    CID_BOOL, CID_BOUND_METHOD, CID_BYTES, CID_CLASS_METHOD, CID_COMPLEX, CID_DICT,
    CID_ELLIPSIS_TYPE, CID_EXCEPTION, CID_FIRST_USER_CLASS, CID_FLOAT, CID_FROZENSET,
    CID_GENERATOR, CID_IMPORT_ERROR, CID_INDEX_ERROR, CID_INT, CID_JSON_DECODE_ERROR,
    CID_KEY_ERROR, CID_LIST, CID_LOOKUP_ERROR, CID_MODULE, CID_MODULE_NOT_FOUND_ERROR,
    CID_NAME_ERROR, CID_NONE_TYPE, CID_NOT_IMPLEMENTED_ERROR, CID_NOT_IMPLEMENTED_TYPE, CID_OBJECT,
    CID_OVERFLOW_ERROR, CID_PROPERTY, CID_RANGE, CID_RECURSION_ERROR, CID_RUNTIME_ERROR,
    CID_SEQ_ITER, CID_SET, CID_SLICE, CID_STATIC_METHOD, CID_STOP_ITERATION, CID_STR, CID_SUPER,
    CID_SYNTAX_ERROR, CID_TUPLE, CID_TYPE, CID_TYPE_ERROR, CID_UNBOUND_LOCAL_ERROR,
    CID_VALUE_ERROR, CID_ZERO_DIV_ERROR, PyIrTypes,
};
pub use emit_all_intrinsics_fn::emit_all_intrinsics;
pub use emit_class_allocator_fn::emit_class_allocator;
pub use py_ir_types::{FnBuilder, IntrinsicTable, rt_span};
