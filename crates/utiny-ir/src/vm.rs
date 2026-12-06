use crate::{CompareOp, I32Op, Instruction, Overflow, Terminator, ValueType, VerifiedIr};
use RuntimeValue as Value;
use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

mod arithmetic_fn;
mod default_max_frames;

use arithmetic_fn::arithmetic;
pub use default_max_frames::{
    DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET, RunLimits, RunOutcome, RuntimeValue,
    execute, execute_function, execute_with_frame_limit,
};
use default_max_frames::{int, pop};
