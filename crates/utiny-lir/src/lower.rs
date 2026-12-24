//! HIR to LIR lowering (ADR-018 Phase 2 pillar 1): stack-based utiny.ir.v2
//! functions lowered to SSA utiny_lir::LirFunction.
//!
//! Model (P2-2b, C-family core):
//! - A compile-time value stack mirrors the IR v2 operand stack: every producer
//!   emits a fresh SSA Reg and every consumer pops its operands. Verified IR v2
//!   starts each block with an empty operand stack, so values cross blocks only
//!   through locals, which are memory.
//! - Locals are real stack slots: one Alloca per slot in the entry block. IR v2
//!   parameters occupy slots 0..n, so their slots are pre-filled from the
//!   parameter registers.
//! - Aggregate values (array / struct / union) are pointers into stack memory
//!   and keep the VM value semantics: reads and field projections copy.
//! - Instructions that fault in the VM (array bounds, division by zero) lower to
//!   an explicit guard that branches to a Trap block.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynLiteral, FloatOp, ITableDef, InstructionV2,
    IntOp, OverflowMode, SelectCaseOp, StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::ImportFunc;
use utiny_ir::v2::types::{FloatWidth, IntWidth, InterfaceMethodSig, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{FunctionIrV2, VerifiedIrV2};

use crate::{
    BinOpKind, CastKind, CmpOpKind, LirAsmOperand, LirBlock, LirChanOp, LirDynBinaryOp,
    LirDynContainerOp, LirDynLiteral, LirDynUnaryOp, LirExceptionOp, LirFunction, LirIfaceMethod,
    LirIfaceMethodSig, LirIfaceTarget, LirInst, LirInterfaceOp, LirMapOp, LirSelectCase,
    LirSliceOp, LirSpawnTarget, LirStrOp, LirTerminator, LirType, Reg, UnOpKind,
};

mod asm;
mod bitfield;
mod builtin;
mod builtin_multi;
mod call;
mod cast;
mod coerce;
mod global_const_frame;
mod global_expand;
mod global_init_marker;
mod global_remap;
mod global_replay_fn;
mod global_replay_read_fn;
mod global_replay_read_types;
mod global_replay_shape;
mod global_replay_sim;
mod global_segments;
mod inst;
mod inst_addr;
mod inst_aggregate;
mod inst_alloc;
mod inst_arith;
mod inst_chan;
mod inst_closure;
mod inst_cmp;
mod inst_complex;
mod inst_const;
mod inst_defer;
mod inst_dyn;
mod inst_enum;
mod inst_exception;
mod inst_float;
mod inst_interface;
mod inst_local;
mod inst_map;
mod inst_other;
mod inst_ptr;
mod inst_select;
mod inst_slice;
mod inst_spawn;
mod inst_str;
mod inst_va;
mod memory;
mod program;
mod support;
mod terminator;
mod types;

use support::{Lowerer, TypedReg};

pub use program::{
    lower_function_to_lir, lower_ir_functions, lower_program_to_lir,
    reject_const_frame_addr_in_globals,
};
