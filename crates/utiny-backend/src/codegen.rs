//! Full LLVM IR code generator for the C-family subset of `utiny.ir.v2`
//! (`SPEC-NATIVE-001` AC-NATIVE-04, AC-NATIVE-06).
//!
//! Emits deterministic, modern opaque-pointer LLVM IR purely in Rust `std`.
//! Value model:
//! - Scalars (`Bool`/`Int`/`Float`) map to native LLVM SSA values;
//! - `Complex` → `{re, im}` struct, `String` → `{ptr, i64}`, `Slice` → `{ptr, i64, i64}`,
//!   closure `Func` → `{ptr fn, ptr env}`, plain `Func` → `ptr`;
//! - `Array`/non-bitfield `Struct` → first-class LLVM aggregates (SSA);
//! - `Union` and bitfield-containing `Struct` → `[size x i8]` byte arrays with
//!   explicit byte-offset memory semantics via scratch allocas (exact C layout);
//! - deterministic safety traps (`div0`/`overflow`/`bounds`/`null`/`shift`/`cast`/`slice`)
//!   via `libutiny_rt_core` when `--safety-checks on`;
//! - optional DWARF line tables (`!DICompileUnit`/`!DILocation`) when `--debug`.

use crate::spi::{CodegenOptions, native_codegen_error};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use utiny_core::diagnostic::{DiagnosticResult, LineIndex};
use utiny_core::project::{EntrySignaturePolicy, lookup_profile};
use utiny_ir::v2::inst::{
    CastMode, CompareOpV2, ComplexOp, FloatOp, InstructionV2, IntOp, OverflowMode, StdlibBuiltinOp,
};
use utiny_ir::v2::module::VerifiedModuleIrV2;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{FunctionIrV2, ProgramIrV2, TerminatorV2, VerifiedIrV2};

mod abi_aggregate;
mod abi_cc;
mod coerce_int;
mod emit_builtin;
mod emit_cast;
mod emit_cast_slices;
mod emit_complex_op;
mod emit_dyn_box;
mod emit_dyn_call_dispatch;
mod emit_dyn_unbox;
mod emit_function;
mod emit_inst;
mod emit_itables;
mod emit_result;
mod emit_select;
mod emitter;
mod export_abi;
mod fn_ref_name;
mod func_codegen;
mod gen_eq;
mod go_int_min_const_fn;
mod int_bits;
mod llvm_flex_guard_fn;
mod load_struct_field_bytes;
mod rt_str_fn;
mod string_globals;
mod ty_lower;

pub use emit_result::{EmitResult, emit_module, emit_program};
use emitter::Emitter;
use func_codegen::FuncCodegen;
use go_int_min_const_fn::{
    EqGen, dyn_binary_opcode, dyn_container_opcode, dyn_unary_opcode, go_int_max_const,
    go_int_min_const, stdout_global, stub_name_direct,
};
use int_bits::{
    escape_comment, escape_llvm_string, llvm_name, span_of_inst, target_triple_and_datalayout,
};
use load_struct_field_bytes::{
    collect_local_tys, float_hex_const, float_int_bounds, mask_bits, sign_bit_value,
};
use ty_lower::{ClosurePlan, TyLower};
