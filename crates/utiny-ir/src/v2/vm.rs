use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_core::numerics::{
    IntFault, IntOverflowPolicy, NumericCmp, NumericComplexOp, NumericFloatOp, NumericIntOp,
    canonicalize_f32, canonicalize_f64, classify_f32, classify_f64, eval_complex64_eq,
    eval_complex64_op, eval_complex128_eq, eval_complex128_op, eval_f32_cmp, eval_f32_op,
    eval_f32_to_f64, eval_f64_cmp, eval_f64_op, eval_f64_to_f32, eval_float_to_int_c11,
    eval_float_to_int_go, eval_int_cast, eval_int_cmp, eval_int_op, eval_int_to_f32,
    eval_int_to_f64, sign_extend, truncate_bits,
};

use crate::vm::{DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET};

use super::dyn_runtime::{
    DynArena, DynVal, RcCell, RefCellState, box_vm_value, eval_dyn_const, unbox_dyn_value,
};
use super::inst::{
    CastMode, CompareOpV2, ComplexOp, DynContainerOp, FloatOp, InstructionV2, IntOp, OverflowMode,
    SelectCaseOp, StdlibBuiltinOp, TerminatorV2, VerifiedIrV2,
};
use super::memory::{
    AllocKind, MemoryStore, PtrHandle, decode_union_field, encode_union_field, load_value_from_mem,
    store_value_to_mem,
};
use super::types::{BitFieldSpec, FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

mod cast_helpers;
mod diag;
mod entry;
mod explore;
mod frame;
mod goroutine;
mod goroutine_scan;
mod limits;
mod map_key;
mod numeric_cast;
mod numeric_complex;
mod run_function_v2;
mod stack;
mod state;
mod step_builtin;
mod step_builtin_text;
mod step_call;
mod step_chan;
mod step_defer;
mod step_enum_dyn;
mod step_exception;
mod step_goroutine;
mod step_interface;
mod step_map;
mod step_numeric;
mod step_ptr;
mod step_rc;
mod step_scope;
mod step_select;
mod step_slice;
mod step_string;
mod step_terminator;
mod step_values;
mod unwind;
mod value;
mod value_eq;
mod value_ops;
mod varargs;

pub use entry::{
    VmExecResult, execute_v2, execute_v2_function, execute_v2_function_with_output,
    execute_v2_with_output,
};
pub use explore::{
    BlockedSite, DeadlockTrace, ExploreConfig, ExploreReport, explore_concurrency_v2,
};
pub use limits::{
    DEFAULT_MAX_GOROUTINES, DEFAULT_MAX_MEMORY_BYTES, DEFAULT_MAX_OUTPUT_BYTES,
    DEFAULT_QUANTUM_STEPS, MAX_GOROUTINE_BUDGET, MAX_MEMORY_BUDGET, MAX_OUTPUT_BUDGET,
    MAX_QUANTUM_STEPS, RunLimitsV2,
};
pub use value::{VmValue, zero_value};
