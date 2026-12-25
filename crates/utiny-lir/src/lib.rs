//! Minimal orthogonal SSA register IR (`utiny-lir`) + `verify_lir_ssa`
//! (`ADR-018` Phase 2 pillar 1).
//!
//! A pure-`std` SSA intermediate representation for the middle-end optimization
//! pipeline (`PassManager`). Design goals:
//! - **Orthogonal**: a tiny closed set of scalar/aggregate ops + calls + phi,
//!   with no language-specific constructs;
//! - **SSA**: every [`Reg`] has exactly one definition; uses are dominated by
//!   their definitions (enforced by [`verify_lir_ssa`]);
//! - **Verifiable**: every `PassManager` pass must preserve [`verify_lir_ssa`]
//!   (the `VM(Oracle) == Native(-O0) == Native(-O2)` differential invariant).

pub mod lower;
pub mod passes;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
// ============================================================================
// --explain rules (AC-NATIVE-10 parity: every E-LIR-* code is 100% explainable)
// ============================================================================

use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};

mod explain;
mod model;
mod verify_ssa;
mod verify_ssa_asm_goto;
mod verify_ssa_call;
mod verify_ssa_chan;
mod verify_ssa_dyn;
mod verify_ssa_exception;
mod verify_ssa_interface;
mod verify_ssa_map;
mod verify_ssa_select;
mod verify_ssa_spawn;
mod verify_ssa_str;

pub use explain::explain_rules;
use explain::{compute_dominators, err, ptr_int_compatible, terminator_targets};
pub use model::{
    BinOpKind, CastKind, CmpOpKind, LirAsmOperand, LirBlock, LirChanOp, LirDynBinaryOp,
    LirDynContainerOp, LirDynLiteral, LirDynUnaryOp, LirExceptionOp, LirFunction, LirIfaceMethod,
    LirIfaceMethodSig, LirIfaceTarget, LirInst, LirInterfaceOp, LirMapOp, LirSelectCase,
    LirSliceOp, LirSpawnTarget, LirStrOp, LirTerminator, LirType, Reg, UnOpKind,
};
pub use verify_ssa::verify_lir_ssa;
use verify_ssa_asm_goto::check_asm_goto;
use verify_ssa_call::check_call_operands;
use verify_ssa_chan::check_chan_operands;
use verify_ssa_dyn::{check_dyn_operands, check_slice_operands};
use verify_ssa_exception::check_exception_operands;
use verify_ssa_interface::check_interface_operands;
use verify_ssa_map::check_map_operands;
use verify_ssa_select::check_select_operands;
use verify_ssa_spawn::check_spawn_operands;
use verify_ssa_str::check_string_operands;
