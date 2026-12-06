use crate::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, MAX_LOCAL_SLOTS, Overflow, ProgramIr,
    Terminator, ValueType, VerifiedIr,
};
use std::collections::{BTreeSet, VecDeque};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{TARGET, validate_logical_path};

mod local_effects;
mod slot_words;

use local_effects::verify_initialization;
use slot_words::{LocalEffects, Slots, invalid, successors};
pub use slot_words::{verify_ir, verify_ir_go0};
